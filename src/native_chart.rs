//! A panel as a native PowerPoint chart (#1604, #1605): bars, lines, areas,
//! pies, donuts and scatters that people can restyle and whose numbers they
//! can edit ("Edit Data"). Opt-in (`-- @editable`, a report's
//! `#| editable: true` or `charts: editable`); any other chart, and one with
//! something a native chart can't show, stays a picture and says why.
//!
//! [`of`] reads the panel's columns as the renderer does (levels, colours,
//! shares, formats); [`chart_xml`] writes the chart part and [`workbook`]
//! the workbook behind it, which holds the plotted columns and nothing else.
use crate::format::{self, ValueFmt};
use crate::report_docx::{esc, zip};
use crate::{find_role, role_str, tidy_title, value_str, Column, Kind, RenderOptions, Role};
use ggplot_rs::prelude::Value;

/// What a panel asked to be editable became.
#[derive(Debug, Clone, PartialEq)]
pub enum Native {
    Chart(Box<Chart>),
    /// It stays a picture: why.
    Picture(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Form {
    Bar,
    Line,
    Area,
    Pie,
    Donut,
    /// Points, or with `true` lines through them (a line over numbers).
    Scatter(bool),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stack {
    No,
    Stacked,
    Percent,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cats {
    Text(Vec<String>),
    /// Days as spreadsheet serial numbers.
    Dates(Vec<f64>),
    /// A scatter's x are its series' own.
    None,
}

impl Cats {
    fn len(&self) -> usize {
        match self {
            Cats::Text(v) => v.len(),
            Cats::Dates(v) => v.len(),
            Cats::None => 0,
        }
    }
}

/// A colour: `slot` its place in the palette, when it comes from there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colour {
    pub rgb: (u8, u8, u8),
    pub slot: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    pub colour: Colour,
    pub xs: Vec<Option<f64>>,
    pub ys: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chart {
    pub form: Form,
    pub stack: Stack,
    pub flip: bool,
    pub cats: Cats,
    /// The x column's name, the workbook's first header.
    pub x_name: String,
    pub series: Vec<Series>,
    /// A pie's colours, one per category.
    pub points: Vec<Colour>,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub x_title: String,
    pub y_title: String,
    /// The value axis' number format, the data labels' (with their place).
    pub fmt: String,
    pub labels: Option<(String, Option<&'static str>)>,
    pub x_fmt: String,
    /// `t`, `r`, `b`, `l`; `None` without a legend.
    pub legend: Option<&'static str>,
    /// All dates are the first of a month.
    pub monthly: bool,
    /// A missing value breaks the line.
    pub gaps: bool,
    /// The value axis is held at zero (its own choice would cut the bars).
    pub zero: bool,
    pub alt: Option<String>,
}

/// More points than this are no chart to edit by hand.
const MOST: usize = 10_000;

/// Roles that only act in the browser, or that the slide sets itself.
fn quiet(r: Role) -> bool {
    matches!(
        r,
        Role::Info
            | Role::Class
            | Role::Tooltip
            | Role::TooltipFormat
            | Role::TooltipHeader
            | Role::TooltipMode
            | Role::Animate
            | Role::Transition
            | Role::HoverFocus
            | Role::SyncZoom
            | Role::Span
            | Role::Height
            | Role::SelectAs
            | Role::Drill
            | Role::Link
            | Role::Story
            | Role::StoryBy
            | Role::Empty
            | Role::ShowIf
            | Role::Hint
            | Role::Requires
            | Role::Download(_)
    )
}

/// Roles a native chart shows.
fn shown(r: Role) -> bool {
    matches!(
        r,
        Role::X
            | Role::Category
            | Role::Value(_)
            | Role::Title
            | Role::Subtitle
            | Role::Label
            | Role::Alt
            | Role::YFormat
            | Role::XFormat
            | Role::XTitle
            | Role::YTitle
            | Role::Flip
            | Role::DataLabels
            | Role::GaugeColors
            | Role::Legend
            | Role::CurrencyCode
            | Role::MoneyScale
    )
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::DateTime(_) => None,
        v => v.as_f64().filter(|f| f.is_finite()),
    }
}

/// The category levels in legend order with their colours, as the chart's
/// colour scale has them: in row order; sorted where the bars stand side by
/// side (`dodged`), and beside levels a `::COLORS` map or a hex level names.
fn levels(o: &RenderOptions, col: &Column, cols: &[Column], dodged: bool) -> Vec<(String, Colour)> {
    let mut names = crate::distinct_labels(col);
    let hexes = names.iter().any(|l| crate::parse_hex(l).is_some());
    let map = find_role(cols, Role::GaugeColors)
        .and_then(|c| c.values.first())
        .map(value_str)
        .filter(|s| crate::thresholds::is_level_map(s))
        .and_then(|s| crate::thresholds::parse_level_colors(&s).ok())
        .unwrap_or_default();
    let named: Vec<String> = map
        .iter()
        .map(|(l, _)| l.clone())
        .filter(|l| names.contains(l))
        .collect();
    if !dodged && !hexes && map.is_empty() {
        let mut seen: Vec<String> = Vec::new();
        for v in &col.values {
            let l = value_str(v);
            if !seen.contains(&l) {
                seen.push(l);
            }
        }
        names = seen;
    }
    names.retain(|l| !named.contains(l));
    names.splice(0..0, named.iter().cloned());
    names
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            let own = map
                .iter()
                .find(|(m, _)| *m == l)
                .map(|(_, c)| c.rgb(&o.theme))
                .or_else(|| crate::parse_hex(&l).map(|c| (c.r, c.g, c.b)));
            let rgb = own.unwrap_or_else(|| o.theme.color(i));
            let own = own.is_some();
            let slot = (!own).then_some(i);
            (l, Colour { rgb, slot })
        })
        .collect()
}

/// Text as a number format's literal.
fn quoted(s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!("\"{}\"", s.replace('"', "'"))
    }
}

/// `n` decimals: enough for `vals` to stay apart, at most two.
fn decimals(vals: &[f64]) -> usize {
    (0..2)
        .find(|d| {
            let p = 10f64.powi(*d);
            vals.iter()
                .all(|v| ((v * p).round() - v * p).abs() < 1e-6 * p.max(v.abs()))
        })
        .unwrap_or(2) as usize
}

fn digits(d: usize) -> String {
    if d == 0 {
        "#,##0".into()
    } else {
        format!("#,##0.{}", "0".repeat(d))
    }
}

/// The panel's value format as a number format: `(axis, data labels)`.
fn formats(cols: &[Column], kind: Kind, o: &RenderOptions, vals: &[f64]) -> (String, String) {
    let values: Vec<Value> = vals.iter().map(|v| Value::Float(*v)).collect();
    let fmt = crate::value_fmt(cols, kind, &values);
    let max = vals.iter().fold(0f64, |a, v| a.max(v.abs()));
    let (lo, hi) = vals
        .iter()
        .fold((0f64, 0f64), |(a, b), v| (a.min(*v), b.max(*v)));
    // the axis' steps are about a fifth of its length
    let step = (hi - lo) / 5.0;
    let axis_d = |step: f64| match step {
        s if s >= 1.0 || s <= 0.0 => 0,
        s if s >= 0.1 => 1,
        _ => 2,
    };
    let label_d = |vals: &[f64], max: f64| if max >= 10_000.0 { 0 } else { decimals(vals) };
    let around = |a: &str, b: &str, scale: f64, commas: &str| {
        let scaled: Vec<f64> = vals.iter().map(|v| v / scale).collect();
        let make = |d: usize| format!("{}{}{commas}{}", quoted(a), digits(d), quoted(b));
        let ld = if scale > 1.0 {
            usize::from(max / scale < 100.0)
        } else {
            label_d(&scaled, max)
        };
        (make(axis_d(step / scale)), make(ld))
    };
    match fmt {
        ValueFmt::Share => {
            let pct: Vec<f64> = vals.iter().map(|v| v * 100.0).collect();
            let d = decimals(&pct).min(1);
            let l = if d == 0 { "0%" } else { "0.0%" };
            ("0%".into(), l.into())
        }
        ValueFmt::Percent => around("", "%", 1.0, ""),
        ValueFmt::Currency(sym) => {
            let scale = o
                .locale
                .amount_scale
                .map_or(format::AmountScale::Full, |s| s.pick(max));
            let (a, b) = format::amount_affixes(scale, &o.locale, &sym);
            let commas = match scale {
                format::AmountScale::Full => "",
                format::AmountScale::K => ",",
                format::AmountScale::M => ",,",
                format::AmountScale::B => ",,,",
            };
            around(&a, &b, scale.divisor(), commas)
        }
        ValueFmt::Prefix(p) => around(&p, "", 1.0, ""),
        ValueFmt::Suffix(s) => around("", &format!(" {s}"), 1.0, ""),
        ValueFmt::Plain if crate::role_fmt(cols, Role::YFormat).is_none() => {
            // (a year axis keeps its 2016)
            let d = label_d(vals, max);
            if max >= 10_000.0 {
                ("#,##0".into(), "#,##0".into())
            } else {
                ("General".into(), digits(d))
            }
        }
        ValueFmt::Plain => around("", "", 1.0, ""),
    }
}

/// A strftime pattern as a number format; `None` for what it can't say.
fn date_format(p: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = p.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            if c.is_alphabetic() || c == '"' {
                out.push_str(&quoted(&c.to_string()));
            } else {
                out.push(c);
            }
            continue;
        }
        let bare = it.next_if_eq(&'-').is_some();
        out.push_str(match (it.next()?, bare) {
            ('Y', _) => "yyyy",
            ('y', _) => "yy",
            ('m', false) => "mm",
            ('m', true) => "m",
            ('d', false) => "dd",
            ('d', true) | ('e', _) => "d",
            ('b', _) => "mmm",
            ('B', _) => "mmmm",
            ('a', _) => "ddd",
            ('A', _) => "dddd",
            _ => return None,
        });
    }
    Some(out)
}

