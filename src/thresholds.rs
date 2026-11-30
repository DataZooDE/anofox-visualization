//! Threshold rules (`::THRESHOLDS`, #30): one rule set gives a value a status
//! — good / warn / bad (or neutral) — and the same status colours a KPI value,
//! a gauge's zones, a chart's threshold lines and table cells, in the theme's
//! semantic colours (`positive` / `warning` / `negative` / `muted`).
//!
//! A rule set is `cond:status` rules separated by `;` (or `,`), checked in
//! order — the first match wins:
//!
//! ```text
//! '<0:bad; 0..0.05:warn; >0.05:good'
//! '<80:bad; <95:warn; else:good'       -- `else` / `*` (or a bare status) catches the rest
//! '>=1.2M:good; >=1M:warn; bad'        -- k / M / B suffixes, `5%` = 0.05
//! ```
//!
//! Conditions: `<x`, `<=x`, `>x`, `>=x`, `=x`, `a..b` (inclusive). Statuses:
//! `good` (`ok`, `positive`, `green`), `warn` (`warning`, `amber`, `yellow`),
//! `bad` (`critical`, `negative`, `red`, `alert`), `neutral` (`muted`, `none`).
//!
//! A table directive names columns, `|`-separated:
//! `'Margin %: <10:bad; <15:warn; good | accuracy: <0.85:bad'`.

use crate::theme::{ResolvedTheme, Rgb};

/// A value's status under a rule set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Good,
    Warn,
    Bad,
    Neutral,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Good => "good",
            Status::Warn => "warn",
            Status::Bad => "bad",
            Status::Neutral => "neutral",
        }
    }

    fn parse(s: &str) -> Option<Status> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "good" | "ok" | "positive" | "green" => Status::Good,
            "warn" | "warning" | "amber" | "yellow" => Status::Warn,
            "bad" | "critical" | "negative" | "red" | "alert" => Status::Bad,
            "neutral" | "muted" | "none" => Status::Neutral,
            _ => return None,
        })
    }

    /// Ordering for "the worse of two": neutral < good < warn < bad.
    fn severity(self) -> u8 {
        match self {
            Status::Neutral => 0,
            Status::Good => 1,
            Status::Warn => 2,
            Status::Bad => 3,
        }
    }

    /// The theme's semantic colour for this status.
    pub fn color(self, t: &ResolvedTheme) -> Rgb {
        match self {
            Status::Good => t.colors.positive,
            Status::Warn => t.colors.warning,
            Status::Bad => t.colors.negative,
            Status::Neutral => t.colors.muted,
        }
    }

    /// The tile fill for this status on a heatmap / calendar / track
    /// ([`ResolvedTheme::status_tiles`]).
    pub fn tile(self, t: &ResolvedTheme) -> Rgb {
        let [good, warn, bad] = t.status_tiles();
        match self {
            Status::Good => good,
            Status::Warn => warn,
            Status::Bad => bad,
            Status::Neutral => t.neutral_tile(),
        }
    }
}

/// One `cond:status` rule; `None` bounds are open (`else` has neither).
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    /// Lower bound and whether it is inclusive.
    pub lo: Option<(f64, bool)>,
    /// Upper bound and whether it is inclusive.
    pub hi: Option<(f64, bool)>,
    pub status: Status,
    /// The condition as written (for tooltips).
    pub text: String,
}

impl Rule {
    fn matches(&self, v: f64) -> bool {
        let lo_ok = self
            .lo
            .is_none_or(|(b, inc)| if inc { v >= b } else { v > b });
        let hi_ok = self
            .hi
            .is_none_or(|(b, inc)| if inc { v <= b } else { v < b });
        lo_ok && hi_ok
    }
}

/// A contiguous stretch of values with one status ([`Rules::bands`]); `None`
/// bounds are open, the flags say whether the bound belongs to the band.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    pub lo: Option<(f64, bool)>,
    pub hi: Option<(f64, bool)>,
    pub status: Status,
}

impl Band {
    pub fn contains(&self, v: f64) -> bool {
        Rule {
            lo: self.lo,
            hi: self.hi,
            status: self.status,
            text: String::new(),
        }
        .matches(v)
    }

