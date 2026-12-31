//! `embedding`: a map of points (#1631), a row per case.
//!
//! - **Position**: `x :=` / `y :=` name two columns; else the components
//!   `dims :=` (default 1 and 2) of the LIST in `features` / `embedding`
//!   (anofox-ml's `ml_fit_transform_by`: PCA, t-SNE, …); else `x` and `y`.
//! - **Colour**: `color :=`; else a cluster (`cluster`, `cluster_id`), else
//!   an outlier score (`outlier_score`, `anomaly_score`). Text, flags and
//!   small whole numbers are groups; cluster −1 is noise (grey). Anything
//!   else is a colour ramp.
//! - **Outliers**: with an outlier score, the flagged cases (`is_anomaly`)
//!   or the `label_top` most unusual ones are large and named by `label :=`,
//!   `id` or `row_id`. anofox-ml scores the unusual low (scikit-learn's
//!   sign), anofox-tabular high.
//!
//! `facet :=` or several models are panels.

use super::look::{self, Labels};
use super::stats::{self, fin, fmt_num, s, text_of, Frame, Out};
use super::{opt_str, Row, Table};
use crate::{Place, RenderOptions};
use ggplot_rs::prelude::*;
use serde_json::Value as J;

const LISTS: &[&str] = &["features", "embedding"];
const CLUSTERS: &[&str] = &["cluster", "cluster_id"];
const SCORES: &[&str] = &["outlier_score", "anomaly_score"];
const NAMES: &[&str] = &["label", "id", "row_id"];
/// Groups with a colour of their own; the smaller ones share grey.
const MAX_GROUPS: usize = 10;
const NOISE: &str = "noise";

/// Are these the rows of a point map?
pub(super) fn is(rows: &[Row]) -> bool {
    let any = |keys: &[&str], f: &dyn Fn(&J) -> bool| {
        rows.iter()
            .any(|r| keys.iter().any(|k| r.get(*k).is_some_and(f)))
    };
    let list = |v: &J| {
        v.as_array()
            .is_some_and(|a| a.len() > 1 && a.iter().all(J::is_number))
    };
    any(LISTS, &list)
        || (any(&["x"], &J::is_number)
            && any(&["y"], &J::is_number)
            && (any(CLUSTERS, &|v| !v.is_null()) || any(SCORES, &J::is_number)))
}

/// The two positions of every row and what the axes are called.
fn positions(t: &Table, options: &Row) -> Result<[(Vec<Value>, String); 2], String> {
    let named = [opt_str(options, "x"), opt_str(options, "y")];
    let list = LISTS.iter().find(|k| t.has(k));
    if let (Some(key), [None, None]) = (list, &named) {
        let dims: Vec<usize> = match options.get("dims") {
            None | Some(J::Null) => vec![1, 2],
            Some(v) => v
                .as_array()
                .map(|a| a.iter().filter_map(J::as_u64).map(|d| d as usize).collect())
                .unwrap_or_default(),
        };
        let [a, b] = dims[..] else {
            return Err("dims := [1, 2] needs the numbers of two components".into());
        };
        let axis = |d: usize| -> Result<(Vec<Value>, String), String> {
            let at = |r: &Row| r.get(*key)?.as_array()?.get(d.checked_sub(1)?)?.as_f64();
            let v: Vec<Value> = t
                .rows
                .iter()
                .map(|r| at(r).map_or(Value::Na, Value::Float))
                .collect();
            if v.iter().all(|v| fin(v).is_none()) {
                return Err(format!("`{key}` has no component {d}"));
            }
            Ok((v, format!("component {d}")))
        };
        return Ok([axis(a)?, axis(b)?]);
    }
    let [x, y] = named;
    let (x, y) = (x.unwrap_or("x".into()), y.unwrap_or("y".into()));
    t.need(&[&x, &y])?;
    Ok([
        (t.num(&x)?, look::humanize(&x)),
        (t.num(&y)?, look::humanize(&y)),
    ])
}

/// The group of each row and the groups in legend order (largest
/// [`MAX_GROUPS`], then the rest together, then noise), with their colours.
struct Groups {
    of: Vec<Value>,
    levels: Vec<String>,
    colors: Vec<(u8, u8, u8)>,
}