/// Whether the steps between sorted `v` are the same (months and quarters
/// count as such).
fn even(v: &[f64]) -> bool {
    let steps: Vec<f64> = v.windows(2).map(|w| w[1] - w[0]).collect();
    let (lo, hi) = steps
        .iter()
        .fold((f64::MAX, 0f64), |(a, b), s| (a.min(*s), b.max(*s)));
    steps.is_empty() || hi <= lo * 1.15
}

/// Year, month and day of a spreadsheet serial day.
fn civil(serial: f64) -> (i64, i64, i64) {
    let z = serial as i64 - 25_569 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// A serial day as an ISO date.
pub(crate) fn iso(serial: f64) -> String {
    let (y, m, d) = civil(serial);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The panel as a native chart, or why it stays a picture.
pub fn of(cols: &[Column], o: &RenderOptions) -> Native {
    let o = o.for_panel(cols);
    match read(cols, &o) {
        Ok(c) => Native::Chart(Box::new(c)),
        Err(why) => Native::Picture(why),
    }
}

fn read(cols: &[Column], o: &RenderOptions) -> Result<Chart, String> {
    let Some(kind) = cols.iter().find_map(|c| match c.role {
        Role::Value(k) => Some(k),
        _ => None,
    }) else {
        return Err("it has no chart column".into());
    };
    let token = |r: Role| format!("::{}", r.token());
    let kinds: Vec<Kind> = cols
        .iter()
        .filter_map(|c| match c.role {
            Role::Value(k) => Some(k),
            _ => None,
        })
        .collect();
    if let Some(k) = kinds.iter().find(|k| **k != kind) {
        return Err(format!(
            "it mixes {} and {}",
            token(Role::Value(kind)),
            token(Role::Value(*k))
        ));
    }
    let (form, stack) = match kind {
        Kind::Bar | Kind::BarPercent => (Form::Bar, Stack::No),
        Kind::BarStacked => (Form::Bar, Stack::Stacked),
        Kind::BarStackedPercent => (Form::Bar, Stack::Percent),
        Kind::Line | Kind::LinePercent => (Form::Line, Stack::No),
        Kind::Area => (Form::Area, Stack::No),
        Kind::AreaStacked => (Form::Area, Stack::Stacked),
        Kind::Pie => (Form::Pie, Stack::No),
        Kind::Donut => (Form::Donut, Stack::No),
        Kind::Point => (Form::Scatter(false), Stack::No),
        k => {
            return Err(format!(
                "{} has no editable form here",
                token(Role::Value(k))
            ))
        }
    };
    if let Some(c) = cols.iter().find(|c| !shown(c.role) && !quiet(c.role)) {
        return Err(format!("{} can't be shown in one", token(c.role)));
    }
    let long = crate::long_bar_measures(kind, cols).map(|(_, c)| c);
    let cols = long.as_deref().unwrap_or(cols);
    let flip = find_role(cols, Role::Flip).is_some();
    if flip && form != Form::Bar {
        return Err("::FLIP works on editable bars only".into());
    }
    let x_col = find_role(cols, Role::X);
    let cat = find_role(cols, Role::Category).filter(|c| c.values.iter().any(|v| *v != Value::Na));
    let measures: Vec<&Column> = cols
        .iter()
        .filter(|c| matches!(c.role, Role::Value(_)))
        .collect();
    let n = measures[0].values.len();
    if n > MOST {
        return Err(format!("{n} points are too many to edit"));
    }

    // a ::LABEL that says one thing is the title; one per mark is no title
    let label = match find_role(cols, Role::Label) {
        Some(l) => {
            let mut said = crate::distinct_labels(l);
            said.retain(|s| !s.trim().is_empty());
            match said.len() {
                0 => None,
                1 if !matches!(form, Form::Scatter(_)) => said.pop(),
                _ => return Err("::LABEL texts on the marks can't be shown in one".into()),
            }
        }
        None => None,
    };
    let title = find_role(cols, Role::Title)
        .and_then(|c| crate::title_value(&c.values))
        .or(label);
    let first = |r: Role| find_role(cols, r).and_then(|c| crate::title_value(&c.values));

    let pie = matches!(form, Form::Pie | Form::Donut);
    let mut chart = Chart {
        form,
        stack,
        flip,
        cats: Cats::None,
        x_name: String::new(),
        series: Vec::new(),
        points: Vec::new(),
        title,
        subtitle: first(Role::Subtitle),
        x_title: role_str(cols, Role::XTitle)
            .or_else(|| x_col.and_then(|c| tidy_title(&c.name)))
            .unwrap_or_default(),
        y_title: role_str(cols, Role::YTitle)
            .or_else(|| match (&long, measures.as_slice()) {
                (None, [m]) => tidy_title(&m.name),
                _ => None,
            })
            .unwrap_or_default(),
        fmt: String::new(),
        labels: None,
        x_fmt: "General".into(),
        legend: None,
        monthly: false,
        gaps: measures.iter().any(|m| m.values.contains(&Value::Na)),
        zero: false,
        alt: first(Role::Alt),
    };

    // the slots of a pie are its categories, of any other chart its x
    let slots = if pie {
        cat.ok_or("it needs a ::CATEGORY column")?
    } else {
        x_col.ok_or("it needs an ::XAXIS column")?
    };
    chart.x_name = tidy_title(&slots.name).unwrap_or_else(|| "Category".into());
    let text = slots.values.iter().any(|v| matches!(v, Value::Str(_)));
    let dates = slots.values.iter().any(|v| matches!(v, Value::DateTime(_)));
    let xs: Vec<Option<f64>> = slots
        .values
        .iter()
        .map(|v| match v {
            Value::DateTime(s) => Some(*s as f64 / 86_400.0 + 25_569.0),
            v => num(v),
        })
        .collect();
    let scatter = matches!(form, Form::Scatter(_));
    if scatter && text {
        return Err("its ::XAXIS is text, not numbers".into());
    }
    if dates {
        if xs.iter().flatten().any(|d| d.fract() != 0.0) {
            return Err("its ::XAXIS has times of day".into());
        }
        chart.monthly = xs.iter().flatten().all(|d| civil(*d).2 == 1);
        let span = xs
            .iter()
            .flatten()
            .fold((f64::MAX, f64::MIN), |(a, b), d| (a.min(*d), b.max(*d)));
        chart.x_fmt = match role_str(cols, Role::XFormat) {
            Some(p) => date_format(&p).ok_or("its ::XFORMAT can't be shown in one")?,
            None if chart.monthly => "mmm yyyy".into(),
            None if span.1 - span.0 > 400.0 => "yyyy-mm-dd".into(),
            None => "d mmm".into(),
        };
    } else if role_str(cols, Role::XFormat).is_some() && !pie {
        return Err("::XFORMAT on numbers can't be shown in one".into());
    }
    // a line over numbers keeps its distances: points joined by lines
    let over_numbers = !text && !dates && !pie;
    if form == Form::Line && over_numbers {
        chart.form = Form::Scatter(true);
    }

    // (grouped bars over numbers stand side by side, too)
    let dodged_numbers = over_numbers && form == Form::Bar && stack == Stack::No;
    // the series: a pie has one, a ::CATEGORY one per level, else a measure
    let ys = |m: &Column| -> Vec<Value> {
        match kind {
            Kind::BarPercent => crate::percent_shares(&slots.values, &m.values, cat.is_some()),
            _ => m.values.clone(),
        }
    };
    type Rows = Vec<(usize, Option<f64>)>;
    let mut series: Vec<(String, Colour, Rows)> = Vec::new();
    let brand = Colour {
        rgb: o.brand(),
        slot: (o.brand() == o.theme.color(0)).then_some(0),
    };
    let row = |v: &[Value], i: usize| v.get(i).and_then(num);
    let name_of = |m: &Column, i: usize| match tidy_title(&m.name) {
        Some(_) => m.name.clone(),
        None => format!("Series {}", i + 1),
    };
    if pie || (cat.is_none() && measures.len() == 1) {
        let v = ys(measures[0]);
        series.push((
            tidy_title(&measures[0].name).unwrap_or_else(|| "Value".into()),
            brand,
            (0..n).map(|i| (i, row(&v, i))).collect(),
        ));
    } else if let Some(c) = cat {
        if measures.len() > 1 {
            return Err("it has several measures and a ::CATEGORY".into());
        }
        let v = ys(measures[0]);
        let of: Vec<String> = c.values.iter().map(value_str).collect();
        for (l, colour) in levels(
            o,
            c,
            cols,
            crate::discrete_dodge(kind, cols) || dodged_numbers,
        ) {
            let rows = (0..n)
                .filter(|i| of.get(*i) == Some(&l))
                .map(|i| (i, row(&v, i)))
                .collect();
            let l = if l.is_empty() { "NA".into() } else { l };
            series.push((l, colour, rows));
        }
    } else {
        let names: Vec<String> = measures
            .iter()
            .enumerate()
            .map(|(i, m)| name_of(m, i))
            .collect();
        for (i, (m, c)) in measures
            .iter()
            .zip(crate::combo_palette(o, &names, cols))
            .enumerate()
        {
            let v = ys(m);
            let rgb = (c.r, c.g, c.b);
            series.push((
                names[i].clone(),
                Colour {
                    rgb,
                    slot: (rgb == o.theme.color(i)).then_some(i),
                },
                (0..n).map(|k| (k, row(&v, k))).collect(),
            ));
        }
    }

    let twice = || "it has several rows for one place on the axis".to_string();
    if matches!(chart.form, Form::Scatter(_)) {
        for (name, colour, mut rows) in series {
            if chart.form == Form::Scatter(true) {
                rows.sort_by(|a, b| {
                    xs[a.0]
                        .unwrap_or(f64::MAX)
                        .total_cmp(&xs[b.0].unwrap_or(f64::MAX))
                });
            }
            rows.retain(|(i, _)| xs[*i].is_some());
            chart.series.push(Series {
                name,
                colour,
                xs: rows.iter().map(|(i, _)| xs[*i]).collect(),
                ys: rows.iter().map(|(_, y)| *y).collect(),
            });
        }
    } else {
        // each row's place on the axis
        let place: Vec<Option<usize>>;
        if text || pie {
            let label = |v: &Value| match v {
                Value::Na if pie => Some("NA".to_string()),
                Value::Na => None,
                v => Some(value_str(v)),
            };
            let mut names: Vec<String> = Vec::new();
            if pie {
                for (l, c) in levels(o, slots, cols, false) {
                    names.push(if l.is_empty() { "NA".into() } else { l });
                    chart.points.push(c);
                }
            }
            place = slots
                .values
                .iter()
                .map(|v| {
                    let l = label(v)?;
                    Some(names.iter().position(|x| *x == l).unwrap_or_else(|| {
                        names.push(l);
                        names.len() - 1
                    }))
                })
                .collect();
            chart.cats = Cats::Text(names);
        } else {
            let mut at: Vec<f64> = xs.iter().flatten().copied().collect();
            at.sort_by(f64::total_cmp);
            at.dedup();
            let slots_only = form == Form::Bar && (over_numbers && cat.is_some());
            if (form == Form::Bar || !dates) && !slots_only && !even(&at) {
                return Err("its ::XAXIS steps are uneven".into());
            }
            place = xs
                .iter()
                .map(|x| x.and_then(|x| at.iter().position(|a| *a == x)))
                .collect();
            chart.cats = if dates {
                Cats::Dates(at)
            } else {
                Cats::Text(at.iter().map(|v| value_str(&Value::Float(*v))).collect())
            };
        }
        let k = chart.cats.len();
        for (name, colour, rows) in series {
            let mut ys = vec![None; k];
            let mut seen = vec![false; k];
            for (i, y) in rows {
                let Some(p) = place[i] else { continue };
                if std::mem::replace(&mut seen[p], true) {
                    return Err(twice());
                }
                ys[p] = y;
            }
            chart.series.push(Series {
                name,
                colour,
                xs: Vec::new(),
                ys,
            });
        }
    }
    let vals: Vec<f64> = chart
        .series
        .iter()
        .flat_map(|s| s.ys.iter().flatten().copied())
        .collect();
    if vals.is_empty() {
        return Err("it has no rows".into());
    }
    if pie && vals.iter().any(|v| *v < 0.0) {
        return Err("a pie can't show negative values".into());
    }
    // (stacked bars reach higher than their largest part)
    let (axis, labels) = formats(cols, kind, o, &vals);
    chart.fmt = if stack == Stack::Percent {
        "0%".into()
    } else {
        axis
    };
    if let Some(c) = find_role(cols, Role::DataLabels) {
        if !crate::datalabel_is_setting(c) {
            return Err("::DATALABELS with text can't be shown in one".into());
        }
        let at = crate::datalabel_spec(Some(c)).0;
        if stack == Stack::Percent {
            // the workbook holds the amounts, our picture shows the shares
            return Err("::DATALABELS on 100 % bars can't be shown in one".into());
        }
        let place = match (chart.form, stack, at) {
            (Form::Area | Form::Donut, _, _) => None,
            (Form::Line | Form::Scatter(_), _, _) => Some("t"),
            (_, Stack::No, None | Some(crate::LabelAt::Outside)) => Some("outEnd"),
            (_, _, Some(crate::LabelAt::Inside)) => Some("inEnd"),
            _ => Some("ctr"),
        };
        chart.labels = Some((labels, place));
    }
    let lo = vals.iter().fold(f64::MAX, |a, v| a.min(*v));
    let hi = vals.iter().fold(f64::MIN, |a, v| a.max(*v));
    chart.zero = matches!(form, Form::Bar | Form::Area) && lo >= 0.0 && lo > hi * 0.75;
    // several stacked parts: the first on top, as in the picture; a legend
    // on the right lists them in that order
    let several = chart.series.len() > 1 || pie || cat.is_some();
    if stack != Stack::No {
        chart.series.reverse();
    }
    chart.legend = several
        .then(|| match role_str(cols, Role::Legend).as_deref() {
            Some(l) if l.eq_ignore_ascii_case("none") => None,
            Some(l) if l.eq_ignore_ascii_case("bottom") => Some("b"),
            Some(l) if l.eq_ignore_ascii_case("left") => Some("l"),
            Some(l) if l.eq_ignore_ascii_case("top") => Some("t"),
            Some(_) => Some("r"),
            None if stack != Stack::No => Some("r"),
            None => Some("t"),
        })
        .flatten();
    Ok(chart)
}

/// `A`, `B`, … `AA`: a workbook column.
fn letter(mut i: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (i % 26) as u8) as char);
        if i < 26 {
            return s;
        }
        i = i / 26 - 1;
    }
}