    /// The band as a legend reads it — `≥ 50`, `20–50`, `< 20`, `= 0` —
    /// with `fmt` writing the numbers.
    pub fn label(&self, fmt: impl Fn(f64) -> String) -> String {
        match (self.lo, self.hi) {
            (None, None) => "all".into(),
            (None, Some((b, inc))) => format!("{} {}", if inc { "≤" } else { "<" }, fmt(b)),
            (Some((a, inc)), None) => format!("{} {}", if inc { "≥" } else { ">" }, fmt(a)),
            (Some((a, _)), Some((b, _))) if a == b => format!("= {}", fmt(a)),
            (Some((a, _)), Some((b, _))) => format!("{}–{}", fmt(a), fmt(b)),
        }
    }
}

/// An ordered rule set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rules {
    pub rules: Vec<Rule>,
}

/// A number with an optional `%` (÷100) or `k` / `M` / `B` suffix.
fn number(s: &str) -> Option<f64> {
    let t = s.trim().replace('_', "");
    let (body, mul) = match t.chars().last()? {
        '%' => (&t[..t.len() - 1], 0.01),
        'k' | 'K' => (&t[..t.len() - 1], 1e3),
        'M' => (&t[..t.len() - 1], 1e6),
        'B' => (&t[..t.len() - 1], 1e9),
        _ => (t.as_str(), 1.0),
    };
    body.trim()
        .parse::<f64>()
        .ok()
        .map(|f| f * mul)
        .filter(|f| f.is_finite())
}

/// Parse a condition into (lo, hi) bounds; `None` when it isn't one.
#[allow(clippy::type_complexity)]
fn condition(c: &str) -> Option<(Option<(f64, bool)>, Option<(f64, bool)>)> {
    let c = c.trim();
    if matches!(
        c.to_ascii_lowercase().as_str(),
        "else" | "*" | "default" | "otherwise"
    ) {
        return Some((None, None));
    }
    for (op, f) in [
        ("<=", (|x| (None, Some((x, true)))) as fn(f64) -> _),
        (">=", |x| (Some((x, true)), None)),
        ("==", |x| (Some((x, true)), Some((x, true)))),
        ("<", |x| (None, Some((x, false)))),
        (">", |x| (Some((x, false)), None)),
        ("=", |x| (Some((x, true)), Some((x, true)))),
    ] {
        if let Some(rest) = c.strip_prefix(op) {
            return number(rest).map(f);
        }
    }
    let (a, b) = c.split_once("..")?;
    let (a, b) = (number(a)?, number(b)?);
    Some((Some((a.min(b), true)), Some((a.max(b), true))))
}