/// `None` when the column is a measure.
fn groups(t: &Table, key: &str, grey: (u8, u8, u8)) -> Option<Groups> {
    let cluster = CLUSTERS.contains(&key);
    let mut names: Vec<(f64, String, usize)> = Vec::new();
    let mut of = Vec::with_capacity(t.rows.len());
    for r in t.rows {
        let (rank, name) = match r.get(key) {
            None | Some(J::Null) => {
                of.push(Value::Na);
                continue;
            }
            Some(J::Number(n)) => {
                let v = n.as_f64()?;
                if v.fract() != 0.0 {
                    return None;
                }
                if cluster && v < 0.0 {
                    (f64::INFINITY, NOISE.to_string())
                } else {
                    (v, fmt_whole(v))
                }
            }
            Some(J::String(s)) => (0.0, s.clone()),
            Some(v) => (0.0, v.to_string()),
        };
        match names.iter_mut().find(|n| n.1 == name) {
            Some(n) => n.2 += 1,
            None => names.push((rank, name.clone(), 1)),
        }
        // whole numbers that hardly repeat measure something
        if !cluster && names.len() > 2 * MAX_GROUPS && r.get(key).is_some_and(J::is_number) {
            return None;
        }
        of.push(s(name));
    }
    let noise = |i: usize| names[i].0 == f64::INFINITY;
    // the largest groups, equal ones by rank, then all in the legend's order
    let mut kept: Vec<usize> = (0..names.len()).filter(|&i| !noise(i)).collect();
    order(&mut kept, &|i| names[i].0);
    order(&mut kept, &|i| -(names[i].2 as f64));
    let small = kept.len().saturating_sub(MAX_GROUPS);
    kept.truncate(MAX_GROUPS);
    let text = kept.iter().all(|&i| names[i].0 == 0.0);
    let top = kept.clone();
    order(&mut kept, &|i| match text {
        true => top.iter().filter(|&&j| names[j].1 < names[i].1).count() as f64,
        false => names[i].0,
    });
    let rest = format!("{small} smaller");
    let mut levels: Vec<String> = kept.iter().map(|&i| names[i].1.clone()).collect();
    let mut colors = look::level_colors(&levels);
    if small > 0 {
        for v in &mut of {
            if text_of(v).is_some_and(|n| n != NOISE && !levels.contains(&n)) {
                *v = s(rest.clone());
            }
        }
        levels.push(rest);
        colors.push(look::REF);
    }
    if (0..names.len()).any(noise) {
        levels.push(NOISE.into());
        colors.push(grey);
    }
    Some(Groups { of, levels, colors })
}

/// Sort `rows` by `key`, equal ones as they were. The module's only sort: a
/// sort's code is generated per closure, and this ships in the browser bundle.
fn order(rows: &mut [usize], key: &dyn Fn(usize) -> f64) {
    rows.sort_by(|&a, &b| key(a).total_cmp(&key(b)));
}

fn fmt_whole(v: f64) -> String {
    format!("{v:.0}")
}