impl Chart {
    /// Whether every series has the same x (one column for all).
    fn one_x(&self) -> bool {
        self.series.windows(2).all(|w| w[0].xs == w[1].xs)
    }

    /// The workbook columns of series `k`: its x (or categories), its values.
    fn columns(&self, k: usize) -> (usize, usize) {
        if matches!(self.form, Form::Scatter(_)) && !self.one_x() {
            (2 * k, 2 * k + 1)
        } else {
            (0, k + 1)
        }
    }

    /// How many numbers and names the file holds.
    pub fn cells(&self) -> usize {
        self.cats.len()
            + self
                .series
                .iter()
                .map(|s| s.xs.len() + s.ys.len())
                .sum::<usize>()
    }
}

/// A number as XML (never an exponent or a stray `-0`).
fn n(v: f64) -> String {
    let v = if v == 0.0 { 0.0 } else { v };
    format!("{v}")
}

/// The workbook behind the chart: one sheet, the plotted columns.
pub fn workbook(c: &Chart) -> Result<Vec<u8>, String> {
    enum Cell {
        Text(String),
        Num(f64, u8),
    }
    let mut grid: Vec<Vec<Option<Cell>>> = Vec::new();
    let mut put = |r: usize, k: usize, v: Cell| {
        if grid.len() <= r {
            grid.resize_with(r + 1, Vec::new);
        }
        if grid[r].len() <= k {
            grid[r].resize_with(k + 1, || None);
        }
        grid[r][k] = Some(v);
    };
    put(0, 0, Cell::Text(c.x_name.clone()));
    match &c.cats {
        Cats::Text(v) => {
            for (i, t) in v.iter().enumerate() {
                put(i + 1, 0, Cell::Text(t.clone()));
            }
        }
        Cats::Dates(v) => {
            for (i, d) in v.iter().enumerate() {
                put(i + 1, 0, Cell::Num(*d, 1));
            }
        }
        Cats::None => {}
    }
    let x_style = u8::from(c.x_fmt != "General");
    for (k, s) in c.series.iter().enumerate() {
        let (x, y) = c.columns(k);
        put(0, x, Cell::Text(c.x_name.clone()));
        put(0, y, Cell::Text(s.name.clone()));
        for (i, v) in s.xs.iter().enumerate() {
            if let Some(v) = v {
                put(i + 1, x, Cell::Num(*v, x_style));
            }
        }
        for (i, v) in s.ys.iter().enumerate() {
            if let Some(v) = v {
                put(i + 1, y, Cell::Num(*v, 0));
            }
        }
    }
    let mut rows = String::new();
    for (r, row) in grid.iter().enumerate() {
        rows.push_str(&format!("<row r=\"{}\">", r + 1));
        for (k, cell) in row.iter().enumerate() {
            let at = format!("{}{}", letter(k), r + 1);
            match cell {
                Some(Cell::Text(t)) => rows.push_str(&format!(
                    "<c r=\"{at}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                    esc(t)
                )),
                Some(Cell::Num(v, s)) => {
                    rows.push_str(&format!("<c r=\"{at}\" s=\"{s}\"><v>{}</v></c>", n(*v)))
                }
                None => {}
            }
        }
        rows.push_str("</row>");
    }
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let parts: [(&str, String); 6] = [
        ("[Content_Types].xml", format!("{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"{TYPE}.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"{TYPE}.worksheet+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"{TYPE}.styles+xml\"/></Types>")),
        ("_rels/.rels", format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>")),
        ("xl/workbook.xml", format!("{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets><sheet name=\"{SHEET}\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>")),
        ("xl/_rels/workbook.xml.rels", format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"rId2\" Type=\"{REL}/styles\" Target=\"styles.xml\"/></Relationships>")),
        ("xl/worksheets/sheet1.xml", format!("{HEAD}<worksheet xmlns=\"{MAIN}\"><sheetData>{rows}</sheetData></worksheet>")),
        ("xl/styles.xml", format!("{HEAD}<styleSheet xmlns=\"{MAIN}\"><numFmts count=\"1\"><numFmt numFmtId=\"164\" formatCode=\"{}\"/></numFmts><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/><xf numFmtId=\"164\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/></cellXfs></styleSheet>", esc(if c.x_fmt == "General" { "yyyy-mm-dd" } else { &c.x_fmt }))),
    ];
    let files: Vec<(String, Vec<u8>)> = parts
        .into_iter()
        .map(|(n, x)| (n.to_string(), x.into_bytes()))
        .collect();
    zip(&files)
}

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const SHEET: &str = "Data";

