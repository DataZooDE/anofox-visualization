//! KPI tiles — the one place that decides what a big-number card shows.
//!
//! A KPI statement has a `::METRIC`/`::MONEY`/`::PERCENT`/`::COMPACT` column
//! and optionally:
//!
//! - `::DELTA` / `::DELTA_LOWER_GOOD` — the comparison value → an arrow and the
//!   change, coloured good/bad (a rise is bad for `::DELTA_LOWER_GOOD`);
//! - `::DELTA_FORMAT` — `'pct'` (default), `'abs'` or `'both'`: the change as
//!   a percentage, as an absolute difference in the KPI's own format (`+$1,200`,
//!   `+2.3 pp` for a `::PERCENT`, `+1.2K`), or both;
//! - `::DELTA_LABEL` — what the change compares against (`'vs last month'`);
//! - `::SPARKLINE` — `list(v ORDER BY d)`, a trend line under the value;
//! - `::GOAL` / `::TARGET` (= `::REFLINE`) — the goal → a progress bar;
//! - `::LABEL` — the caption.
//!
//! [`delta`] and [`goal`] produce the texts for every renderer (the browser
//! calls them through the wasm export `kpi_parts`); [`Kpi::body`] draws the
//! tile as SVG for the headless outputs (`dashboard --svg`, the static HTML).

use crate::format::{escape_xml as esc, format_number_l, Locale};
use crate::theme::hex;
use crate::{render_with_at, value_str, Column, Kind, MetricFmt, RenderOptions, Role};
use ggplot_rs::prelude::Value;

/// How a KPI's change reads (`::DELTA_FORMAT`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeltaFormat {
    /// `▲ 12.3%` — the relative change (default).
    #[default]
    Pct,
    /// `▲ +$1,200` — the difference in the KPI's own format.
    Abs,
    /// `▲ 12.3% (+$1,200)`.
    Both,
}

impl DeltaFormat {
    /// The accepted spellings (for messages).
    pub const NAMES: &'static [&'static str] = &["pct", "abs", "both"];

    /// Parse `'pct'` / `'abs'` / `'both'` (case-insensitive; also `percent`,
    /// `absolute`, `%`). Empty → `Pct`; anything else → `None`.
    pub fn parse(s: &str) -> Option<DeltaFormat> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "pct" | "percent" | "%" | "relative" => Some(DeltaFormat::Pct),
            "abs" | "absolute" | "diff" => Some(DeltaFormat::Abs),
            "both" | "pct+abs" | "abs+pct" => Some(DeltaFormat::Both),
            _ => None,
        }
    }
}

/// A KPI's change against its comparison value.
#[derive(Clone, Debug, PartialEq)]
pub struct Delta {
    /// The value rose (or stayed equal).
    pub up: bool,
    /// The change is in the good direction (`::DELTA_LOWER_GOOD` flips it).
    pub good: bool,
    /// The change as shown is zero (`0%`, `+0`): neither good nor bad, and
    /// the arrow is `±` (#877).
    pub flat: bool,
    /// `▲`, `▼`, or `±` when [`Delta::flat`].
    pub arrow: &'static str,
    /// The relative change without sign (`12.3%`), when shown.
    pub pct: Option<String>,
    /// The signed absolute change (`+$1,200`, `−2.3 pp`), when shown.
    pub abs: Option<String>,
    /// The whole line after the arrow: `12.3%`, `+$1,200` or `12.3% (+$1,200)`.
    pub text: String,
}

/// The change from `prev` to `cur`, or `None` when either is missing (e.g. a
/// `::PERIOD` with "No comparison" yields a NULL comparison). With a zero
/// comparison value a percentage is undefined: the absolute part is shown.
pub fn delta(
    cur: f64,
    prev: f64,
    fmt: MetricFmt,
    df: DeltaFormat,
    lower_good: bool,
    l: &Locale,
) -> Option<Delta> {
    if !cur.is_finite() || !prev.is_finite() {
        return None;
    }
    let diff = cur - prev;
    let up = diff >= 0.0;
    let pct = (df != DeltaFormat::Abs && prev != 0.0)
        .then(|| format_number_l((diff / prev.abs() * 100.0).abs(), MetricFmt::Percent, l));
    let abs = (df != DeltaFormat::Pct || pct.is_none()).then(|| signed_abs(diff, fmt, l));
    let text = match (&pct, &abs) {
        (Some(p), Some(a)) => format!("{p} ({a})"),
        (Some(p), None) => p.clone(),
        (None, Some(a)) => a.clone(),
        (None, None) => return None,
    };
    // What the reader sees decides: a change that prints as zero isn't a
    // green "▲ 0%".
    let flat = !text.chars().any(|c| c.is_ascii_digit() && c != '0');
    Some(Delta {
        up,
        good: up != lower_good,
        flat,
        arrow: if flat {
            "±"
        } else if up {
            "▲"
        } else {
            "▼"
        },
        pct,
        abs,
        text,
    })
}