/// `anofox_plot_embedding(tbl)`: see the module docs.
pub(super) fn embedding(
    t: &Table,
    options: &Row,
    w: u32,
    h: u32,
    o: &RenderOptions,
    place: Place,
) -> Out {
    let [(x, x_name), (y, y_name)] = positions(t, options)?;
    let column = |opt: &str, keys: &[&str]| -> Result<Option<String>, String> {
        match opt_str(options, opt) {
            Some(k) => t.need(&[&k]).map(|_| Some(k)),
            None => Ok(keys.iter().find(|k| t.has(k)).map(|k| k.to_string())),
        }
    };
    let color = column("color", &[CLUSTERS, SCORES].concat())?;
    let name = column("label", NAMES)?;
    let facet = match column("facet", &[])? {
        Some(k) => Some(t.text(&k)),
        None => t
            .model_key()
            .filter(|k| t.distinct(k) > 1)
            .map(|k| t.text(k)),
    };
    let muted = o.theme.colors.muted;
    let grouped = color.as_deref().and_then(|k| groups(t, k, muted));
    let measure = match (&color, &grouped) {
        (Some(k), None) => t.num(k)?,
        _ => Vec::new(),
    };

    let mut rows: Vec<usize> = (0..t.rows.len())
        .filter(|&i| fin(&x[i]).is_some() && fin(&y[i]).is_some())
        .collect();
    let dropped = t.rows.len() - rows.len();
    if rows.is_empty() {
        return Err("no row has both positions".into());
    }

    // how unusual each case is, larger = more
    let score = color.as_deref().is_some_and(|k| SCORES.contains(&k));
    let low = measure.iter().filter_map(fin).all(|v| v <= 0.0);
    let unusual = |i: usize| -> f64 {
        let v = measure.get(i).and_then(fin).unwrap_or(f64::NEG_INFINITY);
        if score && low && v.is_finite() {
            -v
        } else {
            v
        }
    };
    let mut caption = Vec::new();
    let mut large: Vec<usize> = Vec::new();
    if grouped.is_some() {
        // noise under the clusters
        let last = |i: usize| {
            grouped
                .as_ref()
                .is_some_and(|g| text_of(&g.of[i]).is_some_and(|n| n != NOISE))
        };
        order(&mut rows, &|i| last(i) as u8 as f64);
    } else if !measure.is_empty() {
        order(&mut rows, &unusual);
    }
    if score {
        let flagged = |i: &usize| super::selection::picked(t.rows[*i].get("is_anomaly"));
        let top = options
            .get("label_top")
            .and_then(J::as_u64)
            .map(|k| k as usize);
        if t.has("is_anomaly") && top.is_none() {
            large = rows.iter().copied().filter(flagged).collect();
            caption.push(format!("large = flagged as unusual ({})", large.len()));
        } else {
            large = rows.iter().rev().copied().take(top.unwrap_or(3)).collect();
            if !large.is_empty() {
                caption.push(format!("large = the {} most unusual", large.len()));
            }
        }
        caption.push(format!(
            "{} = more unusual",
            if low { "lower" } else { "higher" }
        ));
    }
    if dropped > 0 {
        caption.push(format!("{dropped} rows without a position left out"));
    }

    let frame = |rows: &[usize]| -> Frame {
        let col = |f: &dyn Fn(usize) -> Value| rows.iter().map(|&i| f(i)).collect::<Vec<_>>();
        let names = name.as_ref().map(|k| t.text(k));
        let label = |i: usize| names.as_ref().and_then(|n| text_of(&n[i]));
        let shade = |i: usize| match &grouped {
            Some(g) => g.of[i].clone(),
            None => measure.get(i).cloned().unwrap_or(Value::Na),
        };
        let mut out: Frame = vec![
            ("x".into(), col(&|i| x[i].clone())),
            ("y".into(), col(&|i| y[i].clone())),
            ("shade".into(), col(&shade)),
            ("name".into(), col(&|i| s(label(i).unwrap_or_default()))),
            (
                "tip".into(),
                col(&|i| {
                    let what = match shade(i) {
                        Value::Str(g) => Some(g),
                        v => fin(&v).map(fmt_num),
                    };
                    let what = what.zip(color.as_deref()).map(|(v, k)| match &v[..] {
                        NOISE => v,
                        _ => format!("{} {v}", look::humanize(k)),
                    });
                    let parts: Vec<String> = label(i).into_iter().chain(what).collect();
                    s(parts.join(" · "))
                }),
            ),
        ];
        if let Some(f) = &facet {
            out.push(("facet".into(), col(&|i| f[i].clone())));
        }
        out
    };
    let aes = || {
        let a = Aes::new().x("x").y("y").label("tip");
        if color.is_some() {
            a.color("shade")
        } else {
            a
        }
    };
    // the more points, the smaller and lighter
    let (size, alpha) = match rows.len() {
        0..=300 => (2.6, 0.8),
        301..=2000 => (2.0, 0.65),
        _ => (1.4, 0.45),
    };
    let dot = |size, alpha| GeomPoint {
        size,
        color: o.brand(),
        alpha,
        ..Default::default()
    };
    // the colour is each point layer's own: a name stays in the ink
    let mut plot = GGPlot::new(frame(&rows))
        .aes(Aes::new().x("x").y("y"))
        .geom_point_with(dot(size, alpha))
        .layer_aes(aes());
    if !large.is_empty() {
        plot = plot
            .geom_point_with(dot(size + 2.0, 1.0))
            .layer_data(frame(&large))
            .layer_aes(aes());
        if name.is_some() {
            large.truncate(12);
            plot = plot
                .geom_text_repel_with(GeomTextRepel {
                    size: 11.0,
                    color: o.theme.colors.ink,
                    repel: RepelParams {
                        point_size: size + 2.0,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .layer_data(frame(&large))
                .layer_aes(Aes::new().x("x").y("y").label("name"));
        }
    }
    if let Some(k) = &color {
        plot = match &grouped {
            Some(g) => plot.scale_color(
                ScaleColorDiscrete::new(Aesthetic::Color)
                    .with_levels(g.levels.clone())
                    .with_palette(g.colors.iter().copied().map(stats::rgba).collect()),
            ),
            None => {
                let (quiet, loud) = (stats::rgba(look::REF), stats::rgba(stats::ACCENT));
                let (a, b) = if score && low {
                    (loud, quiet)
                } else {
                    (quiet, loud)
                };
                plot.scale_color_gradient(a, b)
            }
        }
        .guide_title(Aesthetic::Color, &look::humanize(k));
    }
    if let Some(f) = &facet {
        let mut levels: Vec<String> = Vec::new();
        for v in f.iter().filter_map(text_of) {
            if !levels.contains(&v) {
                levels.push(v);
            }
        }
        plot = plot
            .facet_wrap_free(
                "facet",
                Some(stats::grid_cols(levels.len(), 4)),
                FacetScales::Fixed,
            )
            .facet_levels(&levels);
    }
    if !caption.is_empty() {
        plot = plot.caption(&caption.join(" · "));
    }
    let mut plot = Labels::from(options).apply(look::styled(plot, o, false), &x_name, &y_name);
    if !measure.is_empty() {
        // a colour bar's numbers need the height
        plot = plot.legend_position(ggplot_rs::theme::LegendPosition::Right);
    }
    stats::finish(plot, w, h, place)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(v: J) -> Vec<Row> {
        serde_json::from_value(v).unwrap()
    }

    fn draw(plot: &str, v: J, options: J) -> Result<String, String> {
        let options: Row = serde_json::from_value(options).unwrap();
        crate::contract::render(
            plot,
            &rows(v),
            &options,
            640,
            400,
            &RenderOptions::default(),
            Place::Doc,
        )
        .map(|r| r.0)
        .map_err(|e| e.to_string())
    }

    #[test]
    fn a_projection_is_recognised_and_other_lists_are_not() {
        assert!(is(&rows(json!([{"id": 1, "features": [0.1, 0.2]}]))));
        assert!(!is(&rows(json!([{"id": 1, "features": ["a", "b"]}]))));
        assert!(!is(&rows(json!([{"id": 1, "features": [0.1]}]))));
        assert!(is(&rows(json!([{"x": 1, "y": 2, "cluster": 0}]))));
        assert!(!is(&rows(json!([{"x": 1, "y": 2}]))));
    }

    #[test]
    fn clusters_are_groups_with_noise_last() {
        let r = rows(json!([{"cluster": -1}, {"cluster": 10}, {"cluster": 2}, {"cluster": 2}]));
        let t = Table {
            rows: &r,
            renamed: &[],
        };
        let g = groups(&t, "cluster", (1, 2, 3)).unwrap();
        assert_eq!(g.levels, ["2", "10", NOISE]);
        assert_eq!(g.colors[2], (1, 2, 3));
    }

    #[test]
    fn many_clusters_keep_the_largest_and_a_measure_is_no_group() {
        let mut v: Vec<J> = (0..13).map(|c| json!({"cluster": c})).collect();
        v.extend((3..13).map(|c| json!({"cluster": c, "g": 0.5})));
        let r = rows(J::Array(v));
        let t = Table {
            rows: &r,
            renamed: &[],
        };
        let g = groups(&t, "cluster", (0, 0, 0)).unwrap();
        assert_eq!(g.levels.len(), 11);
        assert_eq!((&g.levels[0][..], &g.levels[10][..]), ("3", "3 smaller"));
        assert_eq!(text_of(&g.of[0]).unwrap(), "3 smaller");
        assert!(groups(&t, "g", (0, 0, 0)).is_none());
    }

    #[test]
    fn both_score_directions_name_the_unusual_case() {
        let low = json!([
            {"id": "ok1", "features": [0, 0], "outlier_score": -0.4},
            {"id": "odd", "features": [5, 5], "outlier_score": -0.9},
            {"id": "ok2", "features": [1, 0], "outlier_score": -0.5}
        ]);
        let svg = draw("auto", low, json!({"label_top": 1})).unwrap();
        assert!(svg.contains(">odd<") && !svg.contains(">ok1<"));
        assert!(svg.contains("lower = more unusual"));
        let high = json!([
            {"row_id": "a7", "amount": 900, "qty": 1, "anomaly_score": 0.7, "is_anomaly": true},
            {"row_id": "a8", "amount": 40, "qty": 2, "anomaly_score": 0.4, "is_anomaly": false}
        ]);
        let svg = draw("embedding", high, json!({"x": "amount", "y": "qty"})).unwrap();
        assert!(svg.contains(">a7<") && !svg.contains(">a8<"));
        assert!(svg.contains("flagged as unusual (1)") && svg.contains("higher = more unusual"));
    }

    #[test]
    fn what_is_missing_is_named() {
        let e = draw("embedding", json!([{"a": 1}]), json!({})).unwrap_err();
        assert!(e.contains("needs column(s) x, y"), "{e}");
        let e = draw(
            "embedding",
            json!([{"features": [1, 2]}]),
            json!({"dims": [1, 3]}),
        )
        .unwrap_err();
        assert!(e.contains("no component 3"), "{e}");
    }
}