/// The slide's colours as DrawingML (`<a:srgbClr…/>` or a theme colour).
pub struct Paint {
    pub ink: String,
    pub muted: String,
    pub line: String,
    /// The slide's background, between a pie's slices.
    pub bg: String,
    /// The theme's `accent1` as `RRGGBB`, when it is known.
    pub accent: Option<String>,
    /// On a company template: palette colours are its theme's accents.
    pub template: bool,
}

/// The chart part (`ppt/charts/….xml`); `rId1` is its workbook.
pub fn chart_xml(c: &Chart, p: &Paint) -> String {
    // the template's accents only when each colour has one
    let slots = c
        .series
        .iter()
        .map(|s| s.colour)
        .chain(c.points.iter().copied());
    let pie = matches!(c.form, Form::Pie | Form::Donut);
    let themed = p.template
        && slots
            .skip(if pie { 1 } else { 0 })
            .all(|c| c.slot.is_some_and(|s| s < 6));
    let colour = |c: &Colour| -> String {
        let hex = format!("{:02X}{:02X}{:02X}", c.rgb.0, c.rgb.1, c.rgb.2);
        match c.slot {
            Some(s) if themed => format!("<a:schemeClr val=\"accent{}\"/>", s + 1),
            _ if p.accent.as_deref() == Some(&hex) => "<a:schemeClr val=\"accent1\"/>".into(),
            _ => format!("<a:srgbClr val=\"{hex}\"/>"),
        }
    };
    let fill = |c: &str| format!("<a:solidFill>{c}</a:solidFill>");
    let props = |tag: &str, size: u32, bold: bool, clr: &str| {
        format!(
            "<a:{tag} sz=\"{size}\" b=\"{}\">{}</a:{tag}>",
            u8::from(bold),
            fill(clr)
        )
    };
    let text_props = |size: u32, clr: &str| {
        format!(
            "<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr>{}</a:pPr><a:endParaRPr lang=\"en-US\"/></a:p></c:txPr>",
            props("defRPr", size, false, clr)
        )
    };
    let title = |lines: &[(&str, u32, bool, &str)], turn: bool| -> String {
        if lines.is_empty() {
            return String::new();
        }
        let paras: String = lines
            .iter()
            .map(|(t, size, bold, clr)| {
                format!(
                    "<a:p><a:pPr>{}</a:pPr><a:r>{}<a:t>{}</a:t></a:r></a:p>",
                    props("defRPr", *size, *bold, clr),
                    props("rPr", *size, *bold, clr).replacen(
                        "<a:rPr ",
                        "<a:rPr lang=\"en-US\" ",
                        1
                    ),
                    esc(t)
                )
            })
            .collect();
        let body = if turn {
            "<a:bodyPr rot=\"-5400000\" vert=\"horz\"/>"
        } else {
            "<a:bodyPr/>"
        };
        format!("<c:title><c:tx><c:rich>{body}<a:lstStyle/>{paras}</c:rich></c:tx><c:overlay val=\"0\"/></c:title>")
    };

    let label_xml = match &c.labels {
        Some((f, place)) => format!(
            "<c:dLbls><c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/><c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr>{}{}<c:showLegendKey val=\"0\"/><c:showVal val=\"1\"/><c:showCatName val=\"0\"/><c:showSerName val=\"0\"/><c:showPercent val=\"0\"/><c:showBubbleSize val=\"0\"/></c:dLbls>",
            esc(f),
            text_props(1100, &p.ink),
            place.map(|a| format!("<c:dLblPos val=\"{a}\"/>")).unwrap_or_default()
        ),
        None => String::new(),
    };
    let num_ref = |col: usize, v: &[Option<f64>], f: &str| {
        let pts: String = v
            .iter()
            .enumerate()
            .filter_map(|(i, v)| Some(format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", n((*v)?))))
            .collect();
        format!(
            "<c:numRef><c:f>{SHEET}!${l}$2:${l}${}</c:f><c:numCache><c:formatCode>{}</c:formatCode><c:ptCount val=\"{}\"/>{pts}</c:numCache></c:numRef>",
            v.len() + 1,
            esc(f),
            v.len(),
            l = letter(col)
        )
    };
    let cats = match &c.cats {
        Cats::Text(v) => {
            let pts: String = v
                .iter()
                .enumerate()
                .map(|(i, t)| format!("<c:pt idx=\"{i}\"><c:v>{}</c:v></c:pt>", esc(t)))
                .collect();
            format!(
                "<c:cat><c:strRef><c:f>{SHEET}!$A$2:$A${}</c:f><c:strCache><c:ptCount val=\"{}\"/>{pts}</c:strCache></c:strRef></c:cat>",
                v.len() + 1,
                v.len()
            )
        }
        Cats::Dates(v) => {
            let v: Vec<Option<f64>> = v.iter().map(|d| Some(*d)).collect();
            format!("<c:cat>{}</c:cat>", num_ref(0, &v, &c.x_fmt))
        }
        Cats::None => String::new(),
    };
    let few = c.series.iter().map(|s| s.ys.len()).max().unwrap_or(0) <= 40;
    let mut series = String::new();
    for (k, s) in c.series.iter().enumerate() {
        let (x, y) = c.columns(k);
        let clr = colour(&s.colour);
        let stroke = |w: u32| {
            format!(
                "<a:ln w=\"{w}\" cap=\"rnd\">{}<a:round/></a:ln>",
                fill(&clr)
            )
        };
        let marker = |size: u32| {
            if size == 0 {
                "<c:marker><c:symbol val=\"none\"/></c:marker>".to_string()
            } else {
                format!(
                    "<c:marker><c:symbol val=\"circle\"/><c:size val=\"{size}\"/><c:spPr>{}<a:ln><a:noFill/></a:ln></c:spPr></c:marker>",
                    fill(&clr)
                )
            }
        };
        series.push_str(&format!(
            "<c:ser><c:idx val=\"{k}\"/><c:order val=\"{k}\"/><c:tx><c:strRef><c:f>{SHEET}!${}$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>",
            letter(y),
            esc(&s.name)
        ));
        let vals = num_ref(y, &s.ys, "General");
        match c.form {
            Form::Bar => series.push_str(&format!(
                "<c:spPr>{}</c:spPr><c:invertIfNegative val=\"0\"/>{label_xml}{cats}<c:val>{vals}</c:val>",
                fill(&clr)
            )),
            Form::Line => series.push_str(&format!(
                "<c:spPr>{}</c:spPr>{}{label_xml}{cats}<c:val>{vals}</c:val><c:smooth val=\"0\"/>",
                stroke(28_575),
                marker(if few { 6 } else { 0 })
            )),
            Form::Area => {
                // overlapping areas let each other through
                let clr = if c.stack == Stack::No {
                    clr.replacen("/>", "><a:alpha val=\"45000\"/>", 1)
                        + if clr.starts_with("<a:schemeClr") {
                            "</a:schemeClr>"
                        } else {
                            "</a:srgbClr>"
                        }
                } else {
                    clr.clone()
                };
                series.push_str(&format!(
                    "<c:spPr>{}{}</c:spPr>{label_xml}{cats}<c:val>{vals}</c:val>",
                    fill(&clr),
                    stroke(19_050)
                ))
            }
            Form::Pie | Form::Donut => {
                let edge = format!("<a:ln w=\"19050\">{}</a:ln>", fill(&p.bg));
                let points: String = c
                    .points
                    .iter()
                    .enumerate()
                    .map(|(i, q)| {
                        format!(
                            "<c:dPt><c:idx val=\"{i}\"/><c:bubble3D val=\"0\"/><c:spPr>{}{edge}</c:spPr></c:dPt>",
                            fill(&colour(q))
                        )
                    })
                    .collect();
                series.push_str(&format!(
                    "{points}{label_xml}{cats}<c:val>{vals}</c:val>"
                ))
            }
            Form::Scatter(lines) => series.push_str(&format!(
                "<c:spPr>{}</c:spPr>{}{label_xml}<c:xVal>{}</c:xVal><c:yVal>{vals}</c:yVal><c:smooth val=\"0\"/>",
                if lines {
                    stroke(28_575)
                } else {
                    "<a:ln w=\"19050\"><a:noFill/></a:ln>".into()
                },
                marker(if !lines { 7 } else if few { 6 } else { 0 }),
                num_ref(x, &s.xs, &c.x_fmt)
            )),
        }
        series.push_str("</c:ser>");
    }

    const AX: &str = "<c:axId val=\"111111111\"/><c:axId val=\"222222222\"/>";
    let grouping = match (c.stack, c.form) {
        (Stack::Percent, _) => "percentStacked",
        (Stack::Stacked, _) => "stacked",
        (Stack::No, Form::Bar) => "clustered",
        _ => "standard",
    };
    let plot = match c.form {
        Form::Bar => format!(
            "<c:barChart><c:barDir val=\"{}\"/><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{series}<c:gapWidth val=\"{}\"/><c:overlap val=\"{}\"/>{AX}</c:barChart>",
            if c.flip { "bar" } else { "col" },
            if c.series.len() > 1 && c.stack == Stack::No { 60 } else { 40 },
            if c.stack == Stack::No { 0 } else { 100 }
        ),
        Form::Line => format!("<c:lineChart><c:grouping val=\"standard\"/><c:varyColors val=\"0\"/>{series}<c:marker val=\"1\"/>{AX}</c:lineChart>"),
        Form::Area => format!("<c:areaChart><c:grouping val=\"{grouping}\"/><c:varyColors val=\"0\"/>{series}{AX}</c:areaChart>"),
        Form::Pie => format!("<c:pieChart><c:varyColors val=\"1\"/>{series}<c:firstSliceAng val=\"0\"/></c:pieChart>"),
        Form::Donut => format!("<c:doughnutChart><c:varyColors val=\"1\"/>{series}<c:firstSliceAng val=\"0\"/><c:holeSize val=\"60\"/></c:doughnutChart>"),
        Form::Scatter(_) => format!("<c:scatterChart><c:scatterStyle val=\"lineMarker\"/><c:varyColors val=\"0\"/>{series}{AX}</c:scatterChart>"),
    };

    let hair = format!("<a:ln w=\"9525\">{}</a:ln>", fill(&p.line));
    let grid = format!("<c:majorGridlines><c:spPr>{hair}</c:spPr></c:majorGridlines>");
    let axis_title = |t: &str, turn: bool| {
        if t.is_empty() {
            String::new()
        } else {
            title(&[(t, 1100, false, &p.muted)], turn)
        }
    };
    let (x_pos, y_pos) = if c.flip { ("l", "b") } else { ("b", "l") };
    // the value axis: `id`, and the axis it crosses
    let value_axis = |id: u32,
                      other: u32,
                      pos: &str,
                      t: &str,
                      f: &str,
                      min: bool,
                      lines: bool,
                      crosses: &str| {
        format!(
            "<c:valAx><c:axId val=\"{id}\"/><c:scaling><c:orientation val=\"minMax\"/>{}</c:scaling><c:delete val=\"0\"/><c:axPos val=\"{pos}\"/>{}{}<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"{}\"/><c:spPr><a:ln><a:noFill/></a:ln></c:spPr>{}<c:crossAx val=\"{other}\"/><c:crosses val=\"{crosses}\"/><c:crossBetween val=\"{}\"/></c:valAx>",
            if min { "<c:min val=\"0\"/>" } else { "" },
            if lines { grid.as_str() } else { "" },
            axis_title(t, pos == "l"),
            esc(f),
            if crosses == "max" { "nextTo" } else { "low" },
            text_props(1100, &p.muted),
            if matches!(c.form, Form::Bar | Form::Line) { "between" } else { "midCat" }
        )
    };
    let axes = match c.form {
        Form::Pie | Form::Donut => String::new(),
        Form::Scatter(_) => {
            value_axis(
                111_111_111,
                222_222_222,
                "b",
                &c.x_title,
                &c.x_fmt,
                false,
                false,
                "autoZero",
            ) + &value_axis(
                222_222_222,
                111_111_111,
                "l",
                &c.y_title,
                &c.fmt,
                false,
                true,
                "autoZero",
            )
        }
        _ => {
            // horizontal bars: the first row on top
            let turned = if c.flip { "maxMin" } else { "minMax" };
            let dated = matches!(c.cats, Cats::Dates(_)) && c.form != Form::Bar;
            let tag = if dated { "dateAx" } else { "catAx" };
            let tail = if dated {
                format!(
                    "<c:auto val=\"0\"/><c:lblOffset val=\"100\"/><c:baseTimeUnit val=\"{}\"/>",
                    if c.monthly { "months" } else { "days" }
                )
            } else {
                "<c:auto val=\"0\"/><c:lblAlgn val=\"ctr\"/><c:lblOffset val=\"100\"/><c:noMultiLvlLbl val=\"1\"/>".into()
            };
            format!(
                "<c:{tag}><c:axId val=\"111111111\"/><c:scaling><c:orientation val=\"{turned}\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"{x_pos}\"/>{}<c:numFmt formatCode=\"{}\" sourceLinked=\"0\"/><c:majorTickMark val=\"none\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"low\"/><c:spPr>{hair}</c:spPr>{}<c:crossAx val=\"222222222\"/><c:crosses val=\"autoZero\"/>{tail}</c:{tag}>",
                axis_title(&c.x_title, c.flip),
                esc(&c.x_fmt),
                text_props(1100, &p.muted)
            ) + &value_axis(
                222_222_222,
                111_111_111,
                y_pos,
                &c.y_title,
                &c.fmt,
                c.zero,
                true,
                if c.flip { "max" } else { "autoZero" },
            )
        }
    };
    let mut head: Vec<(&str, u32, bool, &str)> = Vec::new();
    if let Some(t) = &c.title {
        head.push((t, 1400, true, &p.ink));
    }
    if let Some(t) = &c.subtitle {
        head.push((t, 1100, false, &p.muted));
    }
    let legend = c.legend.map_or(String::new(), |at| {
        format!(
            "<c:legend><c:legendPos val=\"{at}\"/><c:overlay val=\"0\"/>{}</c:legend>",
            text_props(1100, &p.ink)
        )
    });
    format!(
        "{HEAD}<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"{REL}\"><c:date1904 val=\"0\"/><c:roundedCorners val=\"0\"/><c:chart>{}<c:autoTitleDeleted val=\"{}\"/><c:plotArea><c:layout/>{plot}{axes}<c:spPr><a:noFill/></c:spPr></c:plotArea>{legend}<c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"{}\"/></c:chart><c:spPr><a:noFill/><a:ln><a:noFill/></a:ln></c:spPr>{}<c:externalData r:id=\"rId1\"><c:autoUpdate val=\"0\"/></c:externalData></c:chartSpace>",
        title(&head, false),
        u8::from(head.is_empty()),
        if c.gaps || !matches!(c.form, Form::Line | Form::Scatter(true)) { "gap" } else { "span" },
        text_props(1200, &p.ink)
    )
}

// ---- back from PowerPoint (#1606) ----

use crate::report_import::unescape;
use crate::report_pptx::{attr, element_at, elements, start_tag};

/// A chart part as a `{sql}` chunk with its numbers as `VALUES`, and what
/// of it was lost.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chunk {
    pub sql: String,
    pub lost: Vec<String>,
}

fn sql_text(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn sql_name(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn val<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    start_tag(xml, tag).and_then(|t| attr(t, "val"))
}

fn part<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    element_at(xml, tag, 0).map(|(a, b)| &xml[a..b])
}

/// The text between a leaf element's tags.
fn inner(el: &str) -> String {
    let from = el.find('>').map_or(0, |i| i + 1);
    let to = el.rfind("</").unwrap_or(from).max(from);
    unescape(&el[from..to])
}

/// A cache's points by place: `ptCount` long.
fn points(el: &str) -> Vec<Option<String>> {
    // (the last level of a multi-level axis is the innermost, the first)
    let el = part(el, "c:lvl").map_or(el.to_string(), |l| l.to_string());
    let mut out: Vec<Option<String>> = Vec::new();
    for p in elements(&el, "c:pt") {
        let i = attr(p.split('>').next().unwrap_or(""), "idx")
            .and_then(|i| i.parse::<usize>().ok())
            .unwrap_or(out.len());
        if i > 100_000 {
            continue;
        }
        if out.len() <= i {
            out.resize(i + 1, None);
        }
        out[i] = part(p, "c:v").map(inner);
    }
    out
}

/// A title's paragraphs.
fn title_lines(el: &str) -> Vec<String> {
    elements(el, "a:p")
        .map(|p| elements(p, "a:t").map(inner).collect::<String>())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

/// A number format's date pattern as strftime; `None` if it is no date.
fn strftime(code: &str) -> Option<String> {
    let mut code = code.split(';').next()?.to_string();
    while let (Some(a), Some(b)) = (code.find('['), code.find(']')) {
        if b < a {
            return None;
        }
        code.replace_range(a..=b, "");
    }
    let mut out = String::new();
    let c: Vec<char> = code.chars().collect();
    let mut i = 0;
    let mut dated = false;
    while i < c.len() {
        let low = c[i].to_ascii_lowercase();
        let run = c[i..]
            .iter()
            .take_while(|x| x.to_ascii_lowercase() == low)
            .count();
        match low {
            'y' => out.push_str(if run > 2 { "%Y" } else { "%y" }),
            'm' => out.push_str(["%-m", "%m", "%b", "%B"][run.min(4) - 1]),
            'd' => out.push_str(["%-d", "%d", "%a", "%A"][run.min(4) - 1]),
            '"' => {
                let end = c[i + 1..].iter().position(|x| *x == '"')? + i + 1;
                out.extend(&c[i + 1..end]);
                i = end + 1;
                continue;
            }
            '\\' => {
                i += 1;
                continue;
            }
            'h' | 's' | '#' | '0' | '?' | '@' => return None,
            _ => {
                out.extend(&c[i..i + run]);
                i += run;
                continue;
            }
        }
        dated = true;
        i += run;
    }
    dated.then_some(out)
}

/// What a value axis' number format says as roles: `::YFORMAT`, then
/// `::MONEY_SCALE`.
fn value_roles(code: &str, max: f64) -> (Option<String>, Option<&'static str>) {
    let code = code.split(';').next().unwrap_or("").trim();
    let digits = |c: char| matches!(c, '#' | '0' | ',' | '.' | '?');
    if code.is_empty() || code.eq_ignore_ascii_case("general") {
        return (None, None);
    }
    // `[$€-407]` names its symbol, quotes a text
    let mut plain = String::new();
    let mut it = code.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '[' => {
                let t: String = it.by_ref().take_while(|c| *c != ']').collect();
                if let Some(s) = t.strip_prefix('$') {
                    plain.push_str(s.split('-').next().unwrap_or(""));
                }
            }
            '"' | '\\' => {}
            '_' | '*' => {
                it.next();
            }
            c => plain.push(c),
        }
    }
    let Some(a) = plain.find(digits) else {
        return (None, None);
    };
    let b = plain.rfind(digits).unwrap_or(a) + 1;
    let (before, number, after) = (&plain[..a], &plain[a..b], &plain[b..]);
    let scale = match number.len() - number.trim_end_matches(',').len() {
        0 => None,
        1 => Some("K"),
        2 => Some("M"),
        _ => Some("B"),
    };
    let around = format!("{before}{after}");
    for sym in ["€", "$", "£", "¥"] {
        if around.contains(sym) {
            return (Some(sym.into()), scale);
        }
    }
    if after.trim() == "%" {
        return (Some("percent".into()), None);
    }
    if !after.trim().is_empty() {
        return (Some(format!(" {}", after.trim())), None);
    }
    if !before.trim().is_empty() {
        return (Some(before.trim_start().to_string()), None);
    }
    let comma = number.contains(',') && max < 10_000.0;
    (comma.then(|| "comma".to_string()), None)
}

