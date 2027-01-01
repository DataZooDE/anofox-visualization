//! Input preparation run by [`crate::render_with`] before any chart is drawn:
//!
//! 1. **Shape**: pad every column to the longest one with missing values, so
//!    row-indexed renderers can never index out of bounds.
//! 2. **Sanitise**: non-finite floats (NaN/±inf) become missing — except on
//!    a discrete grouping column (`::CATEGORY`/`::FACET`/`::FACET_FREE`, or
//!    an `::XAXIS` that already carries a text level), where one instead
//!    becomes its own `∞`/`−∞`/`NaN` text level, kept apart from a missing
//!    value's blank one (#340 D). Control characters (other than tab/LF/CR)
//!    are dropped from strings so the extension's own SVG/HTML text stays
//!    well-formed XML. Quotes are kept verbatim: every writer escapes them
//!    (`format::escape_xml`, and ggplot-rs ≥ 0.16 escapes `"`/`'` in
//!    attributes).
//! 3. **Category cap**: a discrete x axis (bars, box/violin/jitter) or a
//!    `::CATEGORY` with more than [`RenderOptions::max_categories`] levels
//!    keeps the largest `max − 1` (by total |measure|, or row count for
//!    raw-row charts) — or, when the rows come ranked by the measure (an
//!    `ORDER BY` on it), the first `max − 1` in row order — and folds the
//!    rest into an `Other` level; aggregating charts sum the folded rows. A
//!    rate or an average (#281: `'percent'::YFORMAT`, or a measure named
//!    like one, the table totals' rule) is never summed, and neither are the
//!    series of a line or step chart (#1638: 40 sensors around 5 are no
//!    `Other` at 50): it keeps `max` levels and the rest are left out, which
//!    a line under the chart says ([`left_out`]).
//!    A chart with `::FOCUS` keeps every line ([`crate::focus`]).
//! 4. **LTTB**: a line/area/step series with more than
//!    [`RenderOptions::max_line_points`] points is downsampled with
//!    Largest-Triangle-Three-Buckets (visual shape preserved, O(n)).

use crate::{Column, Kind, RenderOptions, Role};
use ggplot_rs::prelude::Value;
use std::collections::HashMap;

/// The label folded categories receive.
pub const OTHER: &str = "Other";

pub(crate) fn prepare(cols: &[Column], o: &RenderOptions) -> Vec<Column> {
    let n = cols.iter().map(|c| c.values.len()).max().unwrap_or(0);
    // `::BUBBLE` beside another chart measure is that chart's size; alone it is
    // a scatter measure (sized by an optional `::SIZE`).
    let has_other_measure = cols
        .iter()
        .any(|c| matches!(c.role, Role::Value(k) if k != Kind::Bubble));
    let resolve = |r: Role| match r {
        Role::Value(Kind::Bubble) if has_other_measure => Role::Size,
        Role::Value(Kind::Bubble) => Role::Value(Kind::Point),
        r => r,
    };
    let mut out: Vec<Column> = cols
        .iter()
        .map(|c| {
            // A discrete grouping role — `::CATEGORY`/`::FACET`/`::FACET_FREE`
            // always, an `::XAXIS` only when it already carries a text level
            // (so a genuinely continuous x, where a non-finite value has no
            // sensible position, still drops it as missing) — keeps a
            // non-finite float as its own `∞`/`−∞`/`NaN` level instead of
            // folding it into the same blank level as a missing value
            // (#340 D): otherwise indistinguishable once this pass turns it
            // into `Value::Na` below.
            let discrete = matches!(c.role, Role::Category | Role::Facet | Role::FacetFree)
                || (c.role == Role::X && c.values.iter().any(|v| matches!(v, Value::Str(_))));
            let mut values: Vec<Value> = c.values.iter().map(|v| sanitize(v, discrete)).collect();
            values.resize(n, Value::Na);
            Column::new(c.name.clone(), resolve(c.role), values)
        })
        .collect();
    let kind = out.iter().find_map(|c| match c.role {
        Role::Value(k) => Some(k),
        _ => None,
    });
    let Some(kind) = kind else {
        return out;
    };
    if let Some(on) = crate::focus::levels(&out) {
        out = crate::focus::on_top(out, &on);
    } else if o.max_categories >= 2 && !out.iter().any(|c| c.role == Role::Geometry) {
        out = cap_categories(out, kind, o.max_categories);
    }
    if o.max_line_points >= 3 {
        out = lttb_lines(out, kind, o.max_line_points);
    }
    out
}

