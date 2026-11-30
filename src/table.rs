//! Table formatting decisions shared by every output: the browser's table
//! (`web/app.js` `renderTable`, through the wasm `table_profile` /
//! `human_header` exports) and the headless SVG table (`dashboard --svg`, the
//! CLI's static HTML). One place decides how a column reads — its header, kind,
//! decimals, unit and default total — so a table looks the same everywhere
//! (the same split as `page_sql`: one builder, every output). Shared vectors:
//! `tests/fixtures/table_vectors.json` (Rust: `tests/table.rs`, browser:
//! `tests/web/table_test.mjs`).

use crate::format::{format_number_l, Locale, UNIT_SPACE};
use crate::MetricFmt;

/// Abbreviations a readable header spells out (or keeps in capitals).
const HDR_WORDS: &[(&str, &str)] = &[
    ("pct", "%"),
    ("percent", "%"),
    ("perc", "%"),
    ("avg", "Avg"),
    ("qty", "Qty"),
    ("num", "No."),
    ("nr", "No."),
    ("amt", "Amount"),
    ("id", "ID"),
    ("sku", "SKU"),
    ("kpi", "KPI"),
    ("url", "URL"),
    ("vat", "VAT"),
    ("eu", "EU"),
    ("us", "US"),
    ("uk", "UK"),
    ("mae", "MAE"),
    ("rmse", "RMSE"),
    ("mape", "MAPE"),
    ("smape", "sMAPE"),
    ("mse", "MSE"),
    ("r2", "R²"),
    ("ci", "CI"),
    ("sd", "SD"),
    ("se", "SE"),
    ("yoy", "YoY"),
    ("mom", "MoM"),
    ("ytd", "YTD"),
    ("eur", "EUR"),
    ("usd", "USD"),
    ("api", "API"),
    ("ui", "UI"),
];

fn hdr_word(w: &str) -> Option<&'static str> {
    HDR_WORDS.iter().find(|(k, _)| *k == w).map(|(_, v)| *v)
}

/// A readable header for a raw column name as SQL emits it (`load_pct` →
/// "Load %", `avgMae` → "Avg MAE"). A name that already looks written for
/// people (capitals, spaces, symbols — an `AS "Header"` alias) is kept.
pub fn human_header(raw: &str) -> String {
    let snake = !raw.is_empty()
        && raw
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !snake && !is_camel(raw) {
        return raw.to_string();
    }
    // camelCase → camel_Case, then words
    let mut split = String::with_capacity(raw.len() + 4);
    let mut prev: Option<char> = None;
    for c in raw.chars() {
        if c.is_ascii_uppercase()
            && prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            split.push('_');
        }
        split.push(c);
        prev = Some(c);
    }
    let words: Vec<String> = split
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect();
    if words.is_empty() {
        return raw.to_string();
    }
    let mut out: Vec<String> = words
        .iter()
        .map(|w| hdr_word(w).map_or_else(|| w.clone(), str::to_string))
        .collect();
    if hdr_word(&words[0]).is_none() {
        let mut cs = out[0].chars();
        out[0] = match cs.next() {
            Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
            None => String::new(),
        };
    }
    out.join(" ")
}

/// `^[a-z]+(?:[A-Z][a-z0-9]*)+$`
fn is_camel(s: &str) -> bool {
    let b = s.as_bytes();
    let lead = b.iter().take_while(|c| c.is_ascii_lowercase()).count();
    if lead == 0 || lead == b.len() {
        return false;
    }
    let mut i = lead;
    while i < b.len() {
        if !b[i].is_ascii_uppercase() {
            return false;
        }
        i += 1;
        while i < b.len() && (b[i].is_ascii_lowercase() || b[i].is_ascii_digit()) {
            i += 1;
        }
    }
    true
}

/// Decimals a column needs so its numbers line up: the most any value uses
/// (after rounding away float noise), at most 3 — or 4 when every value is
/// below 1 in magnitude (rates like 0.0405).
pub fn col_decimals(nums: &[f64]) -> u32 {
    let mut d = 0;
    for n in nums {
        let r = (n.abs() * 1e4).round() / 1e4;
        let s = format!("{r}");
        if let Some(i) = s.find('.') {
            d = d.max((s.len() - i - 1) as u32);
        }
    }
    let small = !nums.is_empty() && nums.iter().all(|n| n.abs() < 1.0);
    d.min(if small { 4 } else { 3 })
}

/// A table cell's value as the profile reads it: a number, a boolean, text,
/// or empty.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Num(f64),
    Bool(bool),
    Text(String),
}

impl Cell {
    /// From JSON as the browser holds a row (numbers, strings — possibly
    /// quoted — booleans, null).
    pub fn from_json(v: &serde_json::Value) -> Cell {
        match v {
            serde_json::Value::Null => Cell::Null,
            serde_json::Value::Bool(b) => Cell::Bool(*b),
            serde_json::Value::Number(n) => n.as_f64().map_or(Cell::Null, Cell::Num),
            serde_json::Value::String(s) => Cell::Text(unquote(s).to_string()),
            other => Cell::Text(other.to_string()),
        }
    }
    fn present(&self) -> bool {
        match self {
            Cell::Null => false,
            Cell::Text(s) => !s.is_empty(),
            _ => true,
        }
    }
    /// Reads as a number: a finite number, or text like `-12.5` / `1e3`.
    fn num_like(&self) -> bool {
        match self {
            Cell::Num(n) => n.is_finite(),
            Cell::Text(s) => is_num_text(s),
            _ => false,
        }
    }
    fn bool_like(&self) -> bool {
        match self {
            Cell::Bool(_) => true,
            Cell::Text(s) => s == "true" || s == "false",
            _ => false,
        }
    }
    /// The numeric value (`parseFloat` of text), if any.
    pub fn num(&self) -> Option<f64> {
        match self {
            Cell::Num(n) => Some(*n),
            Cell::Text(s) => parse_float(s),
            _ => None,
        }
    }
}