impl Rules {
    /// Parse `'<0:bad; 0..0.05:warn; >0.05:good'`.
    pub fn parse(spec: &str) -> Result<Rules, String> {
        let mut rules = Vec::new();
        for part in spec
            .split([';', ','])
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            let (cond, status) = match part.rsplit_once(':') {
                Some((c, s)) => (c.trim(), s.trim()),
                None => ("else", part), // a bare status catches the rest
            };
            let status = Status::parse(status).ok_or_else(|| {
                format!("::THRESHOLDS rule `{part}`: unknown status `{status}` (good, warn, bad, neutral)")
            })?;
            let (lo, hi) = condition(cond).ok_or_else(|| {
                format!("::THRESHOLDS rule `{part}`: the condition must be <x, <=x, >x, >=x, =x, a..b or else")
            })?;
            rules.push(Rule {
                lo,
                hi,
                status,
                text: cond.to_string(),
            });
            if rules.len() > 64 {
                return Err("::THRESHOLDS has more than 64 rules".into());
            }
        }
        if rules.is_empty() {
            return Err("::THRESHOLDS is empty — e.g. '<0:bad; <0.05:warn; good'".into());
        }
        Ok(Rules { rules })
    }

    /// The first matching rule (non-finite values have no status).
    pub fn rule_for(&self, v: f64) -> Option<&Rule> {
        if !v.is_finite() {
            return None;
        }
        self.rules.iter().find(|r| r.matches(v))
    }

    /// The status of `v`: the first matching rule's.
    pub fn status(&self, v: f64) -> Option<Status> {
        self.rule_for(v).map(|r| r.status)
    }

    /// Every finite rule bound, sorted and deduplicated.
    fn cuts(&self) -> Vec<f64> {
        let mut c: Vec<f64> = self
            .rules
            .iter()
            .flat_map(|r| [r.lo, r.hi])
            .flatten()
            .map(|(b, _)| b)
            .collect();
        c.sort_by(f64::total_cmp);
        c.dedup();
        c
    }

    /// Where the status changes: each bound whose two sides differ, with the
    /// worse of the two statuses (the line marks entering the worse zone).
    pub fn boundaries(&self) -> Vec<(f64, Status)> {
        let side = |v: f64| self.status(v).unwrap_or(Status::Neutral);
        self.cuts()
            .into_iter()
            .filter_map(|c| {
                let d = 1e-9 * c.abs().max(1.0);
                let (a, b) = (side(c - d), side(c + d));
                (a != b).then(|| (c, if a.severity() >= b.severity() { a } else { b }))
            })
            .collect()
    }

    /// Contiguous zones over `[min, max]` (a gauge's range): `(from, to,
    /// status)`, neighbours of equal status merged; values without a rule are
    /// neutral.
    pub fn zones(&self, min: f64, max: f64) -> Vec<(f64, f64, Status)> {
        let mut edges = vec![min];
        edges.extend(self.cuts().into_iter().filter(|c| *c > min && *c < max));
        edges.push(max);
        let mut out: Vec<(f64, f64, Status)> = Vec::new();
        for w in edges.windows(2) {
            let s = self.status((w[0] + w[1]) / 2.0).unwrap_or(Status::Neutral);
            match out.last_mut() {
                Some(last) if last.2 == s => last.1 = w[1],
                _ => out.push((w[0], w[1], s)),
            }
        }
        out
    }

    /// The whole number line split into status bands, low to high:
    /// neighbours of equal status merged, a point rule (`=0:bad`) its own
    /// band, values without a rule neutral. `'>=50:bad; >=20:warn; good'` →
    /// `< 20` good, `20–50` warn, `≥ 50` bad.
    pub fn bands(&self) -> Vec<Band> {
        let side = |v: f64| self.status(v).unwrap_or(Status::Neutral);
        let cuts = self.cuts();
        let mut out: Vec<Band> = Vec::new();
        let mut push = |lo: Option<(f64, bool)>, hi: Option<(f64, bool)>, status: Status| match out
            .last_mut()
        {
            Some(last) if last.status == status => last.hi = hi,
            _ => out.push(Band { lo, hi, status }),
        };
        if cuts.is_empty() {
            push(None, None, side(0.0));
            return out;
        }
        let step = |c: f64| c.abs().max(1.0);
        push(None, Some((cuts[0], false)), side(cuts[0] - step(cuts[0])));
        for (i, &c) in cuts.iter().enumerate() {
            push(Some((c, true)), Some((c, true)), side(c));
            let next = cuts.get(i + 1).copied();
            let mid = next.map_or(c + step(c), |n| (c + n) / 2.0);
            push(Some((c, false)), next.map(|n| (n, false)), side(mid));
        }
        out
    }

    pub fn to_json(&self) -> serde_json::Value {
        let bound = |b: Option<(f64, bool)>| match b {
            Some((x, inc)) => serde_json::json!([x, inc]),
            None => serde_json::Value::Null,
        };
        serde_json::Value::Array(
            self.rules
                .iter()
                .map(|r| {
                    serde_json::json!({
                        "lo": bound(r.lo), "hi": bound(r.hi),
                        "status": r.status.as_str(), "text": r.text,
                    })
                })
                .collect(),
        )
    }
}

/// A table directive: `'Margin %: <10:bad; good | accuracy: <0.85:bad'` →
/// `(column, rules)` per `|` group. A group without a column name has `None`.
pub fn parse_table(spec: &str) -> Result<Vec<(Option<String>, Rules)>, String> {
    let mut out = Vec::new();
    for group in spec.split('|').map(str::trim).filter(|g| !g.is_empty()) {
        let named = group.split_once(':').filter(|(name, _)| {
            let n = name.trim();
            !n.is_empty() && condition(n).is_none() && Status::parse(n).is_none()
        });
        match named {
            Some((name, rules)) => out.push((Some(name.trim().to_string()), Rules::parse(rules)?)),
            None => out.push((None, Rules::parse(group)?)),
        }
    }
    if out.is_empty() {
        return Err("::THRESHOLDS is empty — e.g. 'Margin %: <10:bad; <15:warn; good'".into());
    }
    Ok(out)
}