fn sanitize(v: &Value, discrete: bool) -> Value {
    match v {
        Value::Float(f) if !f.is_finite() && discrete => Value::Str(crate::value_str(v)),
        Value::Float(f) if !f.is_finite() => Value::Na,
        Value::Str(s) => {
            if s.chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
            {
                Value::Str(
                    s.chars()
                        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
                        .collect(),
                )
            } else {
                v.clone()
            }
        }
        other => other.clone(),
    }
}

/// Roles whose values are one-per-row data (filtered/aggregated together).
/// Everything else (title, formats, ref lines…) is scalar-ish and left as is.
fn row_aligned(r: Role) -> bool {
    matches!(
        r,
        Role::X
            | Role::Y
            | Role::Category
            | Role::Value(_)
            | Role::BandLower
            | Role::BandUpper
            | Role::Size
            | Role::Open
            | Role::High
            | Role::Low
            | Role::YMin
            | Role::YMax
            | Role::XMin
            | Role::XMax
            | Role::Facet
            | Role::FacetFree
            | Role::Rank
            | Role::Censor
            | Role::Focus
            | Role::Tooltip
    )
}

/// An exact grouping key for a cell (floats by bit pattern, so distinct x
/// values never merge).
fn key(v: &Value) -> String {
    match v {
        Value::Str(s) => format!("s{s}"),
        Value::Float(f) => format!("f{}", f.to_bits()),
        Value::Integer(i) => format!("i{i}"),
        Value::DateTime(t) => format!("t{t}"),
        Value::Bool(b) => format!("b{b}"),
        Value::Na => "n".into(),
    }
}