fn unquote(s: &str) -> &str {
    let s = s.strip_prefix('"').unwrap_or(s);
    s.strip_suffix('"').unwrap_or(s)
}

/// `^-?\d+(\.\d+)?([eE][+-]?\d+)?$`
fn is_num_text(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let st = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > st
    };
    if !digits(&mut i) {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        if !digits(&mut i) {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if !digits(&mut i) {
            return false;
        }
    }
    i == b.len()
}

/// JavaScript's `parseFloat`: the longest numeric prefix (after whitespace).
fn parse_float(s: &str) -> Option<f64> {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut end = 0;
    let mut best = None;
    while end < b.len() {
        end += 1;
        // a multi-byte character ('—', '€') is never part of a number
        let Some(prefix) = t.get(..end) else { continue };
        if let Ok(v) = prefix.parse::<f64>() {
            if prefix.bytes().any(|c| c.is_ascii_digit()) {
                best = Some(v);
            }
        } else if !matches!(b[end - 1], b'-' | b'+' | b'.' | b'e' | b'E') {
            break;
        }
    }
    best.filter(|v| v.is_finite())
}

/// One per-column unit for `::MONEY` / `::COMPACT` columns: one scale for the
/// whole column (never "$4M" next to "$5.9M" next to "$812K"), chosen by its
/// largest value.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    /// Divide by this (1, 1e3, 1e6, 1e9).
    pub div: f64,
    /// Fixed decimals of the scaled value.
    pub dec: u32,
    /// Currency before / after the number (`$`, ` €`).
    pub pre: String,
    pub post: String,
    /// The scale word (`M`, ` Mio.`), empty for 1.
    pub word: String,
    /// The unit as the header shows it (`$M`, `Mio. €`).
    pub label: String,
    /// The unit goes into the header once; the cells show plain numbers.
    pub in_head: bool,
}

/// How a column reads.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnProfile {
    /// The header people read (with the unit when the cells drop it).
    pub head: String,
    /// The humanised name without the unit.
    pub name: String,
    pub numeric: bool,
    pub bool: bool,
    /// An id or a year: a number shown as a label (no grouping, bars, totals).
    pub label: bool,
    pub ints: bool,
    /// Fixed decimals of a plain number column.
    pub dec: u32,
    pub min: f64,
    pub max: f64,
    pub max_abs: f64,
    /// The default total sums the column (amounts, counts).
    pub additive: bool,
    /// A rate or percentage (`::PERCENT`, or a rate name) that is not
    /// additive: its default total is none (#207).
    pub rate: bool,
    /// Slim in-cell bars (plain numeric columns that vary, not the row key).
    pub bars: bool,
    pub unit: Option<Unit>,
}

impl ColumnProfile {
    /// As the browser reads it (`web/app.js` `renderTable`).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "head": self.head, "name": self.name, "numeric": self.numeric, "bool": self.bool,
            "label": self.label, "ints": self.ints, "dec": self.dec, "min": self.min, "max": self.max,
            "maxAbs": self.max_abs, "additive": self.additive, "rate": self.rate, "bars": self.bars,
            "unit": self.unit.as_ref().map(|u| serde_json::json!({
                "div": u.div, "dec": u.dec, "pre": u.pre, "post": u.post, "word": u.word,
                "label": u.label, "inHead": u.in_head,
            })),
        })
    }
}

/// The inputs of [`profile_column`] besides the values.
#[derive(Clone, Debug, Default)]
pub struct ColumnSpec<'a> {
    /// Raw column name.
    pub name: &'a str,
    /// The column's format role token (`MONEY`, `COMPACT`, `PERCENT`, `METRIC`,
    /// `PLAIN`, `TREND`, `COLORSCALE…`, `BADGE`, `SPARKLINE`, `SPARKBAR`), if any.
    pub fmt: Option<&'a str>,
    /// The first (key) column of the table.
    pub first: bool,
    /// Whole-result min / max from SQL (a `::PAGED` table).
    pub range: Option<(f64, f64)>,
    /// More than one row, or a `::PAGED` table.
    pub many: bool,
    /// This column's `::MONEY_SCALE` entry (`'Amount: K'`, #1430); without
    /// one the panel's (its locale's) applies.
    pub scale: Option<crate::format::ScaleSpec>,
}

const METRICS: &[&str] = &["METRIC", "MONEY", "PERCENT", "COMPACT"];

fn metric_of(f: &str) -> MetricFmt {
    match f {
        "MONEY" => MetricFmt::Money,
        "PERCENT" => MetricFmt::Percent,
        "COMPACT" => MetricFmt::Compact,
        _ => MetricFmt::Plain,
    }
}