/// `parse_table` as JSON for the browser: `{"ok":true,"groups":[{"column":…,
/// "rules":[{"lo":[x,incl]|null,"hi":…,"status":"good","text":"<0"}]}]}` or
/// `{"ok":false,"error":"…"}`.
pub fn table_json(spec: &str) -> String {
    match parse_table(spec) {
        Ok(groups) => serde_json::json!({
            "ok": true,
            "groups": groups.iter().map(|(c, r)| serde_json::json!({"column": c, "rules": r.to_json()})).collect::<Vec<_>>(),
        }),
        Err(e) => serde_json::json!({"ok": false, "error": e}),
    }
    .to_string()
}

/// The colour a `::COLORS` level map gives a `::CATEGORY` level: a status
/// (the theme's semantic colour, so dark mode and the colour-blind theme
/// follow) or a fixed `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LevelColor {
    Status(Status),
    Hex(Rgb),
}

impl LevelColor {
    pub fn rgb(self, t: &ResolvedTheme) -> Rgb {
        match self {
            LevelColor::Status(s) => s.color(t),
            LevelColor::Hex(c) => c,
        }
    }
}

/// True when a `::COLORS` value is a level map (`'Critical:bad; …'`) rather
/// than a gauge's comma-separated zone colours.
pub fn is_level_map(spec: &str) -> bool {
    spec.contains(':')
}

/// A `::COLORS` level map: `'Critical:bad; Watch:warn; OK:good'` (`;` or `,`
/// between entries) → `(level, colour)` in the written order, which is also
/// the legend order. A colour is a status word (`good` / `warn` / `bad` /
/// `neutral` and their aliases) or `#rrggbb`.
pub fn parse_level_colors(spec: &str) -> Result<Vec<(String, LevelColor)>, String> {
    let mut out = Vec::new();
    for entry in level_entries(spec)
        .into_iter()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        let Some((level, colour)) = entry.rsplit_once(':') else {
            return Err(format!(
                "::COLORS entry '{entry}' needs 'level:status', e.g. 'Critical:bad'"
            ));
        };
        let c = colour.trim();
        let lc = match Status::parse(c) {
            Some(s) => LevelColor::Status(s),
            None => LevelColor::Hex(hex(c).ok_or_else(|| {
                format!(
                    "::COLORS '{entry}': '{c}' is no status (good, warn, bad, neutral) or #rrggbb"
                )
            })?),
        };
        out.push((level.trim().to_string(), lc));
    }
    if out.is_empty() {
        return Err("::COLORS is empty — e.g. 'Critical:bad; Watch:warn; OK:good'".into());
    }
    Ok(out)
}

/// A level map's entries: split at `;` and `,`, except a `,` between two
/// digits — a decimal comma in a German / French level name (`'≈ innerhalb
/// ±2,5 %:neutral; ▼ unter −2,5 %:bad'`, #1432).
fn level_entries(spec: &str) -> Vec<&str> {
    let b = spec.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        let decimal = c == b','
            && i > 0
            && b[i - 1].is_ascii_digit()
            && b.get(i + 1).is_some_and(u8::is_ascii_digit);
        if (c == b';' || c == b',') && !decimal {
            out.push(&spec[start..i]);
            start = i + 1;
        }
    }
    out.push(&spec[start..]);
    out
}

/// A colour word as `::COLORS` reads it: a status (`good`, `warn`, `bad`,
/// `neutral` and their aliases) or `#rrggbb`.
pub fn level_color(c: &str) -> Option<LevelColor> {
    let c = c.trim();
    Status::parse(c)
        .map(LevelColor::Status)
        .or_else(|| hex(c).map(LevelColor::Hex))
}