fn cap_categories(mut cols: Vec<Column>, kind: Kind, max: usize) -> Vec<Column> {
    let aggregating = matches!(
        kind,
        Kind::Bar
            | Kind::BarStacked
            | Kind::BarPercent
            | Kind::BarStackedPercent
            | Kind::Line
            | Kind::LinePercent
            | Kind::Step
            | Kind::Area
            | Kind::AreaStacked
            | Kind::Pie
            | Kind::Donut
    );
    let raw_rows = matches!(
        kind,
        Kind::Point | Kind::Jitter | Kind::Boxplot | Kind::Violin | Kind::Density | Kind::Smooth
    );
    if !aggregating && !raw_rows {
        return cols; // heatmap, radar, gauge, … keep their levels
    }
    let x_capped = matches!(
        kind,
        Kind::Bar
            | Kind::BarStacked
            | Kind::BarPercent
            | Kind::BarStackedPercent
            | Kind::Boxplot
            | Kind::Violin
            | Kind::Jitter
    );
    let n = cols.iter().map(|c| c.values.len()).max().unwrap_or(0);
    let signed: Vec<f64> = cols
        .iter()
        .find(|c| matches!(c.role, Role::Value(_)))
        .map(|c| c.values.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect())
        .unwrap_or_default();
    // #281: a rate or an average can't be summed into "Other": left out instead.
    // #1638: nor can the series of a line chart.
    let rate = aggregating && (matches!(kind, Kind::Line | Kind::Step) || rate_measure(&cols));
    let mut dropped = vec![false; n];
    let mut changed = false;
    for target in [Role::Category, Role::X] {
        if target == Role::X && !x_capped {
            continue;
        }
        let Some(ci) = cols.iter().position(|c| c.role == target) else {
            continue;
        };
        if !cols[ci].values.iter().any(|v| matches!(v, Value::Str(_))) {
            continue;
        }
        // Levels in first-seen order: (key, |total| or row count, signed total).
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut levels: Vec<(String, f64, f64)> = Vec::new();
        for (i, v) in cols[ci].values.iter().enumerate() {
            let k = key(v);
            let j = *at.entry(k.clone()).or_insert_with(|| {
                levels.push((k, 0.0, 0.0));
                levels.len() - 1
            });
            if raw_rows {
                levels[j].1 += 1.0;
            } else {
                let s = signed.get(i).copied().unwrap_or(0.0);
                levels[j].1 += s.abs();
                levels[j].2 += s;
            }
        }
        if levels.len() <= max {
            continue;
        }
        let take = if rate { max } else { max - 1 };
        let keep: std::collections::HashSet<String> = if !raw_rows && ranked(&levels) {
            levels.iter().take(take).map(|l| l.0.clone()).collect()
        } else {
            let mut by_size: Vec<&(String, f64, f64)> = levels.iter().collect();
            by_size.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.0.cmp(&b.0))
            });
            by_size
                .into_iter()
                .take(take)
                .map(|l| l.0.clone())
                .collect()
        };
        for (i, v) in cols[ci].values.iter_mut().enumerate() {
            if !keep.contains(&key(v)) {
                if rate {
                    dropped[i] = true;
                } else {
                    *v = Value::Str(OTHER.into());
                }
            }
        }
        changed = true;
    }
    if !changed {
        return cols;
    }
    if rate {
        return drop_rows(cols, &dropped);
    }
    if aggregating {
        cols = aggregate(cols);
    }
    cols
}

/// The note under a chart whose series the cap left out (#1638): `30 of 40
/// series drawn`. `None` when all are there or the rest is in [`OTHER`].
pub(crate) fn left_out(before: &[Column], after: &[Column]) -> Option<String> {
    let series = |cols: &[Column]| {
        let c = cols.iter().find(|c| c.role == Role::Category)?;
        let all: std::collections::HashSet<String> = c
            .values
            .iter()
            .filter(|v| !matches!(v, Value::Na))
            .map(key)
            .collect();
        Some(all)
    };
    let (a, b) = (series(before)?, series(after)?);
    (b.len() < a.len() && b.is_subset(&a))
        .then(|| format!("{} of {} series drawn", b.len(), a.len()))
}

/// The query ranked its levels (#281): their totals, in the order the rows
/// list them, never rise or never fall — an `ORDER BY` on the measure. Then
/// the first levels are the ones the author put first (a worst-first ranking
/// keeps its worst), not the largest.
fn ranked(levels: &[(String, f64, f64)]) -> bool {
    let w: Vec<f64> = levels.iter().map(|l| l.2).collect();
    w.windows(2).all(|p| p[0] >= p[1]) || w.windows(2).all(|p| p[0] <= p[1])
}

/// A rate or an average (#281): `'%'` / `'percent'` / `'pct'` as `::YFORMAT`,
/// or a measure named like one (the table totals' rule, #207 / #227:
/// `on_time_pct`, `On-time %`, `churnRate`, `avg_price`).
fn rate_measure(cols: &[Column]) -> bool {
    let pct = cols
        .iter()
        .filter(|c| c.role == Role::YFormat)
        .flat_map(|c| c.values.iter())
        .find_map(|v| match v {
            Value::Str(s) if !s.trim().is_empty() => Some(s.as_str()),
            _ => None,
        })
        .is_some_and(|s| crate::format::ValueFmt::parse(s) == crate::format::ValueFmt::Percent);
    pct || cols
        .iter()
        .any(|c| matches!(c.role, Role::Value(_)) && crate::table::rate_like(&c.name))
}