/// A column name's words, lower-cased (#227): split at every character that
/// is not a letter or digit, between a lower-case and an upper-case letter
/// (`churnRate` → churn, rate) and between letters and digits (`per10k` →
/// per, 10, k). The name rules below match whole words, so `generated` and
/// `accurate` are no rates and `operations` holds no `ratio`.
fn name_tokens(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev: Option<char> = None;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev = None;
            continue;
        }
        if let Some(p) = prev {
            let camel = p.is_lowercase() && c.is_uppercase();
            let digit = p.is_ascii_digit() != c.is_ascii_digit();
            if (camel || digit) && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        }
        cur.extend(c.to_lowercase());
        prev = Some(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Words that make a column a rate or percentage (web/explore.js ports these:
/// keep in sync).
const RATE_WORDS: &[&str] = &[
    "pct",
    "percent",
    "percentage",
    "percentages",
    "rate",
    "rates",
    "ratio",
    "ratios",
    "share",
    "shares",
    "per",
    "pro",
];

/// Rate and percentage names (#207, #227): no default total — a sum or a
/// plain mean of rates reads as the overall rate and is not. A `%` anywhere,
/// a whole word of [`RATE_WORDS`] (`Per 10k`, `customers_per_10k`, `per10k`,
/// `km_per_h`, `churnRate`, `load_pct`), or a German compound ending in
/// `quote` / `anteil` (`Abschlussquote`, `Marktanteil`). Words, not parts of
/// words: `generated`, `accurate`, `operations`, `shareholders` are no rates.
/// The browser table reads the same rule (wasm `table_profile`).
fn rate_word(name: &str) -> bool {
    name.contains('%')
        || name_tokens(name).iter().any(|t| {
            RATE_WORDS.contains(&t.as_str()) || t.ends_with("quote") || t.ends_with("anteil")
        })
}

/// Words that make a column an average: its default total is the mean
/// (web/explore.js ports these: keep in sync).
const MEAN_WORDS: &[&str] = &[
    "avg",
    "average",
    "mean",
    "median",
    "score",
    "scores",
    "index",
    "percentile",
];

/// Average-like names (#227: whole words, as [`rate_word`]; `zscore` /
/// `fscore` end in `score`): the default total is the mean.
fn mean_word(name: &str) -> bool {
    name_tokens(name)
        .iter()
        .any(|t| MEAN_WORDS.contains(&t.as_str()) || t.ends_with("score"))
}

/// Rate- or average-like names (never summed by default).
pub(crate) fn rate_like(name: &str) -> bool {
    rate_word(name) || mean_word(name)
}

/// `(^|[_\s-])(id|no|nr|nummer|number|code|key|zip|plz|postcode|postal)$|^#|^id[_\s]`
/// (case-insensitive): ids, codes and postcodes read as labels
fn id_like(name: &str) -> bool {
    let n = name.to_lowercase();
    if n.starts_with('#') || n.starts_with("id_") || n.starts_with("id ") {
        return true;
    }
    [
        "id", "no", "nr", "nummer", "number", "code", "key", "zip", "plz", "postcode", "postal",
    ]
    .iter()
    .any(|w| {
        n.strip_suffix(w).is_some_and(|rest| {
            rest.is_empty() || rest.ends_with(['_', '-']) || rest.ends_with(char::is_whitespace)
        })
    })
}

fn year_named(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("year") || n.contains("jahr") || n == "yr"
}

/// Profile one column from its values (a sample is fine) — the decisions the
/// browser table and the headless table share.
pub fn profile_column(spec: &ColumnSpec, values: &[Cell], locale: &Locale) -> ColumnProfile {
    let f = spec.fmt.unwrap_or("");
    let present: Vec<&Cell> = values.iter().filter(|c| c.present()).collect();
    let nums: Vec<f64> = present.iter().filter_map(|c| c.num()).collect();
    // (::PLAIN only drops the bar: whether the column is numeric comes from its
    // values, so a text column with a few number-like cells stays text)
    let num_fmt = METRICS.contains(&f)
        || f.starts_with("COLORSCALE")
        || f == "TREND"
        || f == "PVALUE"
        || f == "SCIENTIFIC";
    let numeric = num_fmt
        || if present.is_empty() {
            spec.range.is_some()
        } else {
            present.iter().all(|c| c.num_like())
        };
    let bool = f.is_empty() && !present.is_empty() && present.iter().all(|c| c.bool_like());
    let ints = nums.iter().all(|n| n.fract() == 0.0);
    let year_like = ints
        && !nums.is_empty()
        && nums.iter().all(|n| (1800.0..=2200.0).contains(n))
        && year_named(spec.name);
    let label = numeric && ints && (id_like(spec.name) || year_like);
    let (lo, hi) = match spec.range {
        Some(r) => r,
        None if nums.is_empty() => (0.0, 0.0),
        None => (
            nums.iter().copied().fold(f64::INFINITY, f64::min),
            nums.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        ),
    };
    let max_abs = match lo.abs().max(hi.abs()) {
        m if m > 0.0 => m,
        _ => 1.0,
    };
    let name = human_header(spec.name);
    // #1430: a ::MONEY column in the scale its ::MONEY_SCALE asks for (the
    // locale only carries it; the column scales itself)
    let scale = spec
        .scale
        .or(locale.amount_scale)
        .filter(|_| f == "MONEY")
        .map(|sc| sc.pick(max_abs));
    let locale = &locale.unscaled();
    let unit = (f == "MONEY" || f == "COMPACT").then(|| {
        use crate::format::AmountScale;
        let (div, word) = if let Some(sc) = scale {
            match sc {
                AmountScale::Full => (1.0, ""),
                AmountScale::K => (1e3, "K"),
                AmountScale::M => (1e6, "M"),
                AmountScale::B => (1e9, "B"),
            }
        } else if max_abs >= 1e9 {
            (1e9, "B")
        } else if max_abs >= 1e6 {
            (1e6, "M")
        } else if f == "COMPACT" && max_abs >= 1e4 {
            (1e3, "K")
        } else {
            (1.0, "")
        };
        let scaled = max_abs / div;
        let dec = if div == 1.0 {
            if f == "MONEY" && max_abs < 100.0 && !ints {
                2
            } else {
                0
            }
        } else if scaled >= 100.0 {
            0
        } else if scaled >= 10.0 {
            1
        } else {
            2
        };
        // the currency's place and symbol, from the locale's money format
        let sample = if f == "MONEY" {
            format_number_l(1234.0, MetricFmt::Money, locale)
        } else {
            "1234".into()
        };
        let first = sample.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
        let last = sample
            .rfind(|c: char| c.is_ascii_digit())
            .map_or(sample.len(), |i| i + 1);
        let mut pre = sample[..first].to_string();
        let mut post = sample[last..].to_string();
        let mut word = scale_word(word, locale);
        if let Some(sc) = scale.filter(|s| *s != AmountScale::Full) {
            // the amount's own unit: `T€`, `Mio. €`, `€K`
            let (a, b) = crate::format::amount_affixes(sc, locale, locale.currency);
            (pre, post, word) = (a, b, String::new());
        }
        let label = format!("{pre}{word}{post}")
            .replace('\u{a0}', " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let in_head = !label.is_empty() && spec.many && !name.contains(&label);
        Unit {
            div,
            dec,
            pre,
            post,
            word,
            label,
            in_head,
        }
    });
    let head = match &unit {
        Some(u) if u.in_head => format!("{name} ({})", u.label.replace(' ', "\u{a0}")),
        _ => name.clone(),
    };
    let additive = numeric
        && !label
        && (f == "MONEY"
            || f == "COMPACT"
            || ((f.is_empty() || f == "PLAIN") && ints && !rate_like(spec.name)));
    // (a p-value is never totalled either, #884)
    let rate =
        numeric && !label && !additive && (f == "PERCENT" || f == "PVALUE" || rate_word(spec.name));
    ColumnProfile {
        head,
        name,
        numeric,
        bool,
        label,
        ints,
        dec: if numeric && (f.is_empty() || f == "PLAIN") {
            col_decimals(&nums)
        } else if numeric && f == "PERCENT" {
            // #877: one decimal count per column (95.0% beside 95.7%)
            col_decimals(&nums).min(1)
        } else if numeric && f == "METRIC" {
            col_decimals(&nums).min(2)
        } else {
            0
        },
        min: lo,
        max: hi,
        max_abs,
        additive,
        rate,
        bars: numeric && f.is_empty() && !label && hi != lo && !spec.first && spec.many,
        unit,
    }
}

/// The scale word of a unit in the locale, from its compact units, so a
/// header reads like the locale's KPIs (`M` → ` Mio.` in German, ` mln` in
/// Polish). English writes it against the symbol (`€M`); a locale without a
/// word at that step keeps the English letter (`Tsd.` for German thousands).
fn scale_word(w: &str, l: &Locale) -> String {
    if w.is_empty() || l.tag.starts_with("en") {
        return w.into();
    }
    let i = match w {
        "K" => 0,
        "M" => 1,
        _ => 2,
    };
    let word = match l.compact[i] {
        "" if i == 0 && l.tag.starts_with("de") => "Tsd.",
        "" => w,
        u => u,
    };
    format!("\u{a0}{word}")
}

/// How negative numbers read (theme `chrome.negatives`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Negatives {
    /// A true minus sign (−).
    #[default]
    Minus,
    /// Accounting parentheses.
    Parens,
    /// A minus sign, coloured by the renderer.
    Red,
}

impl Negatives {
    pub fn parse(s: &str) -> Negatives {
        match s {
            "parens" => Negatives::Parens,
            "red" => Negatives::Red,
            _ => Negatives::Minus,
        }
    }
}

/// Fixed-decimal, locale-punctuated number (half away from zero, like
/// `Intl.NumberFormat`); `group` = thousands grouping.
fn fixed(n: f64, dec: u32, group: bool, l: &Locale) -> String {
    let p = 10f64.powi(dec as i32);
    let r = (n.abs() * p).round() / p;
    let s = format!("{r:.*}", dec as usize);
    let (int, frac) = match s.find('.') {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s.as_str(), ""),
    };
    let mut g = String::with_capacity(int.len() + int.len() / 3 * 3);
    for (i, ch) in int.chars().enumerate() {
        if group && i > 0 && (int.len() - i) % 3 == 0 {
            g.push_str(l.group);
        }
        g.push(ch);
    }
    let neg = n < 0.0 && r != 0.0;
    let sign = if neg { "-" } else { "" };
    if frac.is_empty() {
        format!("{sign}{g}")
    } else {
        format!("{sign}{g}{}{frac}", l.decimal)
    }
}

/// `n` in scientific notation (#884): three significant digits, the
/// locale's decimal mark, a true minus in the exponent — `1.23e−5`,
/// `-4.5e3`; `0` stays `0`.
pub fn scientific(n: f64, l: &Locale) -> String {
    if n == 0.0 || !n.is_finite() {
        return if n == 0.0 { "0".into() } else { "–".into() };
    }
    let e = n.abs().log10().floor() as i32;
    let m = n.abs() / 10f64.powi(e);
    // 9.995 rounds to 10.00: carry into the exponent
    let (m, e) = if (m * 100.0).round() >= 1000.0 {
        (m / 10.0, e + 1)
    } else {
        (m, e)
    };
    let body = fixed(m, 2, false, l);
    let body = if body.contains(l.decimal) {
        body.trim_end_matches('0')
            .trim_end_matches(l.decimal)
            .to_string()
    } else {
        body
    };
    let sign = if n < 0.0 { "-" } else { "" };
    let exp = if e < 0 {
        format!("\u{2212}{}", -e)
    } else {
        e.to_string()
    };
    format!("{sign}{body}e{exp}")
}

/// A number in a table cell as the column profile formats it: the column's
/// unit (scaled, in the header or the cell), a KPI format, or fixed decimals;
/// a true minus sign or accounting parentheses.
pub fn number_text(
    n: f64,
    p: &ColumnProfile,
    fmt: Option<&str>,
    l: &Locale,
    neg: Negatives,
) -> String {
    let minus = |t: String| -> String {
        match t.strip_prefix('-') {
            Some(rest) if neg == Negatives::Parens => format!("({rest})"),
            Some(rest) => format!("\u{2212}{rest}"),
            None => t,
        }
    };
    if !n.is_finite() {
        return "–".into();
    }
    if let Some(u) = &p.unit {
        let num = fixed(n.abs() / u.div, u.dec, true, l);
        let sign = if n < 0.0 { "-" } else { "" };
        return minus(if u.in_head {
            format!("{sign}{num}")
        } else {
            format!("{sign}{}{num}{}{}", u.pre, u.word, u.post)
        });
    }
    let f = fmt.unwrap_or("");
    // #884: a p-value — "< 0.001" below the conventional floor, else three
    // decimals; scientific notation with a true minus in the exponent
    if f == "PVALUE" {
        return if n < 0.001 {
            format!("< {}", fixed(0.001, 3, false, l))
        } else {
            fixed(n, 3, false, l)
        };
    }
    if f == "SCIENTIFIC" {
        return minus(scientific(n, l));
    }
    // #877: a percent / metric column keeps one decimal count for all rows
    if f == "PERCENT" {
        let sign = if n < 0.0 && n.abs() >= 0.5 * 10f64.powi(-(p.dec as i32)) {
            "-"
        } else {
            ""
        };
        let sp = if l.percent_space { UNIT_SPACE } else { "" };
        return minus(format!("{sign}{}{sp}%", fixed(n.abs(), p.dec, true, l)));
    }
    if f == "METRIC" {
        return minus(fixed(n, p.dec, true, l));
    }
    if METRICS.contains(&f) {
        return minus(format_number_l(n, metric_of(f), l));
    }
    minus(fixed(n, p.dec, !p.label, l))
}

/// The text of one cell (numbers per [`number_text`]; a year among text never
/// grouped; ISO dates in the locale's date order; booleans ✓ / ✗).
pub fn cell_text(
    c: &Cell,
    p: &ColumnProfile,
    fmt: Option<&str>,
    l: &Locale,
    neg: Negatives,
) -> String {
    match c {
        Cell::Null => String::new(),
        Cell::Bool(b) => (if *b { "✓" } else { "✗" }).into(),
        _ if p.bool => (if matches!(c, Cell::Text(s) if s == "true") {
            "✓"
        } else {
            "✗"
        })
        .into(),
        _ if p.numeric => match c.num() {
            Some(n) => number_text(n, p, fmt, l, neg),
            None => match c {
                Cell::Text(s) => s.clone(),
                _ => String::new(),
            },
        },
        Cell::Text(s) => {
            if s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) {
                return s.clone();
            }
            if l.is_default() {
                s.clone()
            } else {
                l.format_date(s)
            }
        }
        Cell::Num(n) => format!("{n}"),
    }
}