fn hex(s: &str) -> Option<Rgb> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some((p(0)?, p(2)?, p(4)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_colors_map_levels_to_states() {
        let m = parse_level_colors("Critical:bad; Watch:warn, OK:good; Other:#112233").unwrap();
        assert_eq!(m[0], ("Critical".into(), LevelColor::Status(Status::Bad)));
        assert_eq!(m[1], ("Watch".into(), LevelColor::Status(Status::Warn)));
        assert_eq!(m[2], ("OK".into(), LevelColor::Status(Status::Good)));
        assert_eq!(m[3], ("Other".into(), LevelColor::Hex((0x11, 0x22, 0x33))));
        // #1432: a decimal comma stays in the level name
        let m = parse_level_colors("≈ innerhalb ±2,5 %:neutral; ▼ unter −2,5 %:bad").unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].0, "≈ innerhalb ±2,5 %");
        assert_eq!(m[1].0, "▼ unter −2,5 %");
        assert!(parse_level_colors("Critical:purple").is_err());
        assert!(parse_level_colors("Critical").is_err());
        assert!(is_level_map("a:bad") && !is_level_map("#ff0000,#00ff00"));
    }

    #[test]
    fn first_match_wins() {
        let r = Rules::parse("<0:bad; 0..0.05:warn; >0.05:good").unwrap();
        assert_eq!(r.status(-1.0), Some(Status::Bad));
        assert_eq!(r.status(0.0), Some(Status::Warn));
        assert_eq!(r.status(0.05), Some(Status::Warn));
        assert_eq!(r.status(0.2), Some(Status::Good));
        assert_eq!(r.status(f64::NAN), None);
        let r = Rules::parse("<80:bad, <95:warn, else:good").unwrap();
        assert_eq!(r.status(79.9), Some(Status::Bad));
        assert_eq!(r.status(80.0), Some(Status::Warn));
        assert_eq!(r.status(120.0), Some(Status::Good));
    }

    #[test]
    fn suffixes_aliases_and_bare_status() {
        let r = Rules::parse(">=1.2M:ok; >=900k:warning; critical").unwrap();
        assert_eq!(r.status(1.3e6), Some(Status::Good));
        assert_eq!(r.status(1.0e6), Some(Status::Warn));
        assert_eq!(r.status(1.0), Some(Status::Bad));
        let r = Rules::parse("<5%:good; bad").unwrap();
        assert_eq!(r.status(0.04), Some(Status::Good));
        assert_eq!(r.status(0.06), Some(Status::Bad));
    }

    #[test]
    fn bad_rules_are_errors() {
        assert!(Rules::parse("").is_err());
        assert!(Rules::parse("<0:purple").is_err());
        assert!(Rules::parse("around 5:good").is_err());
    }

    #[test]
    fn boundaries_and_zones() {
        let r = Rules::parse("<50:bad; <80:warn; good").unwrap();
        assert_eq!(
            r.boundaries(),
            vec![(50.0, Status::Bad), (80.0, Status::Warn)]
        );
        assert_eq!(
            r.zones(0.0, 100.0),
            vec![
                (0.0, 50.0, Status::Bad),
                (50.0, 80.0, Status::Warn),
                (80.0, 100.0, Status::Good)
            ]
        );
        // A cut outside the range doesn't split it.
        assert_eq!(r.zones(0.0, 40.0), vec![(0.0, 40.0, Status::Bad)]);
    }

    #[test]
    fn bands_split_the_number_line() {
        let r = Rules::parse(">=50:bad; >=20:warn; good").unwrap();
        let b = r.bands();
        let fmt = |v: f64| format!("{v}");
        let labels: Vec<String> = b.iter().map(|b| b.label(fmt)).collect();
        assert_eq!(labels, ["< 20", "20–50", "≥ 50"]);
        assert_eq!(
            b.iter().map(|b| b.status).collect::<Vec<_>>(),
            [Status::Good, Status::Warn, Status::Bad]
        );
        assert!(b[1].contains(20.0) && !b[1].contains(50.0) && b[2].contains(50.0));
        // Exclusive bounds, a point rule, no catch-all (neutral).
        let r = Rules::parse(">80:bad; =0:warn; >0:good").unwrap();
        let labels: Vec<String> = r.bands().iter().map(|b| b.label(fmt)).collect();
        assert_eq!(labels, ["< 0", "= 0", "0–80", "> 80"]);
        assert_eq!(r.bands()[0].status, Status::Neutral);
        assert!(r.bands()[2].contains(80.0) && !r.bands()[2].contains(0.0));
        assert_eq!(Rules::parse("good").unwrap().bands().len(), 1);
    }

    #[test]
    fn table_groups_name_their_columns() {
        let g = parse_table("Margin %: <10:bad; <15:warn; good | accuracy: <0.85:bad").unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].0.as_deref(), Some("Margin %"));
        assert_eq!(g[0].1.status(12.0), Some(Status::Warn));
        assert_eq!(g[1].0.as_deref(), Some("accuracy"));
        // No name: the rules alone.
        let g = parse_table("<0:bad; good").unwrap();
        assert_eq!(g[0].0, None);
        assert!(table_json("x: <0:purple").contains("\"ok\":false"));
    }
}