/// Leave the rows marked in `dropped` out of every row-aligned column.
fn drop_rows(cols: Vec<Column>, dropped: &[bool]) -> Vec<Column> {
    cols.into_iter()
        .map(|c| {
            if !row_aligned(c.role) {
                return c;
            }
            let values = c
                .values
                .into_iter()
                .enumerate()
                .filter(|(i, _)| !dropped.get(*i).copied().unwrap_or(false))
                .map(|(_, v)| v)
                .collect();
            Column::new(c.name, c.role, values)
        })
        .collect()
}

/// Group row-aligned columns by (x, category), summing measures; other
/// row-aligned columns keep the group's first value. First-seen order.
fn aggregate(cols: Vec<Column>) -> Vec<Column> {
    let n = cols.iter().map(|c| c.values.len()).max().unwrap_or(0);
    let xi = cols.iter().position(|c| c.role == Role::X);
    let ci = cols.iter().position(|c| c.role == Role::Category);
    let mut group_of: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    // a row index into several row-aligned columns
    #[allow(clippy::needless_range_loop)]
    for r in 0..n {
        let mut k = String::new();
        for idx in [xi, ci].into_iter().flatten() {
            k.push_str(&key(&cols[idx].values[r]));
            k.push('\u{1}');
        }
        let g = *group_of.entry(k).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(r);
    }
    cols.into_iter()
        .map(|c| {
            if !row_aligned(c.role) {
                return c;
            }
            let values = groups
                .iter()
                .map(|rows| {
                    if matches!(c.role, Role::Value(_)) {
                        let nums: Vec<f64> =
                            rows.iter().filter_map(|&r| c.values[r].as_f64()).collect();
                        if nums.is_empty() {
                            Value::Na
                        } else {
                            Value::Float(nums.iter().sum())
                        }
                    } else if c.name == crate::ROW_INDEX && rows.len() > 1 {
                        // #751: a merged point is no one row of the result.
                        Value::Na
                    } else {
                        c.values[rows[0]].clone()
                    }
                })
                .collect();
            Column::new(c.name, c.role, values)
        })
        .collect()
}

fn lttb_lines(cols: Vec<Column>, kind: Kind, max: usize) -> Vec<Column> {
    if !matches!(
        kind,
        Kind::Line | Kind::LinePercent | Kind::Area | Kind::Step
    ) {
        return cols;
    }
    let Some(xi) = cols.iter().position(|c| c.role == Role::X) else {
        return cols;
    };
    let Some(vi) = cols.iter().position(|c| matches!(c.role, Role::Value(_))) else {
        return cols;
    };
    let n = cols[vi].values.len();
    if n <= max || cols[xi].values.iter().any(|v| matches!(v, Value::Str(_))) {
        return cols; // short, or a discrete x (order is meaningful as given)
    }
    // Series = CATEGORY levels (or one series).
    let ci = cols.iter().position(|c| c.role == Role::Category);
    let mut series: HashMap<String, Vec<usize>> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    #[allow(clippy::needless_range_loop)]
    for r in 0..n {
        let k = ci.map(|c| key(&cols[c].values[r])).unwrap_or_default();
        series
            .entry(k.clone())
            .or_insert_with(|| {
                order.push(k);
                Vec::new()
            })
            .push(r);
    }
    let mut keep: Vec<usize> = Vec::with_capacity(max * order.len().min(64));
    for k in &order {
        let rows = &series[k];
        let mut pts: Vec<(usize, f64, f64)> = rows
            .iter()
            .filter_map(|&r| {
                Some((
                    r,
                    cols[xi].values[r].as_f64()?,
                    cols[vi].values[r].as_f64()?,
                ))
            })
            .collect();
        if pts.len() <= max {
            keep.extend(pts.iter().map(|p| p.0));
            continue;
        }
        pts.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        keep.extend(lttb(&pts, max));
    }
    keep.sort_unstable();
    cols.into_iter()
        .map(|c| {
            if !row_aligned(c.role) {
                return c;
            }
            let values = keep.iter().map(|&r| c.values[r].clone()).collect();
            Column::new(c.name, c.role, values)
        })
        .collect()
}