/// What a cell *shows* (the browser's cell renderer): [`cell_text`], except a
/// `::TREND` (an arrow and a signed change with one decimal: `▲ +2.7`,
/// `▼ −3.1`, `– 0.0`) and a `::COLORSCALE…` value (≤ 2 decimals; a diverging
/// scale signs positives: `+0.4`).
/// A value inside its `::TREND_NEUTRAL` band (`neutral`) keeps its sign
/// after the dash: `– +0.4`, `– −0.6`.
pub fn display_text(
    c: &Cell,
    p: &ColumnProfile,
    fmt: Option<&str>,
    l: &Locale,
    neg: Negatives,
    neutral: Option<(f64, f64)>,
) -> String {
    let f = fmt.unwrap_or("");
    match c.num() {
        Some(n) if f == "TREND" => {
            let t = fixed(n.abs(), 1, true, l);
            match trend_state(n, neutral) {
                TrendState::Flat => format!("– {t}"),
                TrendState::Neutral if n > 0.0 => format!("– +{t}"),
                TrendState::Neutral => format!("– \u{2212}{t}"),
                TrendState::Up => format!("▲ +{t}"),
                TrendState::Down => format!("▼ \u{2212}{t}"),
            }
        }
        Some(n) if f.starts_with("COLORSCALE") => {
            let t = short_number(n, l, neg);
            if f == "COLORSCALE_DIVERGING" && n > 0.0 {
                format!("+{t}")
            } else {
                t
            }
        }
        _ => cell_text(c, p, fmt, l, neg),
    }
}