/// Is the format one of shares (`0%`, a fraction shown in percent)?
fn share(code: &str) -> bool {
    let c = code.split(';').next().unwrap_or("").trim();
    c.ends_with('%') && !c.contains('"') && !c.contains('\\')
}

/// A chart part as a chunk; `Err` says what kind it is when we have none.
/// `accent` gives a theme colour (`accent1`, …) as `RRGGBB`.
pub(crate) fn from_xml(
    xml: &str,
    accent: &dyn Fn(&str) -> Option<String>,
) -> Result<Chunk, String> {
    let plot = part(xml, "c:plotArea").ok_or("a chart without a plot")?;
    let kinds: Vec<(&str, &str)> = [
        ("c:barChart", "bar"),
        ("c:bar3DChart", "bar"),
        ("c:lineChart", "line"),
        ("c:line3DChart", "line"),
        ("c:areaChart", "area"),
        ("c:area3DChart", "area"),
        ("c:pieChart", "pie"),
        ("c:pie3DChart", "pie"),
        ("c:doughnutChart", "donut"),
        ("c:scatterChart", "scatter"),
        ("c:bubbleChart", "a bubble chart"),
        ("c:radarChart", "a radar chart"),
        ("c:stockChart", "a stock chart"),
        ("c:surfaceChart", "a surface chart"),
        ("c:surface3DChart", "a surface chart"),
        ("c:ofPieChart", "a pie-of-pie chart"),
    ]
    .into_iter()
    .filter(|(t, _)| start_tag(plot, t).is_some())
    .collect();
    let (tag, kind) = match kinds[..] {
        [one] => one,
        [] => return Err("a chart of an unknown kind".into()),
        _ => return Err("a combined chart".into()),
    };
    if kind.starts_with("a ") {
        return Err(kind.into());
    }
    if elements(plot, tag).count() > 1 {
        return Err("a chart with two value axes".into());
    }
    let mut lost: Vec<String> = Vec::new();
    let mut lose = |what: &str, is: bool| {
        if is && !lost.iter().any(|l| l == what) {
            lost.push(what.to_string());
        }
    };
    let body = part(plot, tag).unwrap_or("");
    lose("the 3-D look", tag.contains("3D"));
    lose("trend lines", body.contains("<c:trendline>"));
    lose("error bars", body.contains("<c:errBars>"));
    let scatter = kind == "scatter";
    let pie = matches!(kind, "pie" | "donut");
    let grouping = val(body, "c:grouping").unwrap_or("standard");
    let stacked = matches!(grouping, "stacked" | "percentStacked");

    struct Ser {
        name: Option<String>,
        cats: Vec<Option<String>>,
        ys: Vec<Option<f64>>,
        colour: Option<String>,
        slot: Option<String>,
    }
    // a colour: the theme's by name, and as RRGGBB
    let fill_of = |el: &str| -> (Option<String>, Option<String>) {
        let f = part(el, "a:solidFill").unwrap_or("");
        if let Some(h) = val(f, "a:srgbClr") {
            return (Some(h.to_ascii_uppercase()), None);
        }
        match val(f, "a:schemeClr") {
            Some(s) => (accent(s), Some(s.to_string())),
            None => (None, None),
        }
    };
    let mut x_code = String::new();
    let mut series: Vec<Ser> = Vec::new();
    let mut joined = false;
    for s in elements(body, "c:ser") {
        let cats = part(s, if scatter { "c:xVal" } else { "c:cat" }).unwrap_or("");
        if x_code.is_empty() && !cats.contains("<c:strRef>") {
            x_code = part(cats, "c:formatCode").map(inner).unwrap_or_default();
        }
        let ys = part(s, if scatter { "c:yVal" } else { "c:val" }).unwrap_or("");
        let head = &s[..s.find("<c:cat>").or(s.find("<c:val>")).unwrap_or(s.len())];
        let pr = part(head, "c:spPr").unwrap_or("");
        let line = part(pr, "a:ln").unwrap_or("");
        joined |= scatter && !line.contains("<a:noFill/>");
        lose(
            "smoothed lines",
            val(s, "c:smooth") == Some("1") && matches!(kind, "line" | "scatter"),
        );
        let (colour, slot) = match kind {
            "line" => fill_of(line),
            "scatter" => fill_of(part(head, "c:marker").unwrap_or(line)),
            _ => fill_of(pr),
        };
        series.push(Ser {
            name: part(head, "c:tx")
                .and_then(|t| part(t, "c:v"))
                .map(inner)
                .filter(|t| !t.trim().is_empty()),
            cats: points(cats),
            ys: points(ys)
                .into_iter()
                .map(|v| v.and_then(|v| v.trim().parse::<f64>().ok()))
                .map(|v| v.filter(|v| v.is_finite()))
                .collect(),
            colour,
            slot,
        });
    }
    if series.iter().all(|s| s.ys.iter().all(Option::is_none)) {
        return Err("a chart without stored numbers".into());
    }
    if pie {
        lose("the outer rings of a donut", series.len() > 1);
        series.truncate(1);
    }
    if stacked {
        // (the first on top, as our charts stack them)
        series.reverse();
    }
    let max = series
        .iter()
        .flat_map(|s| s.ys.iter().flatten())
        .fold(0f64, |a, v| a.max(v.abs()));

    // the axes: categories (or x) first, values second
    let axes: Vec<&str> = if scatter {
        elements(plot, "c:valAx").collect()
    } else {
        ["c:catAx", "c:dateAx", "c:valAx"]
            .iter()
            .flat_map(|t| elements(plot, t))
            .collect()
    };
    let (x_axis, y_axis) = if scatter {
        let bottom = |a: &&&str| matches!(val(a, "c:axPos"), Some("b" | "t"));
        (
            axes.iter().find(bottom).copied().unwrap_or(""),
            axes.iter().find(|a| !bottom(a)).copied().unwrap_or(""),
        )
    } else {
        (
            axes.iter()
                .find(|a| !a.starts_with("<c:valAx"))
                .copied()
                .unwrap_or(""),
            axes.iter()
                .find(|a| a.starts_with("<c:valAx"))
                .copied()
                .unwrap_or(""),
        )
    };
    let scaling = part(y_axis, "c:scaling").unwrap_or("");
    lose("a logarithmic axis", scaling.contains("<c:logBase"));
    lose("fixed axis limits", {
        let own = val(scaling, "c:min") == Some("0") && !scaling.contains("<c:max");
        (scaling.contains("<c:min") || scaling.contains("<c:max")) && !own
    });
    let title_of = |a: &str| part(a, "c:title").map(|t| title_lines(t).join(" "));
    let (x_title, y_title) = (title_of(x_axis), title_of(y_axis));
    let shown = |a: &str| val(a, "c:delete") != Some("1");
    let y_code = start_tag(y_axis, "c:numFmt")
        .filter(|_| shown(y_axis))
        .and_then(|t| attr(t, "formatCode"))
        .map(unescape)
        .unwrap_or_default();
    let labels = part(body, "c:dLbls").filter(|d| val(d, "c:showVal") == Some("1"));
    let code = if y_code.is_empty() || y_code.eq_ignore_ascii_case("general") {
        labels
            .and_then(|d| start_tag(d, "c:numFmt"))
            .and_then(|t| attr(t, "formatCode"))
            .map(unescape)
            .filter(|c| !share(c) || pie)
            .unwrap_or(y_code)
    } else {
        y_code
    };
    let in_shares = share(&code) && !matches!(grouping, "percentStacked");

    let role = match (kind, grouping) {
        ("bar", "percentStacked") => "BARCHART_STACKED_PERCENT",
        ("bar", "stacked") => "BARCHART_STACKED",
        ("bar", _) if in_shares && max <= 1.0 => "BARCHART_PERCENT",
        ("bar", _) => "BARCHART",
        ("line", _) if in_shares && max <= 1.0 => "LINECHART_PERCENT",
        ("line", _) => "LINECHART",
        ("area", "standard") => "AREACHART",
        ("area", _) => "AREACHART_STACKED",
        ("pie", _) => "PIE",
        ("donut", _) => "DONUTCHART",
        _ if joined => "LINECHART",
        _ => "SCATTER",
    };
    lose(
        "the 100 % stack of an area chart",
        kind == "area" && grouping == "percentStacked",
    );
    lose("stacked lines", kind == "line" && stacked);
    lose(
        "the percent format",
        in_shares && !role.ends_with("_PERCENT"),
    );

    // the x of a row as SQL
    let x_date = if scatter || !pie {
        strftime(&x_code).or_else(|| {
            let dated = x_axis.starts_with("<c:dateAx") && !x_code.is_empty();
            dated.then(String::new)
        })
    } else {
        None
    };
    let x_sql = |v: &str| -> String {
        match (&x_date, v.trim().parse::<f64>()) {
            (Some(_), Ok(d)) if (1.0..2_958_466.0).contains(&d) => format!("DATE '{}'", iso(d)),
            (_, Ok(d)) if scatter => n(d),
            _ => sql_text(v),
        }
    };
    let flip = val(body, "c:barDir") == Some("bar");
    // horizontal bars from the bottom up: read from the top
    let upwards =
        flip && part(x_axis, "c:scaling").and_then(|s| val(s, "c:orientation")) != Some("maxMin");
    let gap = val(xml, "c:dispBlanksAs") == Some("gap") && kind == "line";
    let several = series.len() > 1;
    let name = |s: &Ser, k: usize| {
        s.name
            .clone()
            .unwrap_or_else(|| format!("Series {}", k + 1))
    };
    let y_sql = |v: Option<f64>| v.map_or("NULL".to_string(), n);
    let mut rows: Vec<String> = Vec::new();
    // the series as the rows name them first
    let mut seen: Vec<usize> = Vec::new();
    if scatter {
        for (k, s) in series.iter().enumerate() {
            for (i, y) in s.ys.iter().enumerate() {
                let x = s.cats.get(i).cloned().flatten();
                let (Some(x), Some(y)) = (x, y) else { continue };
                let tail = if several {
                    format!(", {}", sql_text(&name(s, k)))
                } else {
                    String::new()
                };
                if !seen.contains(&k) {
                    seen.push(k);
                }
                rows.push(format!("({}, {}{tail})", x_sql(&x), n(*y)));
            }
        }
    } else {
        let len = series.iter().map(|s| s.ys.len()).max().unwrap_or(0);
        let cats = series.iter().map(|s| &s.cats).max_by_key(|c| c.len());
        let mut order: Vec<usize> = (0..len).collect();
        if upwards {
            order.reverse();
        }
        for i in order {
            let x = cats
                .and_then(|c| c.get(i).cloned().flatten())
                .unwrap_or_else(|| (i + 1).to_string());
            let none = series
                .iter()
                .all(|s| s.ys.get(i).copied().flatten().is_none());
            for (k, s) in series.iter().enumerate() {
                let y = s.ys.get(i).copied().flatten();
                if y.is_none() && several && !gap && !(none && k == 0) {
                    continue;
                }
                let tail = if several {
                    format!(", {}", sql_text(&name(s, k)))
                } else {
                    String::new()
                };
                if !seen.contains(&k) {
                    seen.push(k);
                }
                rows.push(format!("({}, {}{tail})", x_sql(&x), y_sql(y)));
            }
        }
    }

    // colours: the theme's in order need no saying
    let levels: Vec<(String, Option<String>, Option<String>)> = if pie {
        let mut out = Vec::new();
        for (i, c) in series[0].cats.iter().enumerate() {
            let own = elements(body, "c:dPt")
                .find(|p| val(p, "c:idx").and_then(|v| v.parse::<usize>().ok()) == Some(i))
                .map(|p| fill_of(part(p, "c:spPr").unwrap_or("")))
                .unwrap_or((None, None));
            out.push((c.clone().unwrap_or_default(), own.0, own.1));
        }
        out
    } else {
        series
            .iter()
            .enumerate()
            .map(|(k, s)| (name(s, k), s.colour.clone(), s.slot.clone()))
            .collect()
    };
    let mut colours = None;
    if several || pie {
        // (the order our charts take by themselves)
        let sorted = if matches!(role, "BARCHART" | "BARCHART_PERCENT") {
            levels.windows(2).all(|w| w[0].0 <= w[1].0)
        } else {
            pie || seen.windows(2).all(|w| w[0] < w[1])
        };
        let count = levels.len();
        let slot = |i: usize| {
            // (reversed by us above: PowerPoint counted from the other end)
            let k = if stacked { count - 1 - i } else { i };
            format!("accent{}", k % 6 + 1)
        };
        let in_order = levels.iter().enumerate().all(|(i, (_, hex, s))| match s {
            Some(s) => *s == format!("accent{}", i % 6 + 1),
            None => hex.is_none() && !stacked,
        });
        if !(sorted && in_order) {
            let map: Vec<Option<String>> = levels
                .iter()
                .enumerate()
                .map(|(i, (l, hex, _))| {
                    let hex = hex.clone().or_else(|| accent(&slot(i)))?;
                    (!l.contains([':', ';', '\n']) && !l.trim().is_empty())
                        .then(|| format!("{}:#{}", l.trim(), hex.to_ascii_lowercase()))
                })
                .collect();
            if map.iter().all(Option::is_some) {
                colours = Some(map.into_iter().flatten().collect::<Vec<_>>().join("; "));
            } else {
                lose("the order and colours of its series", true);
            }
        }
    } else if let (Some(hex), first) = (&levels[0].1, accent("accent1")) {
        lose("its own colour", Some(hex) != first.as_ref());
    }

    // names: a title our charts take from the column needs no role
    let named = |t: &Option<String>, bare: &str| -> (String, Option<String>) {
        match t.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) if tidy_title(t).as_deref() == Some(t) => (t.to_string(), None),
            Some(t) => (bare.to_string(), Some(t.to_string())),
            None => (bare.to_string(), None),
        }
    };
    let (x_name, x_role) = named(&x_title, "x");
    let (mut y_name, y_role) = named(&y_title, "y");
    if y_name == "y" && !several {
        if let Some(t) = series[0].name.as_deref().map(str::trim) {
            if tidy_title(t).as_deref() == Some(t) && (pie || y_role.is_none()) {
                y_name = t.to_string();
            }
        }
    }
    if y_name == x_name {
        y_name.push_str(" (value)");
    }
    let mut s_name = "series".to_string();
    while s_name == x_name || s_name == y_name {
        s_name.push('_');
    }

    let mut cols: Vec<String> = Vec::new();
    let x_as = if pie { "CATEGORY" } else { "XAXIS" };
    cols.push(format!("{}::{x_as}", sql_name(&x_name)));
    cols.push(format!("{}::{role}", sql_name(&y_name)));
    if several {
        cols.push(format!("{}::CATEGORY", sql_name(&s_name)));
    }
    let mut say = |v: Option<String>, role: &str| {
        if let Some(v) = v {
            cols.push(format!("{}::{role}", sql_text(&v)));
        }
    };
    let head = xml.find("<c:plotArea").map_or("", |i| &xml[..i]);
    let mut lines = part(head, "c:title").map(title_lines).unwrap_or_default();
    let auto = val(head, "c:autoTitleDeleted") != Some("1");
    // (PowerPoint titles a chart of one series by its name unless told not to)
    if lines.is_empty() && auto && !several {
        lines.extend(series[0].name.clone());
    }
    let mut lines = lines.into_iter();
    say(lines.next(), "TITLE");
    let rest: Vec<String> = lines.collect();
    say((!rest.is_empty()).then(|| rest.join(" ")), "SUBTITLE");
    if !pie {
        say(x_role, "XTITLE");
        say(y_role, "YTITLE");
    }
    let (fmt, scale) = value_roles(&code, max);
    if !share(&code) {
        say(fmt, "YFORMAT");
        say(scale.map(str::to_string), "MONEY_SCALE");
    }
    if let Some(p) = x_date.filter(|p| !p.is_empty() && rows.iter().any(|r| r.contains("DATE '"))) {
        let ours = ["%b %Y", "%Y-%m-%d", "%-d %b"].contains(&p.as_str());
        say((!ours).then_some(p), "XFORMAT");
    }
    if let Some(l) = labels {
        let place = match val(l, "c:dLblPos") {
            Some("ctr") => "center",
            Some("inEnd" | "inBase") => "inside",
            _ if stacked => "center",
            _ => "outside",
        };
        say(Some(place.into()), "DATALABELS");
    }
    lose(
        "names or shares in its data labels",
        part(body, "c:dLbls").is_some_and(|d| {
            ["c:showCatName", "c:showSerName", "c:showPercent"]
                .iter()
                .any(|t| val(d, t) == Some("1"))
        }),
    );
    say(colours, "COLORS");
    if several || pie {
        let at = part(xml, "c:legend").map(|l| match val(l, "c:legendPos") {
            Some("t") => "top",
            Some("b") => "bottom",
            Some("l") => "left",
            _ => "right",
        });
        let usual = if stacked { "right" } else { "top" };
        let at = at.unwrap_or("none");
        say((at != usual).then(|| at.to_string()), "LEGEND");
    }
    if flip {
        cols.push("true::FLIP".into());
    }
    let mut names = vec![sql_name(&x_name), sql_name(&y_name)];
    if several {
        names.push(sql_name(&s_name));
    }
    Ok(Chunk {
        sql: format!(
            "SELECT {}\nFROM (VALUES\n  {}\n) AS t({});",
            cols.join(", "),
            rows.join(",\n  "),
            names.join(", ")
        ),
        lost,
    })
}