/// `diff` with an explicit sign (`+`, a true minus `−`) in the KPI's format; a
/// `::PERCENT` KPI's difference is in percentage points (`+2.3 pp`).
fn signed_abs(diff: f64, fmt: MetricFmt, l: &Locale) -> String {
    let a = diff.abs();
    let body = match fmt {
        // ≤ 2 decimals, so a small move is not "0 pp"
        MetricFmt::Percent => format!("{} pp", format_number_l(a, MetricFmt::Plain, l)),
        // cents for a small amount ("$0.12", not "$0"): the currency placed
        // as the locale places it around a 1
        MetricFmt::Money if a < 10.0 => format_number_l(1.0, MetricFmt::Money, l).replacen(
            '1',
            &format_number_l(a, MetricFmt::Plain, l),
            1,
        ),
        f => format_number_l(a, f, l),
    };
    // No sign on a change that rounds to zero.
    let zero = !body.chars().any(|c| c.is_ascii_digit() && c != '0');
    let sign = match () {
        _ if zero => "",
        _ if diff > 0.0 => "+",
        _ => "−",
    };
    format!("{sign}{body}")
}

/// Progress toward a KPI's goal.
#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    /// value / goal (not capped — the bar caps itself at 100%).
    pub frac: f64,
    /// The goal is met (`frac >= 1`).
    pub reached: bool,
    /// `82% of goal $1.2M`.
    pub text: String,
}

/// The progress of `cur` toward `goal`, or `None` for a missing or
/// non-positive goal.
pub fn goal(cur: f64, goal: f64, fmt: MetricFmt, l: &Locale) -> Option<Goal> {
    if !cur.is_finite() || !goal.is_finite() || goal <= 0.0 {
        return None;
    }
    let frac = cur / goal;
    Some(Goal {
        frac,
        reached: frac >= 1.0,
        text: format!(
            "{} of goal {}",
            format_number_l((frac * 100.0).round(), MetricFmt::Percent, l),
            format_number_l(goal, fmt, l)
        ),
    })
}