/// Largest-Triangle-Three-Buckets over x-sorted `(row, x, y)` points; returns
/// the `threshold` selected row indices (first and last always kept).
pub(crate) fn lttb(pts: &[(usize, f64, f64)], threshold: usize) -> Vec<usize> {
    let n = pts.len();
    if threshold >= n || threshold < 3 {
        return pts.iter().map(|p| p.0).collect();
    }
    let mut out = Vec::with_capacity(threshold);
    out.push(pts[0].0);
    let every = (n - 2) as f64 / (threshold - 2) as f64;
    let mut a = 0usize;
    for i in 0..threshold - 2 {
        let start = ((i as f64 * every) as usize + 1).min(n - 1);
        let end = (((i + 1) as f64 * every) as usize + 1).min(n - 1);
        let nstart = end;
        let nend = (((i + 2) as f64 * every) as usize + 1).min(n);
        let (mut ax, mut ay, mut cnt) = (0.0, 0.0, 0.0);
        for p in &pts[nstart..nend.max(nstart + 1).min(n)] {
            ax += p.1;
            ay += p.2;
            cnt += 1.0;
        }
        if cnt > 0.0 {
            ax /= cnt;
            ay /= cnt;
        }
        let (px, py) = (pts[a].1, pts[a].2);
        let mut best = start;
        let mut best_area = -1.0;
        for (j, p) in pts.iter().enumerate().take(end.max(start + 1)).skip(start) {
            let area = ((px - ax) * (p.2 - py) - (px - p.1) * (ay - py)).abs();
            if area > best_area {
                best_area = area;
                best = j;
            }
        }
        out.push(pts[best].0);
        a = best;
    }
    out.push(pts[n - 1].0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lttb_keeps_endpoints_and_count() {
        let pts: Vec<(usize, f64, f64)> = (0..10_000)
            .map(|i| (i, i as f64, (i as f64 / 50.0).sin()))
            .collect();
        let k = lttb(&pts, 500);
        assert_eq!(k.len(), 500);
        assert_eq!(k[0], 0);
        assert_eq!(*k.last().unwrap(), 9_999);
        assert!(k.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn categories_fold_into_other() {
        let n = 200;
        let cols = vec![
            Column::new(
                "x",
                Role::X,
                (0..n).map(|i| Value::Str(format!("c{i}"))).collect(),
            ),
            Column::new(
                "v",
                Role::Value(Kind::Bar),
                (0..n).map(|i| Value::Float(i as f64)).collect(),
            ),
        ];
        let o = RenderOptions {
            max_categories: 10,
            ..Default::default()
        };
        let out = prepare(&cols, &o);
        let x = &out[0].values;
        assert_eq!(x.len(), 10, "9 kept + Other");
        assert!(x.contains(&Value::Str(OTHER.into())));
        let total: f64 = out[1].values.iter().filter_map(|v| v.as_f64()).sum();
        assert_eq!(
            total,
            (0..n).sum::<usize>() as f64,
            "folded rows are summed"
        );
    }

    #[test]
    fn unordered_bars_keep_the_largest() {
        let n = 200;
        let cols = vec![
            Column::new(
                "x",
                Role::X,
                (0..n).map(|i| Value::Str(format!("c{i}"))).collect(),
            ),
            Column::new(
                "v",
                Role::Value(Kind::Bar),
                (0..n)
                    .map(|i| Value::Float(((i * 37) % 200) as f64))
                    .collect(),
            ),
        ];
        let o = RenderOptions {
            max_categories: 10,
            ..Default::default()
        };
        let out = prepare(&cols, &o);
        let x = &out[0].values;
        assert!(x.contains(&Value::Str(OTHER.into())));
        let kept: std::collections::HashSet<usize> = (0..n)
            .filter(|&i| x.contains(&Value::Str(format!("c{i}"))))
            .collect();
        let expected: std::collections::HashSet<usize> =
            (0..n).filter(|&i| ((i * 37) % 200) >= 191).collect();
        assert_eq!(kept, expected);
    }

    #[test]
    fn ranked_bars_keep_their_first_rows() {
        let n = 200;
        let cols = vec![
            Column::new(
                "x",
                Role::X,
                (0..n).map(|i| Value::Str(format!("c{i}"))).collect(),
            ),
            Column::new(
                "v",
                Role::Value(Kind::Bar),
                (0..n).map(|i| Value::Float(i as f64)).collect(),
            ),
        ];
        let o = RenderOptions {
            max_categories: 10,
            ..Default::default()
        };
        let out = prepare(&cols, &o);
        let x: Vec<String> = out[0]
            .values
            .iter()
            .map(|v| match v {
                Value::Str(s) => s.clone(),
                _ => panic!("expected a string"),
            })
            .collect();
        let expected: Vec<String> = (0..9)
            .map(|i| format!("c{i}"))
            .chain(std::iter::once(OTHER.to_string()))
            .collect();
        assert_eq!(x, expected);
    }

    #[test]
    fn rates_are_not_summed() {
        let n = 200;
        let cols = vec![
            Column::new(
                "x",
                Role::X,
                (0..n).map(|i| Value::Str(format!("c{i}"))).collect(),
            ),
            Column::new(
                "On-time %",
                Role::Value(Kind::Bar),
                (0..n).map(|i| Value::Float((i % 100) as f64)).collect(),
            ),
        ];
        let o = RenderOptions {
            max_categories: 10,
            ..Default::default()
        };
        let out = prepare(&cols, &o);
        let x = &out[0].values;
        assert_eq!(x.len(), 10);
        assert!(!x.contains(&Value::Str(OTHER.into())));
        for v in &out[1].values {
            let f = v.as_f64().unwrap();
            assert!(f <= 99.0, "{f}");
        }
    }

    #[test]
    fn percent_yformat_is_a_rate() {
        let n = 200;
        let cols = vec![
            Column::new(
                "x",
                Role::X,
                (0..n).map(|i| Value::Str(format!("c{i}"))).collect(),
            ),
            Column::new(
                "v",
                Role::Value(Kind::Bar),
                (0..n).map(|i| Value::Float((i % 100) as f64)).collect(),
            ),
            Column::new("f", Role::YFormat, vec![Value::Str("percent".into()); n]),
        ];
        let o = RenderOptions {
            max_categories: 10,
            ..Default::default()
        };
        let out = prepare(&cols, &o);
        let x = &out[0].values;
        assert!(!x.contains(&Value::Str(OTHER.into())));
        assert_eq!(x.len(), 10);
    }

    #[test]
    fn ranked_rates_keep_the_worst() {
        let n = 200;
        let cols = vec![
            Column::new(
                "x",
                Role::X,
                (0..n).map(|i| Value::Str(format!("c{i}"))).collect(),
            ),
            Column::new(
                "on_time_pct",
                Role::Value(Kind::Bar),
                (0..n).map(|i| Value::Float(i as f64 / 2.0)).collect(),
            ),
        ];
        let o = RenderOptions {
            max_categories: 10,
            ..Default::default()
        };
        let out = prepare(&cols, &o);
        let x: Vec<String> = out[0]
            .values
            .iter()
            .map(|v| match v {
                Value::Str(s) => s.clone(),
                _ => panic!("expected a string"),
            })
            .collect();
        let expected: Vec<String> = (0..10).map(|i| format!("c{i}")).collect();
        assert_eq!(x, expected);
        assert!(!x.contains(&OTHER.to_string()));
    }
}