/// A number with at most 2 decimals (trailing zeros dropped), grouped, in the
/// locale, with a true minus sign — a trend / colour-scale value or total.
pub fn short_number(n: f64, l: &Locale, neg: Negatives) -> String {
    let t = format_number_l(n, MetricFmt::Plain, l);
    match t.strip_prefix('-') {
        Some(rest) if neg == Negatives::Parens => format!("({rest})"),
        Some(rest) => format!("\u{2212}{rest}"),
        None => t,
    }
}

/// The default aggregation of a column's total: `sum` for amounts and counts,
/// `mean` for averages, scores and other measures; `None` when the column has
/// no total — not a number, a label, a sparkline / badge, or a rate or
/// percentage (#207; the browser shows its tag as "none").
pub fn default_total(p: &ColumnProfile, fmt: Option<&str>) -> Option<&'static str> {
    let f = fmt.unwrap_or("");
    if !p.numeric || p.label || p.rate || f == "SPARKLINE" || f == "SPARKBAR" || f == "BADGE" {
        return None;
    }
    Some(if p.additive { "sum" } else { "mean" })
}

/// The aggregations a `::TOTALS` value may name.
pub const TOTAL_AGGS: &[&str] = &["sum", "mean", "median", "min", "max", "count", "none"];

/// A `::TOTALS` value: one aggregation for every numeric column (`all`) and /
/// or one per column (names as written; the caller matches them).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TotalsSpec {
    pub all: Option<String>,
    pub col: Vec<(String, String)>,
}