/// The numbers of a sparkline cell: a JSON list (`[1, 2.5, null]`, as DuckDB
/// prints `list()`), non-numbers skipped.
pub fn spark_values(v: &Value) -> Vec<f64> {
    match v {
        Value::Str(s) => serde_json::from_str::<Vec<serde_json::Value>>(s.trim())
            .map(|xs| {
                xs.iter()
                    .filter_map(|x| match x {
                        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
                        x => x.as_f64(),
                    })
                    .filter(|f| f.is_finite())
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// A `::SPARKBAR` cell's two-series form: a JSON list of
/// `{"ref": r, "cur": c}` objects (as DuckDB prints
/// `list({'ref': r, 'cur': c} ORDER BY i)`), non-finite / non-numeric pairs
/// skipped. Sibling to [`spark_values`] (the one-series form).
pub fn spark_pairs(v: &Value) -> Vec<(f64, f64)> {
    let num = |x: Option<&serde_json::Value>| -> Option<f64> {
        match x? {
            serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
            x => x.as_f64(),
        }
        .filter(|f| f.is_finite())
    };
    match v {
        Value::Str(s) => serde_json::from_str::<Vec<serde_json::Value>>(s.trim())
            .map(|xs| {
                xs.iter()
                    .filter_map(|x| {
                        let o = x.as_object()?;
                        Some((num(o.get("ref"))?, num(o.get("cur"))?))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// A cell as a number (DuckDB's JSON writes DECIMAL / HUGEINT as strings).
fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Str(s) => s.trim().parse::<f64>().ok(),
        v => v.as_f64(),
    }
    .filter(|f| f.is_finite())
}

/// Everything a KPI tile shows, formatted.
#[derive(Clone, Debug, PartialEq)]
pub struct Kpi {
    /// The big value (formatted), or a text card's text.
    pub value: String,
    pub caption: String,
    pub delta: Option<Delta>,
    /// `::DELTA_LABEL` — only set when there is a delta.
    pub label: Option<String>,
    /// `::SPARKLINE` numbers (≥ 2, else empty).
    pub spark: Vec<f64>,
    pub goal: Option<Goal>,
    /// A `::TEXT_*` card (no number).
    pub text_card: bool,
    /// `::THRESHOLDS` status of the value — colours the number.
    pub status: Option<crate::thresholds::Status>,
    /// `::KPI_SIZE` = `'compact'` (#405): one line (value + label, delta
    /// inline), no sparkline / goal. Set on the tile itself, else inherited
    /// from its `::GROUP` box (the caller resolves that; see
    /// [`kpi_size_of`]).
    pub compact: bool,
}

/// A statement's own `::KPI_SIZE` value — `Some(true)` for `'compact'`,
/// `Some(false)` for `'normal'`, `None` with no (or an unparseable) value.
/// `dashboard --lint` warns separately on an unknown value or a misplaced
/// one (not on a `::METRIC`/`::GROUP`); callers that cascade a `::GROUP`'s
/// setting onto its tiles fall back to the group's own flag.
pub fn kpi_size_of(cols: &[Column]) -> Option<bool> {
    let v = cols
        .iter()
        .find(|c| c.role == Role::KpiSize)
        .and_then(|c| c.values.first())
        .filter(|v| !matches!(v, Value::Na))
        .map(value_str)?;
    match v.trim().to_ascii_lowercase().as_str() {
        "compact" => Some(true),
        "normal" => Some(false),
        _ => None,
    }
}

impl Kpi {
    /// The KPI / text card in a panel's columns (by role), or `None` when the
    /// panel is not one. A table's `::MONEY` columns are formats, not a KPI.
    /// `group_compact`: the enclosing `::GROUP` box's `::KPI_SIZE`, used
    /// unless this tile sets its own.
    pub fn from_columns(cols: &[Column], l: &Locale, group_compact: bool) -> Option<Kpi> {
        if cols.iter().any(|c| {
            matches!(
                c.role,
                Role::Table | Role::Record | Role::PagedTable | Role::Diagram
            )
        }) {
            return None;
        }
        let compact = kpi_size_of(cols).unwrap_or(group_compact);
        let first = |pred: &dyn Fn(Role) -> bool| {
            cols.iter()
                .find(|c| pred(c.role))
                .and_then(|c| c.values.first())
        };
        let text = |pred: &dyn Fn(Role) -> bool| {
            first(pred)
                .filter(|v| !matches!(v, Value::Na))
                .map(value_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let caption = text(&|r| r == Role::Label).unwrap_or_default();
        let (main, fmt) = cols.iter().find_map(|c| match c.role {
            Role::Metric(f) => Some((c, Some(f))),
            Role::Text(_) => Some((c, None)),
            _ => None,
        })?;
        let Some(fmt) = fmt else {
            return Some(Kpi {
                value: main.values.first().map(value_str).unwrap_or_default(),
                caption,
                delta: None,
                label: None,
                spark: Vec::new(),
                goal: None,
                text_card: true,
                status: None,
                compact,
            });
        };
        let cur = num(main.values.first());
        let df = text(&|r| r == Role::DeltaFormat)
            .and_then(|s| DeltaFormat::parse(&s))
            .unwrap_or_default();
        let lower_good = cols.iter().any(|c| c.role == Role::DeltaLowerGood);
        let prev = num(first(&|r| matches!(r, Role::Delta | Role::DeltaLowerGood)));
        let delta = cur
            .zip(prev)
            .and_then(|(c, p)| delta(c, p, fmt, df, lower_good, l));
        let label = delta
            .as_ref()
            .and_then(|_| text(&|r| r == Role::DeltaLabel));
        let spark = first(&|r| r == Role::Value(Kind::Sparkline))
            .map(spark_values)
            .filter(|v| v.len() >= 2)
            .unwrap_or_default();
        let goal = cur
            .zip(num(first(&|r| r == Role::RefLine)))
            .and_then(|(c, g)| goal(c, g, fmt, l));
        let status = text(&|r| r == Role::Thresholds)
            .and_then(|spec| crate::thresholds::Rules::parse(&spec).ok())
            .zip(cur)
            .and_then(|(rules, n)| rules.status(n));
        Some(Kpi {
            // #1446: a true minus sign on every KPI (`−268.365 €`), as table cells
            value: cur.map_or_else(
                || "–".into(),
                |n| {
                    let t = format_number_l(n, fmt, l);
                    t.strip_prefix('-')
                        .map_or(t.clone(), |r| format!("\u{2212}{r}"))
                },
            ),
            caption,
            delta,
            label,
            spark,
            goal,
            text_card: false,
            status,
            compact,
        })
    }

    /// The tile's natural height in px (its content plus padding) — the
    /// headless layouts size a KPI row to the tallest tile. A `::KPI_SIZE`
    /// `'compact'` tile is one line, no sparkline / goal (#405).
    pub fn height(&self) -> f64 {
        self.height_in(f64::INFINITY)
    }

    /// [`Kpi::height`] for a tile `w` px wide: a caption too long for one
    /// line wraps (#1042), and each extra line adds [`CAP_LINE_H`].
    pub fn height_in(&self, w: f64) -> f64 {
        if self.compact {
            return PAD_COMPACT * 2.0 + LINE_H_COMPACT;
        }
        let cap = match self.caption_lines(w).len() {
            0 => 0.0,
            n => CAP_H + (n - 1) as f64 * CAP_LINE_H,
        };
        PAD * 2.0
            + VALUE_H
            + if self.delta.is_some() { DELTA_H } else { 0.0 }
            + if self.label_line() { DELTA_H } else { 0.0 }
            + cap
            + if self.spark.is_empty() { 0.0 } else { SPARK_H }
            + if self.goal.is_some() { GOAL_H } else { 0.0 }
    }

    /// The caption's lines in a tile `w` px wide (none when it is empty),
    /// wrapped as ggplot-rs wraps text, at most [`CAP_MAX_LINES`] — the last
    /// then ends in "…".
    fn caption_lines(&self, w: f64) -> Vec<String> {
        if self.caption.is_empty() {
            return Vec::new();
        }
        // 600-weight text runs a little wider than the estimate (as
        // dashboard.rs pads it elsewhere)
        let avail = (w - 2.0 * PAD).max(20.0) / 1.08;
        let mut lines = ggplot_rs::render::text::wrap_text(&self.caption, avail, CAP_SIZE);
        if lines.len() > CAP_MAX_LINES {
            lines.truncate(CAP_MAX_LINES);
            let last = &mut lines[CAP_MAX_LINES - 1];
            while !last.is_empty()
                && ggplot_rs::render::text::text_width(&format!("{last}…"), CAP_SIZE) > avail
            {
                last.pop();
            }
            *last = format!("{}…", last.trim_end());
        }
        lines
    }

    /// The `::DELTA_LABEL` has its own line under the change (always — so the
    /// tiles of a strip line up row by row).
    fn label_line(&self) -> bool {
        self.delta.is_some() && self.label.is_some()
    }

    /// The tile as SVG content (no `<svg>` wrapper) for a `w`×`h` box, the
    /// content block centred vertically: the value, the change line (arrow +
    /// change in the good/bad colour), the label (muted), the caption, the
    /// sparkline and the goal bar.
    pub fn body(&self, w: f64, h: f64, o: &RenderOptions) -> String {
        self.draw(w, h, o, true)
    }

    /// [`Kpi::body`] with the content at the top — the tiles of a KPI strip,
    /// so values, changes, captions and sparklines line up across tiles.
    pub fn body_top(&self, w: f64, h: f64, o: &RenderOptions) -> String {
        self.draw(w, h, o, false)
    }

    fn draw(&self, w: f64, h: f64, o: &RenderOptions, center: bool) -> String {
        if self.compact {
            return self.draw_compact(w, h, o);
        }
        let t = &o.theme;
        let c = &t.colors;
        let (fd, fb) = (esc(&t.font.display), esc(&t.font.family));
        let inner = (w - 2.0 * PAD).max(20.0);
        // Long values shrink to fit the tile (~0.6em per glyph at weight 800).
        let chars = self.value.chars().count().max(1) as f64;
        let vsize = (inner / (chars * 0.62)).clamp(16.0, 34.0);
        let mut y = PAD
            + if center {
                (h - self.height_in(w)).max(0.0) / 2.0
            } else {
                0.0
            };
        let mut s = String::new();
        // the theme's KPI number colour (`chrome.kpi_value`; a gradient → its accent)
        // (a `::THRESHOLDS` status wins)
        let value_fill = match t.chrome.kpi_value.as_str() {
            _ if self.text_card => c.heading,
            _ if self.status.is_some() => self.status.map_or(c.ink, |st| st.color(t)),
            "accent" | "gradient" => c.accent,
            _ => c.ink,
        };
        y += VALUE_H;
        s.push_str(&format!(
            "<text class=\"kpi-value\" x=\"{PAD}\" y=\"{:.1}\" font-family=\"{fd}\" font-size=\"{vsize:.0}\" font-weight=\"800\" fill=\"{}\">{}</text>",
            y - 8.0,
            hex(value_fill),
            esc(&self.value)
        ));
        if let Some(d) = &self.delta {
            y += DELTA_H;
            let col = if d.flat {
                c.muted
            } else if d.good {
                c.positive
            } else {
                c.negative
            };
            // the label beside the change, or on the next line when it
            // doesn't fit (cut with "…" when even that is too narrow)
            let wraps = self.label_line();
            let label = self
                .label
                .as_deref()
                .map(|lb| {
                    let pos = if wraps {
                        y += DELTA_H;
                        format!("x=\"{PAD}\" dy=\"{DELTA_H}\"")
                    } else {
                        "dx=\"6\"".into()
                    };
                    let max = ((inner / 6.4) as usize).max(4);
                    let lb = if lb.chars().count() > max {
                        format!("{}…", lb.chars().take(max - 1).collect::<String>())
                    } else {
                        lb.to_string()
                    };
                    format!(
                        "<tspan class=\"kpi-delta-label\" {pos} fill=\"{}\" font-weight=\"500\">{}</tspan>",
                        hex(c.muted),
                        esc(&lb)
                    )
                })
                .unwrap_or_default();
            let line_y = if wraps { y - DELTA_H } else { y };
            s.push_str(&format!(
                "<text class=\"kpi-delta {cls}\" x=\"{PAD}\" y=\"{:.1}\" font-family=\"{fb}\" font-size=\"13\" font-weight=\"700\"><tspan fill=\"{}\">{} {}</tspan>{label}</text>",
                line_y - 5.0,
                hex(col),
                d.arrow,
                esc(&d.text),
                cls = if d.flat {
                    "flat"
                } else if d.good {
                    "good"
                } else {
                    "bad"
                },
            ));
        }
        let cap = self.caption_lines(w);
        if !cap.is_empty() {
            y += CAP_H;
            let lines: String = cap
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let dy = if i == 0 { 0.0 } else { CAP_LINE_H };
                    format!("<tspan x=\"{PAD}\" dy=\"{dy}\">{}</tspan>", esc(l))
                })
                .collect();
            s.push_str(&format!(
                "<text class=\"kpi-caption\" x=\"{PAD}\" y=\"{:.1}\" font-family=\"{fb}\" font-size=\"{CAP_SIZE}\" font-weight=\"600\" fill=\"{}\">{lines}</text>",
                y - 5.0,
                hex(c.muted),
            ));
            y += (cap.len() - 1) as f64 * CAP_LINE_H;
        }
        if self.spark.len() >= 2 {
            let (top, sh) = (y + 8.0, SPARK_H - 12.0);
            y += SPARK_H;
            let sw = inner.min(320.0).max(crate::MIN_DIM as f64);
            // Drawn through the same ggplot-rs path as a standalone
            // `::SPARKLINE` panel / a table's `::SPARKLINE` cell
            // (`render_sparkline`, via `render_with_at`) instead of a
            // hand-rolled `<polygon>`/`<polyline>`/`<circle>` (#419) — one
            // sparkline renderer in the whole crate. #457: a nested panel
            // can't be asked for less than `SPARKLINE_MIN_H` (50px, see its
            // doc comment) without clipping the line's low points, and this
            // strip is only `sh` (30px) tall, so the taller panel is
            // centred on it, the same technique #427 used to fit a table's
            // sparkline cell into its row.
            let sh_req = sh.max(crate::SPARKLINE_MIN_H);
            let sy = top + (sh - sh_req) / 2.0;
            let spark_col = Column::new(
                "value",
                Role::Value(Kind::Sparkline),
                self.spark.iter().map(|&v| Value::Float(v)).collect(),
            );
            if let Ok(frag) = render_with_at(&[spark_col], PAD, sy, sw as u32, sh_req as u32, o) {
                s.push_str(&frag);
            }
        }
        if let Some(g) = &self.goal {
            let top = y + 6.0;
            let bw = inner.min(320.0);
            let fill = if g.reached { c.positive } else { c.accent };
            s.push_str(&format!(
                "<g class=\"kpi-goal\"><rect x=\"{PAD}\" y=\"{top:.1}\" width=\"{bw:.1}\" height=\"6\" rx=\"3\" fill=\"{}\"/>\
                 <rect x=\"{PAD}\" y=\"{top:.1}\" width=\"{:.1}\" height=\"6\" rx=\"3\" fill=\"{}\"/>\
                 <text x=\"{PAD}\" y=\"{:.1}\" font-family=\"{fb}\" font-size=\"11\" font-weight=\"600\" fill=\"{}\">{}</text></g>",
                hex(c.line),
                bw * g.frac.clamp(0.0, 1.0),
                hex(fill),
                top + 20.0,
                hex(c.muted),
                esc(&g.text)
            ));
        }
        s
    }

    /// #405: a `::KPI_SIZE` `'compact'` tile — one line (`::LABEL`, the
    /// value, the change), vertically centred; no sparkline / goal (there's
    /// no room in a ~32–40 px row — see [`Kpi::height`]).
    fn draw_compact(&self, w: f64, h: f64, o: &RenderOptions) -> String {
        let _ = w; // the line wraps in the browser's CSS; the SVG just centres it
        let t = &o.theme;
        let c = &t.colors;
        let fb = esc(&t.font.family);
        let y = (h / 2.0 + 5.0).max(PAD_COMPACT + 11.0);
        let value_fill = match t.chrome.kpi_value.as_str() {
            _ if self.text_card => c.heading,
            _ if self.status.is_some() => self.status.map_or(c.ink, |st| st.color(t)),
            "accent" | "gradient" => c.accent,
            _ => c.ink,
        };
        let cap = if self.caption.is_empty() {
            String::new()
        } else {
            format!(
                "<tspan font-size=\"11\" font-weight=\"700\" fill=\"{}\">{} </tspan>",
                hex(c.muted),
                esc(&self.caption)
            )
        };
        let delta = self
            .delta
            .as_ref()
            .map(|d| {
                let col = if d.flat {
                    c.muted
                } else if d.good {
                    c.positive
                } else {
                    c.negative
                };
                format!(
                    " <tspan font-size=\"12\" font-weight=\"700\" fill=\"{}\">{} {}</tspan>",
                    hex(col),
                    d.arrow,
                    esc(&d.text)
                )
            })
            .unwrap_or_default();
        format!(
            "<text class=\"kpi-value kpi-compact\" x=\"{PAD_COMPACT}\" y=\"{y:.1}\" font-family=\"{fb}\">{cap}<tspan font-size=\"18\" font-weight=\"800\" fill=\"{}\">{}</tspan>{delta}</text>",
            hex(value_fill),
            esc(&self.value)
        )
    }
}

/// Tile padding and the heights of its blocks (px).
const PAD: f64 = 14.0;
const VALUE_H: f64 = 40.0;
const DELTA_H: f64 = 20.0;
const CAP_H: f64 = 18.0;
/// The caption's font size, each wrapped line after its first (#1042), and
/// the most lines it takes.
const CAP_SIZE: f64 = 12.0;
const CAP_LINE_H: f64 = 15.0;
const CAP_MAX_LINES: usize = 3;
const SPARK_H: f64 = 42.0;
const GOAL_H: f64 = 30.0;
/// `::KPI_SIZE` `'compact'` tile padding and its one line's height (px) —
/// also the per-tile floor `dashboard::compact_flags`'s strip layout and
/// `lint.rs` `fit_ref::KPI_MIN_COMPACT` use; keep in sync with
/// `web/app.js`'s `MIN_KPI_COMPACT`.
const PAD_COMPACT: f64 = 7.0;
const LINE_H_COMPACT: f64 = 22.0;

#[cfg(test)]
mod tests {
    use super::*;

    fn en() -> Locale {
        Locale::default()
    }

    /// #877: a change that prints as zero is flat — `±`, neither good nor
    /// bad — while a small real one keeps its arrow.
    #[test]
    fn zero_change_is_flat() {
        let l = en();
        let d = delta(
            0.935,
            0.935,
            MetricFmt::Percent,
            DeltaFormat::Pct,
            false,
            &l,
        )
        .unwrap();
        assert_eq!((d.arrow, d.flat), ("±", true), "{}", d.text);
        let d = delta(
            1000.2,
            1000.0,
            MetricFmt::Plain,
            DeltaFormat::Pct,
            false,
            &l,
        )
        .unwrap();
        assert_eq!((d.arrow, d.flat), ("±", true), "rounds to 0%: {}", d.text);
        let d = delta(
            1100.0,
            1000.0,
            MetricFmt::Plain,
            DeltaFormat::Pct,
            false,
            &l,
        )
        .unwrap();
        assert_eq!((d.arrow, d.flat), ("▲", false));
    }

    #[test]
    fn delta_formats() {
        let l = en();
        let d = delta(
            1100.0,
            1000.0,
            MetricFmt::Money,
            DeltaFormat::Pct,
            false,
            &l,
        )
        .unwrap();
        assert_eq!((d.arrow, d.text.as_str(), d.good), ("▲", "10%", true));
        assert_eq!(d.abs, None);
        let d = delta(
            1100.0,
            1000.0,
            MetricFmt::Money,
            DeltaFormat::Abs,
            false,
            &l,
        )
        .unwrap();
        assert_eq!(d.text, "+$100");
        assert_eq!(d.pct, None);
        let d = delta(
            900.0,
            1000.0,
            MetricFmt::Money,
            DeltaFormat::Both,
            false,
            &l,
        )
        .unwrap();
        assert_eq!(
            (d.arrow, d.text.as_str(), d.good),
            ("▼", "10% (−$100)", false)
        );
        // compact and plain formats
        let d = delta(
            13_400.0,
            12_200.0,
            MetricFmt::Compact,
            DeltaFormat::Abs,
            false,
            &l,
        )
        .unwrap();
        assert_eq!(d.text, "+1.2K");
        let d = delta(3.5, 3.25, MetricFmt::Plain, DeltaFormat::Abs, false, &l).unwrap();
        assert_eq!(d.text, "+0.25");
        // a small money change keeps its cents
        let d = delta(59.12, 59.2, MetricFmt::Money, DeltaFormat::Abs, false, &l).unwrap();
        assert_eq!(d.text, "−$0.08");
        let de = Locale::from_tag("de-DE").unwrap();
        let d = delta(59.2, 59.0, MetricFmt::Money, DeltaFormat::Abs, false, &de).unwrap();
        assert_eq!(d.text, "+0,2 €");
        // money ≥ 1M is compact
        let d = delta(3.0e6, 1.5e6, MetricFmt::Money, DeltaFormat::Both, false, &l).unwrap();
        assert_eq!(d.text, "100% (+$1.5M)");
    }

    #[test]
    fn percent_kpi_changes_in_points() {
        let l = en();
        let d = delta(56.5, 54.2, MetricFmt::Percent, DeltaFormat::Both, false, &l).unwrap();
        assert_eq!(d.text, "4.2% (+2.3 pp)");
        let d = delta(54.2, 56.5, MetricFmt::Percent, DeltaFormat::Abs, false, &l).unwrap();
        assert_eq!(d.text, "−2.3 pp");
        let d = delta(56.5, 56.44, MetricFmt::Percent, DeltaFormat::Abs, false, &l).unwrap();
        assert_eq!(d.text, "+0.06 pp");
        // a locale with a space before % drops it too
        let de = Locale::from_tag("de-DE").unwrap();
        let d = delta(56.5, 54.2, MetricFmt::Percent, DeltaFormat::Abs, false, &de).unwrap();
        assert_eq!(d.text, "+2,3 pp");
    }

    #[test]
    fn lower_good_flips_the_colour_not_the_arrow() {
        let l = en();
        let d = delta(5.0, 4.0, MetricFmt::Percent, DeltaFormat::Pct, true, &l).unwrap();
        assert_eq!((d.arrow, d.up, d.good), ("▲", true, false));
        let d = delta(3.0, 4.0, MetricFmt::Percent, DeltaFormat::Pct, true, &l).unwrap();
        assert_eq!((d.arrow, d.up, d.good), ("▼", false, true));
    }

    #[test]
    fn missing_or_zero_comparison() {
        let l = en();
        // NULL comparison (::PERIOD compare=none) → no delta
        assert!(delta(
            5.0,
            f64::NAN,
            MetricFmt::Plain,
            DeltaFormat::Both,
            false,
            &l
        )
        .is_none());
        // prev = 0: no percentage, the absolute part only (even for 'pct')
        let d = delta(250.0, 0.0, MetricFmt::Money, DeltaFormat::Pct, false, &l).unwrap();
        assert_eq!((d.pct.as_deref(), d.text.as_str()), (None, "+$250"));
        let d = delta(250.0, 0.0, MetricFmt::Money, DeltaFormat::Both, false, &l).unwrap();
        assert_eq!(d.text, "+$250");
        // no change: no sign
        let d = delta(7.0, 7.0, MetricFmt::Plain, DeltaFormat::Both, false, &l).unwrap();
        assert_eq!(d.text, "0% (0)");
    }

    #[test]
    fn delta_format_parses() {
        assert_eq!(DeltaFormat::parse("BOTH"), Some(DeltaFormat::Both));
        assert_eq!(DeltaFormat::parse(" abs "), Some(DeltaFormat::Abs));
        assert_eq!(DeltaFormat::parse(""), Some(DeltaFormat::Pct));
        assert_eq!(DeltaFormat::parse("absolutely"), None);
    }

    #[test]
    fn goal_progress() {
        let l = en();
        let g = goal(984_000.0, 1_200_000.0, MetricFmt::Money, &l).unwrap();
        assert_eq!(g.text, "82% of goal $1.2M");
        assert!(!g.reached);
        let g = goal(130.0, 100.0, MetricFmt::Plain, &l).unwrap();
        assert!(g.reached && (g.frac - 1.3).abs() < 1e-9);
        assert_eq!(g.text, "130% of goal 100");
        assert!(goal(1.0, 0.0, MetricFmt::Plain, &l).is_none());
        assert!(goal(1.0, f64::NAN, MetricFmt::Plain, &l).is_none());
    }

    #[test]
    fn sparkline_lists() {
        assert_eq!(
            spark_values(&Value::Str("[1, 2.5, null, \"4\"]".into())),
            vec![1.0, 2.5, 4.0]
        );
        assert!(spark_values(&Value::Str("12".into())).is_empty());
        assert!(spark_values(&Value::Float(3.0)).is_empty());
    }

    #[test]
    fn sparkbar_pairs() {
        assert_eq!(
            spark_pairs(&Value::Str(
                r#"[{"ref":0.1,"cur":0.3},{"ref":0.3,"cur":"0.3"},{"ref":null,"cur":0.2}]"#.into()
            )),
            vec![(0.1, 0.3), (0.3, 0.3)]
        );
        assert!(spark_pairs(&Value::Str("[1,2,3]".into())).is_empty());
        assert!(spark_pairs(&Value::Str("12".into())).is_empty());
        assert!(spark_pairs(&Value::Float(3.0)).is_empty());
    }

    #[test]
    fn kpi_from_columns() {
        let col = |role, v: Value| Column::new("c", role, vec![v]);
        let cols = vec![
            col(Role::Metric(MetricFmt::Money), Value::Float(984_000.0)),
            col(Role::Delta, Value::Float(800_000.0)),
            col(Role::DeltaFormat, Value::Str("both".into())),
            col(Role::DeltaLabel, Value::Str("vs Aug 2026".into())),
            col(Role::Value(Kind::Sparkline), Value::Str("[1,3,2,5]".into())),
            col(Role::RefLine, Value::Float(1_200_000.0)),
            col(Role::Label, Value::Str("Revenue".into())),
        ];
        let k = Kpi::from_columns(&cols, &en(), false).unwrap();
        assert_eq!(k.value, "$984,000");
        assert_eq!(k.delta.as_ref().unwrap().text, "23% (+$184,000)");
        assert_eq!(k.label.as_deref(), Some("vs Aug 2026"));
        assert_eq!(k.spark, vec![1.0, 3.0, 2.0, 5.0]);
        assert_eq!(k.goal.as_ref().unwrap().text, "82% of goal $1.2M");
        assert_eq!(k.caption, "Revenue");
        // a NULL comparison hides the delta and its label
        let mut c2 = cols.clone();
        c2[1] = col(Role::Delta, Value::Na);
        let k2 = Kpi::from_columns(&c2, &en(), false).unwrap();
        assert!(k2.delta.is_none() && k2.label.is_none());
        assert!(k2.height() < k.height());
        // a table is never a KPI
        let mut t = cols.clone();
        t.push(col(Role::Table, Value::Na));
        assert!(Kpi::from_columns(&t, &en(), false).is_none());
        // ::KPI_SIZE 'compact' on the tile itself — one line, no sparkline/goal
        let mut c3 = cols.clone();
        c3.push(col(Role::KpiSize, Value::Str("compact".into())));
        let k3 = Kpi::from_columns(&c3, &en(), false).unwrap();
        assert!(k3.compact);
        assert!(k3.height() < k2.height());
        // inherited from an enclosing ::GROUP box, unless this tile overrides it
        let k4 = Kpi::from_columns(&cols, &en(), true).unwrap();
        assert!(k4.compact);
        let mut c5 = cols;
        c5.push(col(Role::KpiSize, Value::Str("normal".into())));
        let k5 = Kpi::from_columns(&c5, &en(), true).unwrap();
        assert!(!k5.compact);
    }

    // #457 follow-up: once the sparkline scaled to its own min/max instead of
    // a zero baseline, a KPI tile's thin (~30px) strip exposed a mismatch
    // between the plotting engine's own minimum plot-area height
    // (`SPARKLINE_MIN_H`, 50px — see its doc comment) and the strip's small
    // declared viewBox — every dip below the strip's own height got clipped
    // off, turning one continuous line into separate humps.
    // `render_sparkline` now never draws into a viewBox shorter than that
    // floor, and this tile (like a table's `::SPARKLINE` cell) requests at
    // least the floor and centres its smaller visible strip on the taller
    // panel, so the viewBox always matches what was actually laid out.
    #[test]
    fn kpi_sparkline_minima_stay_inside_the_strip() {
        let o = RenderOptions::default();
        let k = Kpi {
            value: "$1,013".into(),
            caption: "Revenue".into(),
            delta: None,
            label: None,
            // a real zigzag with low dips, not a monotonic line — a clipped
            // bottom would otherwise go unnoticed
            spark: vec![1005.0, 1010.0, 1000.0, 1012.0, 1001.0, 1013.0, 1000.0],
            goal: None,
            text_card: false,
            status: None,
            compact: false,
        };
        let s = k.body(300.0, k.height(), &o);
        let line_at = s
            .find("data-geom=\"line\"")
            .expect("a drawn sparkline line");
        let svg_open = s[..line_at].rfind("<svg ").expect("its own nested <svg>");
        let svg_close =
            line_at + s[line_at..].find("</svg>").expect("a closing </svg>") + "</svg>".len();
        let frag = &s[svg_open..svg_close];
        let viewbox = frag
            .split("viewBox=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .expect("a viewBox");
        let h: f64 = viewbox
            .split_whitespace()
            .nth(3)
            .and_then(|n| n.parse().ok())
            .expect("a viewBox height");
        let mut ys: Vec<f64> = Vec::new();
        for pts in frag.split("points=\"").skip(1) {
            let pts = pts.split('"').next().unwrap_or("");
            ys.extend(
                pts.split(' ')
                    .filter_map(|p| p.split(',').nth(1))
                    .filter_map(|y| y.parse::<f64>().ok()),
            );
        }
        assert!(!ys.is_empty(), "expected drawn points: {frag}");
        let (mn, mx) = ys
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| {
                (a.min(v), b.max(v))
            });
        assert!(
            mn > -0.5 && mx < h + 0.5,
            "sparkline content (y {mn}..{mx}) must stay inside its own \
             {h}px-tall viewBox, not clipped: {frag}"
        );
    }

    #[test]
    fn tile_svg_has_every_part_in_theme_colours() {
        let o = RenderOptions::default();
        let k = Kpi {
            value: "$984,000".into(),
            caption: "Revenue".into(),
            delta: delta(
                900.0,
                1000.0,
                MetricFmt::Money,
                DeltaFormat::Pct,
                true,
                &en(),
            ),
            label: Some("vs <prev>".into()),
            spark: vec![1.0, 2.0, 1.5],
            goal: goal(5.0, 4.0, MetricFmt::Plain, &en()),
            text_card: false,
            status: None,
            compact: false,
        };
        let s = k.body(300.0, k.height(), &o);
        let c = &o.theme.colors;
        assert!(s.contains("class=\"kpi-delta good\""), "{s}");
        assert!(
            s.contains(&format!("<tspan fill=\"{}\">▼ 10%", hex(c.positive))),
            "{s}"
        );
        assert!(s.contains("vs &lt;prev&gt;"), "{s}");
        // #419: the sparkline is now drawn through `render_sparkline` (via
        // `render_with_at`), the same ggplot-rs line/point geoms a
        // standalone `::SPARKLINE` panel or a table's `::SPARKLINE` cell
        // use (#427's `table_sparkline_cell_is_drawn_not_dropped`) — no
        // hand-rolled `<polyline>`/`<circle>` left to assert against.
        assert!(s.contains("data-geom=\"line\""), "{s}");
        assert!(s.contains("data-geom=\"point\""), "{s}");
        assert!(s.contains("125% of goal 4"), "{s}");
        assert!(s.contains(&format!("fill=\"{}\"", hex(c.positive))));
    }

    /// #405: a `'compact'::KPI_SIZE` tile is one short line — value, label
    /// and delta inline, no sparkline / goal — at its own, lower minimum.
    #[test]
    fn compact_tile_is_one_line_without_spark_or_goal() {
        let o = RenderOptions::default();
        let k = Kpi {
            value: "$984,000".into(),
            caption: "Revenue".into(),
            delta: delta(
                900.0,
                1000.0,
                MetricFmt::Money,
                DeltaFormat::Pct,
                true,
                &en(),
            ),
            label: Some("vs last month".into()),
            spark: vec![1.0, 2.0, 1.5],
            goal: goal(5.0, 4.0, MetricFmt::Plain, &en()),
            text_card: false,
            status: None,
            compact: true,
        };
        assert_eq!(k.height(), 36.0);
        let s = k.body(300.0, k.height(), &o);
        assert!(s.contains("kpi-compact"), "{s}");
        assert!(
            s.contains("Revenue") && s.contains("$984,000") && s.contains("▼ 10%"),
            "{s}"
        );
        // no sparkline / goal markup at all in the compact line
        assert!(!s.contains("kpi-spark") && !s.contains("kpi-goal"), "{s}");
        // the label line's own text ("vs last month") has no room either
        assert!(!s.contains("vs last month"), "{s}");
    }

    /// #1042: a caption wider than the tile wraps onto more lines (the tile
    /// grows), as the page's `.metric-cap` does, instead of being cut at the
    /// tile edge mid-word; past three lines the last ends in "…".
    #[test]
    fn a_long_caption_wraps_and_the_tile_grows() {
        let o = RenderOptions::default();
        let k = Kpi {
            value: "5".into(),
            caption: "Without a qualified backup".into(),
            delta: None,
            label: None,
            spark: vec![],
            goal: None,
            text_card: false,
            status: None,
            compact: false,
        };
        // wide: one line, the natural height unchanged
        assert_eq!(k.height_in(400.0), k.height());
        let s = k.body(400.0, k.height_in(400.0), &o);
        assert_eq!(s.matches("<tspan").count(), 1, "{s}");
        // a 150 px tile (5 in a row at 800): two lines, every word whole
        let h = k.height_in(150.0);
        assert!(h > k.height(), "{h}");
        let s = k.body(150.0, h, &o);
        assert_eq!(s.matches("<tspan").count(), 2, "{s}");
        for word in ["Without", "qualified", "backup"] {
            assert!(s.contains(word), "{word}: {s}");
        }
        // very narrow: at most three lines, the last cut with "…"
        let k = Kpi {
            caption: "Parts from this supplier without any qualified second source".into(),
            ..k
        };
        let s = k.body(90.0, k.height_in(90.0), &o);
        assert_eq!(s.matches("<tspan").count(), 3, "{s}");
        assert!(s.contains('…'), "{s}");
    }
}