/// What a chart shows, as text for a slide's fingerprint: a program that
/// saves the deck again writes the XML its own way.
pub(crate) fn print(xml: &str) -> String {
    match from_xml(xml, &|s| Some(s.to_string())) {
        Ok(c) => c.sql,
        Err(_) => xml.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ser(name: &str, ys: &[&str]) -> String {
        let pts = |v: &[&str]| -> String {
            v.iter()
                .enumerate()
                .map(|(i, y)| format!("<c:pt idx=\"{i}\"><c:v>{y}</c:v></c:pt>"))
                .collect()
        };
        format!(
            "<c:ser><c:idx val=\"0\"/><c:order val=\"0\"/><c:tx><c:strRef><c:f>S!$B$1</c:f><c:strCache><c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{name}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:f>S!$A$2</c:f><c:strCache><c:ptCount val=\"2\"/>{}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>S!$B$2</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val=\"2\"/>{}</c:numCache></c:numRef></c:val></c:ser>",
            pts(&["Q1", "Q2"]),
            pts(ys)
        )
    }
    fn chart(auto_deleted: u8, plot: &str) -> String {
        format!("<c:chartSpace><c:chart><c:autoTitleDeleted val=\"{auto_deleted}\"/><c:plotArea>{plot}</c:plotArea></c:chart></c:chartSpace>")
    }
    fn bars(tag: &str, sers: &str) -> String {
        format!("<{tag}><c:barDir val=\"col\"/><c:grouping val=\"clustered\"/>{sers}</{tag}>")
    }
    fn read(xml: &str) -> Result<Chunk, String> {
        from_xml(xml, &|_| None)
    }

    /// #1606: charts PowerPoint made, not we: what has no chart of ours is
    /// refused by name, what is lost of the rest is said.
    #[test]
    fn foreign_charts() {
        let one = ser("Sales", &["1200.5", "2"]);
        let two = format!("{one}{}", ser("Costs", &["1", "3"]));

        let c = read(&chart(1, &bars("c:barChart", &one))).unwrap();
        assert!(c.sql.contains("('Q1', 1200.5)"), "{}", c.sql);
        assert!(!c.sql.contains("::TITLE"), "{}", c.sql);
        assert!(c.lost.is_empty(), "{:?}", c.lost);
        // PowerPoint titles a chart of one series by its name, unless told not to
        let c = read(&chart(0, &bars("c:barChart", &one))).unwrap();
        assert!(c.sql.contains("'Sales'::TITLE"), "{}", c.sql);
        let c = read(&chart(0, &bars("c:barChart", &two))).unwrap();
        assert!(!c.sql.contains("::TITLE"), "{}", c.sql);
        assert!(c.sql.contains("::CATEGORY"), "{}", c.sql);

        let c = read(&chart(1, &bars("c:bar3DChart", &one))).unwrap();
        assert_eq!(c.lost, ["the 3-D look"]);

        let bar = bars("c:barChart", &one);
        for (plot, why) in [
            (
                format!("{bar}<c:lineChart>{one}</c:lineChart>"),
                "a combined chart",
            ),
            (format!("{bar}{bar}"), "a chart with two value axes"),
            (
                format!("<c:radarChart>{one}</c:radarChart>"),
                "a radar chart",
            ),
            (String::new(), "a chart of an unknown kind"),
        ] {
            assert_eq!(read(&chart(1, &plot)).err().as_deref(), Some(why));
        }
    }
}