/// Parse a `::TOTALS` value (#207): entries split on `;` when the value has
/// one (so a header may hold commas: 'Customers per 10,000 people: none'),
/// else on `,`; `name: agg` or a bare `agg`; `avg` / `average` read as `mean`;
/// unknown entries are skipped. The browser's `parseTotals` (web/app.js) is
/// the same rule (shared vectors: tests/fixtures/table_vectors.json).
pub fn parse_totals(spec: &str) -> TotalsSpec {
    let sep = if spec.contains(';') { ';' } else { ',' };
    let mut out = TotalsSpec::default();
    for part in spec.split(sep) {
        let (name, agg) = match part.rsplit_once(':') {
            Some((n, a)) => (Some(n.trim()), a.trim()),
            None => (None, part.trim()),
        };
        let mut a = agg.to_lowercase();
        if a == "avg" || a == "average" {
            a = "mean".into();
        }
        if !TOTAL_AGGS.contains(&a.as_str()) {
            continue;
        }
        match name {
            None => out.all = Some(a),
            Some(n) if !n.is_empty() => out.col.push((n.to_string(), a)),
            Some(_) => {}
        }
    }
    out
}

/// Whether a next-table option entry (`::TOTALS 'Revenue: sum'`) names the
/// column `col`: its raw name or its header ([`human_header`]),
/// case-insensitive — the browser's `colNamed` (web/app.js `renderTable`).
/// `::MONEY_SCALE` in a table (#1430): one scale for every `::MONEY`
/// column (`'auto'`) and / or one per column (`'Amount: K; Delta: auto'`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoneyScales {
    pub all: Option<crate::format::ScaleSpec>,
    pub col: Vec<(String, crate::format::ScaleSpec)>,
}

impl MoneyScales {
    pub fn parse(spec: &str) -> MoneyScales {
        use crate::format::ScaleSpec;
        let mut out = MoneyScales::default();
        for part in spec
            .split([';', ','])
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            match part.rsplit_once(':') {
                Some((n, v)) => {
                    if let Some(sc) = ScaleSpec::parse(v) {
                        out.col.push((n.trim().to_string(), sc));
                    }
                }
                None => out.all = ScaleSpec::parse(part).or(out.all),
            }
        }
        out
    }

    /// Column `name`'s scale (raw name or header): its own, else `all`.
    pub fn of(&self, name: &str) -> Option<crate::format::ScaleSpec> {
        self.col
            .iter()
            .rev()
            .find(|(n, _)| names_column(name, n))
            .map(|(_, s)| *s)
            .or(self.all)
    }
}

/// `::TREND_NEUTRAL` (#1432): the band around zero in which a `::TREND`
/// value reads neutral, for every `::TREND` column (`all`) or per column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrendBands {
    pub all: Option<(f64, f64)>,
    pub col: Vec<(String, (f64, f64))>,
}

impl TrendBands {
    /// The band of column `name` (raw name or header): its own, else `all`.
    pub fn of(&self, name: &str) -> Option<(f64, f64)> {
        self.col
            .iter()
            .rev()
            .find(|(n, _)| names_column(name, n))
            .map(|(_, b)| *b)
            .or(self.all)
    }
}

/// Parse `'1'` (|x| ≤ 1), `'-2..1'`, or per column `'delta_pct: 1; vs_py:
/// -2..1'` (`;` or `,` between entries; a `,` between digits is a decimal
/// comma). An entry that doesn't parse is skipped.
pub fn parse_trend_neutral(spec: &str) -> TrendBands {
    let num = |t: &str| {
        t.trim()
            .replace(',', ".")
            .replace('\u{2212}', "-")
            .parse::<f64>()
            .ok()
    };
    let band = |t: &str| -> Option<(f64, f64)> {
        let (lo, hi) = match t.split_once("..") {
            Some((a, b)) => (num(a)?, num(b)?),
            None => {
                let x = num(t)?.abs();
                (-x, x)
            }
        };
        (lo.is_finite() && hi.is_finite()).then(|| (lo.min(hi), lo.max(hi)))
    };
    let b = spec.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        let decimal = c == b','
            && i > 0
            && b[i - 1].is_ascii_digit()
            && b.get(i + 1).is_some_and(u8::is_ascii_digit);
        if (c == b';' || c == b',') && !decimal {
            parts.push(&spec[start..i]);
            start = i + 1;
        }
    }
    parts.push(&spec[start..]);
    let mut out = TrendBands::default();
    for part in parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        match part.rsplit_once(':') {
            Some((n, v)) => {
                if let Some(bd) = band(v) {
                    out.col.push((n.trim().to_string(), bd));
                }
            }
            None => out.all = band(part).or(out.all),
        }
    }
    out
}

/// How a `::TREND` value reads: up, down, flat (rounds to 0.0) or neutral
/// (inside the column's `::TREND_NEUTRAL` band, #1432).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrendState {
    Up,
    Down,
    Flat,
    Neutral,
}

pub fn trend_state(n: f64, band: Option<(f64, f64)>) -> TrendState {
    if n.abs() < 0.05 {
        TrendState::Flat
    } else if band.is_some_and(|(lo, hi)| n >= lo && n <= hi) {
        TrendState::Neutral
    } else if n > 0.0 {
        TrendState::Up
    } else {
        TrendState::Down
    }
}

pub fn names_column(col: &str, wanted: &str) -> bool {
    let w = wanted.trim().to_lowercase();
    col.to_lowercase() == w || human_header(col).to_lowercase() == w
}

/// One aggregation of a column's numbers — the browser's totals `aggValue`
/// (web/app.js `renderTable`): `count` is the number of values (0 without
/// any); `sum`, `mean`, `median`, `min`, `max` are `None` without numbers,
/// as is an unknown name.
pub fn aggregate(nums: &[f64], agg: &str) -> Option<f64> {
    if agg == "count" {
        return Some(nums.len() as f64);
    }
    if nums.is_empty() {
        return None;
    }
    Some(match agg {
        "sum" => nums.iter().sum(),
        "mean" => nums.iter().sum::<f64>() / nums.len() as f64,
        "min" => nums.iter().copied().fold(f64::INFINITY, f64::min),
        "max" => nums.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        "median" => {
            let mut s = nums.to_vec();
            s.sort_by(f64::total_cmp);
            let h = s.len() / 2;
            if s.len() % 2 == 1 {
                s[h]
            } else {
                (s[h - 1] + s[h]) / 2.0
            }
        }
        _ => return None,
    })
}

/// A count total: a grouped whole number in the locale (`toLocaleString`).
pub fn count_text(n: usize, l: &Locale) -> String {
    fixed(n as f64, 0, true, l)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1430: a ::MONEY column in thousands — the unit once in the header.
    #[test]
    fn money_columns_in_thousands() {
        let de = Locale::DE_DE;
        let cells = [
            Cell::Num(612_345.0),
            Cell::Num(84_000.0),
            Cell::Num(230_500.0),
        ];
        let spec = |scale| ColumnSpec {
            name: "amount",
            fmt: Some("MONEY"),
            first: false,
            range: None,
            many: true,
            scale,
        };
        let k = Some(crate::format::ScaleSpec::Fixed(
            crate::format::AmountScale::K,
        ));
        let p = profile_column(&spec(k), &cells, &de);
        assert_eq!(p.head, "Amount (T€)");
        let t = |n: f64| number_text(n, &p, Some("MONEY"), &de, Negatives::Minus);
        assert_eq!(
            (t(612_345.0), t(84_000.0), t(230_500.0), t(-4_100.0)),
            ("612".into(), "84".into(), "231".into(), "\u{2212}4".into())
        );
        // the panel's scale (in the locale) works the same; auto picks K here
        let l = Locale::from_tag("de-DE-x-sc-auto").unwrap();
        assert_eq!(profile_column(&spec(None), &cells, &l).head, "Amount (T€)");
        // English: €K
        let en = Locale::from_tag("en-US-u-cu-eur").unwrap();
        assert_eq!(profile_column(&spec(k), &cells, &en).head, "Amount (€K)");
        // without one: as before (full euros below 10⁶)
        assert_eq!(profile_column(&spec(None), &cells, &de).head, "Amount (€)");
        let ms = MoneyScales::parse("Amount: K; Delta: auto");
        assert_eq!(ms.of("amount"), k);
        assert_eq!(ms.of("delta"), Some(crate::format::ScaleSpec::Auto));
        assert_eq!(ms.of("other"), None);
    }

    /// #1432: `::TREND_NEUTRAL` bands and how a trend value reads.
    #[test]
    fn trend_neutral_bands() {
        let b = parse_trend_neutral("1");
        assert_eq!(b.all, Some((-1.0, 1.0)));
        let b = parse_trend_neutral("delta_pct: -2..1; vs_py: 0,5");
        assert_eq!(b.of("delta_pct"), Some((-2.0, 1.0)));
        assert_eq!(b.of("vs_py"), Some((-0.5, 0.5)));
        assert_eq!(b.of("other"), None);
        let b = parse_trend_neutral("2, delta: 1");
        assert_eq!(
            (b.all, b.of("delta"), b.of("x")),
            (Some((-2.0, 2.0)), Some((-1.0, 1.0)), Some((-2.0, 2.0)))
        );
        assert_eq!(parse_trend_neutral("junk"), TrendBands::default());
        let band = Some((-1.0, 1.0));
        assert_eq!(trend_state(12.4, band), TrendState::Up);
        assert_eq!(trend_state(0.4, band), TrendState::Neutral);
        assert_eq!(trend_state(-0.6, band), TrendState::Neutral);
        assert_eq!(trend_state(-7.9, band), TrendState::Down);
        assert_eq!(trend_state(0.02, band), TrendState::Flat);
        assert_eq!(trend_state(0.4, None), TrendState::Up);
        let de = Locale::from_tag("de-DE").unwrap();
        let cells = [Cell::Num(12.4), Cell::Num(-7.9)];
        let spec = ColumnSpec {
            name: "delta_pct",
            fmt: Some("TREND"),
            first: false,
            range: None,
            many: true,
            scale: None,
        };
        let p = profile_column(&spec, &cells, &de);
        let t = |n: f64| {
            display_text(
                &Cell::Num(n),
                &p,
                Some("TREND"),
                &de,
                Negatives::Minus,
                band,
            )
        };
        assert_eq!(t(12.4), "▲ +12,4");
        assert_eq!(t(0.4), "– +0,4");
        assert_eq!(t(-0.6), "– \u{2212}0,6");
        assert_eq!(t(-7.9), "▼ \u{2212}7,9");
    }

    /// #1428: a table header's scale word is the locale's own, as its KPIs.
    #[test]
    fn scale_words_come_from_the_locale() {
        let w = |t: &str, u: &str| scale_word(u, &Locale::from_tag(t).unwrap());
        assert_eq!(w("en-US", "M"), "M");
        assert_eq!(w("de-DE", "K"), "\u{a0}Tsd.");
        assert_eq!(w("de-DE", "M"), "\u{a0}Mio.");
        assert_eq!(w("de-DE", "B"), "\u{a0}Mrd.");
        assert_eq!(w("fr-FR", "B"), "\u{a0}Md");
        assert_eq!(w("de-AT", "M"), "\u{a0}Mio.");
        assert_eq!(w("pl-PL", "M"), "\u{a0}mln");
        assert_eq!(w("es-ES", "B"), "\u{a0}B");
    }

    /// #884: `::PVALUE` and `::SCIENTIFIC`.
    #[test]
    fn pvalue_and_scientific() {
        let us = Locale::default();
        let de = Locale::from_tag("de-DE").unwrap();
        assert_eq!(scientific(0.0000123, &us), "1.23e\u{2212}5");
        assert_eq!(scientific(-4500.0, &us), "-4.5e3");
        assert_eq!(scientific(9.996, &us), "1e1");
        assert_eq!(scientific(1.0, &us), "1e0");
        assert_eq!(scientific(0.0, &us), "0");
        assert_eq!(scientific(0.000123, &de), "1,23e\u{2212}4");
    }

    #[test]
    fn headers() {
        assert_eq!(human_header("load_pct"), "Load %");
        assert_eq!(human_header("avg_mae"), "Avg MAE");
        assert_eq!(human_header("avgMae"), "Avg MAE");
        assert_eq!(human_header("store_id"), "Store ID");
        assert_eq!(human_header("Margin %"), "Margin %");
        assert_eq!(human_header("revenue"), "Revenue");
        assert_eq!(human_header("r2"), "R²");
    }

    #[test]
    fn numbers_and_parse() {
        assert!(
            is_num_text("-12.5") && is_num_text("1e3") && !is_num_text("1.") && !is_num_text("x1")
        );
        assert_eq!(parse_float("12.5abc"), Some(12.5));
        assert_eq!(parse_float("abc"), None);
        assert_eq!(parse_float("—"), None);
        assert_eq!(parse_float("3 €"), Some(3.0));
        assert_eq!(col_decimals(&[1.0, 2.5, 3.25]), 2);
        assert_eq!(col_decimals(&[0.0405, 0.1]), 4);
        assert!(id_like("store_id") && id_like("#") && id_like("id_x") && !id_like("paid"));
        assert!(
            id_like("zip") && id_like("PLZ") && id_like("customer_postcode") && !id_like("zipper")
        );
    }

    #[test]
    fn rate_and_mean_words() {
        for n in [
            "Per 10k",
            "customers_per_10k",
            "per10k",
            "km_per_h",
            "Kunden pro Kopf",
            "load_pct",
            "Margin %",
            "on-time rate",
            "conversion_rate",
            "churnRate",
            "MarginPct",
            "win_rates",
            "price_ratio",
            "Share of MRR at risk (%)",
            "percentage_done",
            "Abschlussquote",
            "Marktanteil",
            "pro10k",
        ] {
            assert!(rate_word(n), "{n}");
        }
        for n in [
            "Supermarket visits",
            "person_count",
            "period",
            "properties",
            "avg_basket",
            "km to DC",
            "generated",
            "accurate",
            "Accurate forecasts",
            "generated_leads",
            "operations",
            "iterations",
            "shareholders",
            "corporate_sales",
            "moderated",
            "latency_percentile",
        ] {
            assert!(!rate_word(n), "{n}");
        }
        assert!(mean_word("avg_basket") && rate_like("avg_basket") && rate_like("Per 10k"));
        for n in [
            "average_price",
            "avgMae",
            "nps_score",
            "zscore",
            "Gini-Index",
            "latency_percentile",
            "Median wait",
        ] {
            assert!(mean_word(n), "{n}");
        }
        for n in [
            "meaning_count",
            "scoreboard_rank",
            "reindexed_pages",
            "generated",
        ] {
            assert!(!mean_word(n), "{n}");
        }
    }

    #[test]
    fn name_tokens_split_words() {
        assert_eq!(name_tokens("churnRate"), ["churn", "rate"]);
        assert_eq!(name_tokens("per10k"), ["per", "10", "k"]);
        assert_eq!(name_tokens("Per 10k"), ["per", "10", "k"]);
        assert_eq!(name_tokens("on-time_rate (%)"), ["on", "time", "rate"]);
        assert_eq!(name_tokens("generated"), ["generated"]);
        assert!(name_tokens("").is_empty() && name_tokens("—").is_empty());
    }

    /// The name words shared with Explore data (web/explore.js, #248).
    #[test]
    fn shared_name_vectors() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/name_vectors.json")).unwrap();
        for c in v["tokens"].as_array().unwrap() {
            let name = c["name"].as_str().unwrap();
            let want: Vec<&str> = c["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap())
                .collect();
            assert_eq!(name_tokens(name), want, "{name}");
        }
        for c in v["rate_like"].as_array().unwrap() {
            let name = c["name"].as_str().unwrap();
            assert_eq!(rate_like(name), c["rate_like"].as_bool().unwrap(), "{name}");
        }
    }

    #[test]
    fn aggregations_and_column_names() {
        let v = [4.0, 1.0, 2.0];
        assert_eq!(aggregate(&v, "sum"), Some(7.0));
        assert_eq!(aggregate(&v, "median"), Some(2.0));
        assert_eq!(aggregate(&[1.0, 2.0, 4.0, 10.0], "median"), Some(3.0));
        assert_eq!(aggregate(&v, "min"), Some(1.0));
        assert_eq!(aggregate(&v, "max"), Some(4.0));
        assert_eq!(aggregate(&[], "count"), Some(0.0));
        assert_eq!(aggregate(&[], "sum"), None);
        assert_eq!(aggregate(&v, "bogus"), None);
        assert_eq!(count_text(12345, &Locale::default()), "12,345");
        assert!(names_column("on_time", "On time") && names_column("Per 10k", " per 10K "));
        assert!(!names_column("people", "peoples"));
    }
}
