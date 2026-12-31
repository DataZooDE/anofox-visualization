//! anofox-optimize's planning schemas (contract 2, #1483):
//!
//! - `choice` (`opt_mckp_by`): `model_id?, unit, option, value, selected,
//!   cost?[], budget?[]` — a row per unit, a dot per option at its value,
//!   the chosen one large and named; the budget use in the caption.
//! - `plan` (`opt_lotsize_by`): `model_id?, item, period, production,
//!   inventory?, demand?, dependent_demand?, backlog?` — a panel per item:
//!   production as bars, backlog as red bars below zero, inventory and
//!   demand as lines.
//! - `flow` (`opt_transport_by`): `model_id?, source, sink, flow,
//!   fill_rate?` — the source × sink heatmap ([`super::matrix`]); a sink
//!   that is not fully served says so in its label.
//!
//! Several models, a producer group column or scenarios are panels (`flow`:
//! rows). An infeasible result carries NULLs: the plot says so and names the
//! violated constraint.

use super::look::{self, Labels};
use super::stats::{self, fin, fmt_num, s, text_of, Frame, Out};
use super::{matrix, Row, Table};
use crate::{Place, RenderOptions};
use ggplot_rs::prelude::*;
use serde_json::Value as J;

const CHOICE: &[&str] = &["unit", "option", "value", "selected", "cost", "budget"];
const PLAN: &[&str] = &[
    "item",
    "period",
    "demand",
    "dependent_demand",
    "production",
    "setup",
    "inventory",
    "backlog",
];
/// A plan's series: name, values, colour.
type Series<'a> = (&'a str, &'a [Value], (u8, u8, u8));
/// The certificate columns (contract 2) every optimizer table carries.
const CERTIFICATE: &[&str] = &["status", "violated", "guarantee", "bound", "gap"];

/// "infeasible: capacity[oven,p3]" when the result holds no solution.
fn unsolved(t: &Table) -> String {
    let first = |k: &str| t.text(k).iter().find_map(text_of);
    let status = first("status").unwrap_or_else(|| "no solution".into());
    match first("violated") {
        Some(v) => format!("{status}: {v}"),
        None => status,
    }
}

/// The panel of each row: the varying ones of the group column, the model
/// and `more`; `None` with a single panel.
fn panels(t: &Table, own: &[&str], more: &[&str]) -> Option<Vec<Value>> {
    let own: Vec<&str> = own.iter().chain(CERTIFICATE).copied().collect();
    let group = t.producer_group(&own);
    let keys: Vec<&str> = more
        .iter()
        .copied()
        .chain(group.as_deref())
        .chain(t.model_key())
        .collect();
    stats::combo(t, &keys)
}

/// One panel per level; `ncol`: columns, when the caller knows better than
/// the usual grid.
fn faceted(plot: GGPlot, panels: &[Value], ncol: Option<usize>, scales: FacetScales) -> GGPlot {
    let mut levels: Vec<String> = Vec::new();
    for p in panels.iter().filter_map(text_of) {
        if !levels.contains(&p) {
            levels.push(p);
        }
    }
    let ncol = ncol.unwrap_or_else(|| stats::grid_cols(levels.len(), 4));
    plot.facet_wrap_free("facet", Some(ncol), scales)
        .facet_levels(&levels)
}

/// "budget 1: 87 of 90 (97 %)" per budget, over the chosen `rows`.
fn budgets(t: &Table, rows: &[usize]) -> Vec<String> {
    let list = |i: usize, k: &str| -> Vec<f64> {
        let v = t.rows[i].get(k).and_then(J::as_array);
        v.map(|a| a.iter().filter_map(J::as_f64).collect())
            .unwrap_or_default()
    };
    let caps = rows.first().map(|&i| list(i, "budget")).unwrap_or_default();
    caps.iter()
        .enumerate()
        .map(|(b, cap)| {
            let used: f64 = rows
                .iter()
                .filter_map(|&i| list(i, "cost").get(b).copied())
                .sum();
            let share = if *cap > 0.0 {
                format!(" ({:.0} %)", 100.0 * used / cap)
            } else {
                String::new()
            };
            let name = if caps.len() > 1 {
                format!("budget {}", b + 1)
            } else {
                "budget".into()
            };
            format!("{name}: {} of {}{share}", fmt_num(used), fmt_num(*cap))
        })
        .collect()
}

/// `anofox_plot_choice(tbl)`: see the module docs.
pub(super) fn choice(
    t: &Table,
    options: &Row,
    w: u32,
    h: u32,
    o: &RenderOptions,
    place: Place,
) -> Out {
    t.need(&["unit", "option", "value"])?;
    let units = stats::levels(t, "unit");
    let (unit, option) = (t.text("unit"), t.text("option"));
    let value = t.num("value")?;
    let chosen: Vec<bool> = t
        .rows
        .iter()
        .map(|r| super::selection::picked(r.get("selected")))
        .collect();
    let mut facet = panels(t, CHOICE, &[]);
    let of = |rows: &[usize]| -> f64 { rows.iter().filter_map(|&i| fin(&value[i])).sum() };
    let picked: Vec<usize> = (0..chosen.len()).filter(|&i| chosen[i]).collect();
    let mut caption = Vec::new();
    if picked.is_empty() {
        caption.push(unsolved(t));
    } else if let Some(f) = &mut facet {
        // each panel's name carries what its choice is worth
        let named: Vec<Value> = f
            .iter()
            .map(|p| {
                let mine: Vec<usize> = picked.iter().copied().filter(|&i| f[i] == *p).collect();
                let total = if mine.is_empty() {
                    "no solution".into()
                } else {
                    fmt_num(of(&mine))
                };
                s(format!("{}: {total}", text_of(p).unwrap_or_default()))
            })
            .collect();
        *f = named;
        caption.push("large dot = chosen".into());
    } else {
        caption.push(format!(
            "large dot = chosen, total {}",
            fmt_num(of(&picked))
        ));
        caption.extend(budgets(t, &picked));
    }
    let frame = |rows: &[usize], lift: f64| -> Frame {
        let at = |i: usize| {
            units
                .iter()
                .position(|u| text_of(&unit[i]).as_ref() == Some(u))
                .unwrap_or(0)
        };
        let col = |f: &dyn Fn(usize) -> Value| rows.iter().map(|&i| f(i)).collect::<Vec<_>>();
        let name = |i: usize| text_of(&option[i]).unwrap_or_default();
        let mut out: Frame = vec![
            ("x".into(), col(&|i| value[i].clone())),
            (
                "y".into(),
                col(&|i| Value::Float(stats::slot(at(i), units.len()) + lift)),
            ),
            ("option".into(), col(&|i| s(name(i)))),
            (
                "tip".into(),
                col(&|i| {
                    s(format!(
                        "{} · {}: {}",
                        units[at(i)],
                        name(i),
                        fin(&value[i]).map(fmt_num).unwrap_or_default()
                    ))
                }),
            ),
        ];
        if let Some(f) = &facet {
            out.push(("facet".into(), col(&|i| f[i].clone())));
        }
        out
    };
    let rest: Vec<usize> = (0..chosen.len()).filter(|&i| !chosen[i]).collect();
    let aes = || Aes::new().x("x").y("y").label("tip");
    let dot = |size, color, alpha| GeomPoint {
        size,
        color,
        alpha,
        ..Default::default()
    };
    let mut plot = GGPlot::new(frame(&rest, 0.0))
        .aes(aes())
        .geom_point_with(dot(2.4, o.theme.colors.muted, 0.45));
    if !picked.is_empty() {
        plot = plot
            .geom_point_with(dot(4.0, o.brand(), 1.0))
            .layer_data(frame(&picked, 0.0))
            .layer_aes(aes());
        // the name starts at its dot and runs towards the panel's middle
        let all: Vec<f64> = value.iter().filter_map(fin).collect();
        let mid = (all.iter().copied().fold(f64::INFINITY, f64::min)
            + all.iter().copied().fold(f64::NEG_INFINITY, f64::max))
            / 2.0;
        for (hjust, right) in [(0.0, false), (1.0, true)] {
            let side: Vec<usize> = picked
                .iter()
                .copied()
                .filter(|&i| fin(&value[i]).is_some_and(|v| (v > mid) == right))
                .collect();
            if side.is_empty() {
                continue;
            }
            plot = plot
                .geom_text_with(GeomText {
                    size: 11.0,
                    color: o.theme.colors.ink,
                    hjust,
                    ..Default::default()
                })
                .layer_data(frame(&side, 0.34))
                .layer_aes(Aes::new().x("x").y("y").label("option"));
        }
    }
    if let Some(f) = &facet {
        plot = faceted(plot, f, None, FacetScales::Fixed);
    }
    let plot = plot
        .scale_y_continuous(stats::label_axis(&units))
        .caption(&caption.join(" · "));
    let plot = Labels::from(options).apply(look::styled(plot, o, false), "value", "");
    stats::finish(plot, w, h, place)
}

/// `anofox_plot_plan(tbl)`: see the module docs.
pub(super) fn plan(
    t: &Table,
    options: &Row,
    w: u32,
    h: u32,
    o: &RenderOptions,
    place: Place,
) -> Out {
    if !t.has("production") && t.has("status") {
        return crate::note_svg(None, &unsolved(t), w, h).finish(place);
    }
    t.need(&["item", "period", "production"])?;
    let period = t.text("period");
    let facet = panels(t, PLAN, &["item"]);
    // demand is what customers and parent items take together
    let mut demand = t.num("demand")?;
    for (d, x) in demand.iter_mut().zip(t.num("dependent_demand")?) {
        if let Some(x) = fin(&x) {
            *d = Value::Float(fin(d).unwrap_or(0.0) + x);
        }
    }
    let backlog: Vec<Value> = t
        .num("backlog")?
        .iter()
        .map(|v| {
            fin(v)
                .filter(|b| *b > 0.0)
                .map_or(Value::Na, |b| Value::Float(-b))
        })
        .collect();
    let frame = |series: &[(&str, &[Value])]| -> Frame {
        let mut out: Frame = ["x", "y", "series", "tip", "facet"]
            .iter()
            .map(|k| (k.to_string(), Vec::new()))
            .collect();
        for (name, v) in series {
            for (i, y) in v.iter().enumerate().filter(|(_, y)| fin(y).is_some()) {
                let p = text_of(&period[i]).unwrap_or_default();
                let tip = format!("{p} · {name}: {}", fmt_num(fin(y).unwrap_or(0.0).abs()));
                let panel = facet.as_ref().map_or(Value::Na, |f| f[i].clone());
                for (c, v) in
                    out.iter_mut()
                        .zip([period[i].clone(), y.clone(), s(*name), s(tip), panel])
                {
                    c.1.push(v);
                }
            }
        }
        out
    };
    let (production, inventory) = (t.num("production")?, t.num("inventory")?);
    let c = &o.theme.colors;
    let late = backlog.iter().any(|v| fin(v).is_some());
    let mut bars: Vec<Series> = vec![("production", &production, o.brand())];
    if late {
        bars.push(("backlog", &backlog, c.negative));
    }
    let lines = [
        ("inventory", &inventory[..], c.warning),
        ("demand", &demand[..], c.muted),
    ];
    let scale = |a: Aesthetic, v: &[Series]| {
        ScaleColorDiscrete::new(a)
            .with_levels(v.iter().map(|x| x.0.to_string()).collect())
            .with_palette(v.iter().map(|x| stats::rgba(x.2)).collect())
    };
    let data = |v: &[Series]| frame(&v.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>());
    let periods = stats::levels(t, "period");
    let mut plot = GGPlot::new(data(&bars))
        .aes(Aes::new().x("x").y("y").label("tip"))
        .geom_col_with(GeomCol {
            width: 0.7,
            ..Default::default()
        })
        .position(PositionIdentity)
        .layer_aes(Aes::new().x("x").y("y").fill("series").label("tip"))
        .geom_line_with(GeomLine {
            width: 1.8,
            ..Default::default()
        })
        .layer_data(data(&lines))
        .layer_aes(
            Aes::new()
                .x("x")
                .y("y")
                .color("series")
                .group("series")
                .label("tip"),
        )
        .scale_fill(scale(Aesthetic::Fill, &bars))
        .scale_color(scale(Aesthetic::Color, &lines))
        .scale_x_discrete(
            ScaleDiscrete::new().with_limits(periods.iter().map(String::as_str).collect()),
        );
    if let Some(f) = &facet {
        // several algorithms: a column per item
        let items = t.distinct("item");
        let models = t.model_key().map_or(1, |m| t.distinct(m));
        let ncol = (models > 1 && items <= 4).then_some(items);
        plot = faceted(plot, f, ncol, FacetScales::FreeY);
        // small panels: a few ticks only (a panel has a row per period)
        if f.len() > 6 * periods.len() {
            plot = plot.scale_y_continuous(ScaleContinuous::new().with_n_breaks(3));
        }
    }
    let plot = Labels::from(options).apply(look::styled(plot, o, false), "period", "units");
    stats::finish(plot, w, h, place)
}

/// `anofox_plot_flow(tbl)`: see the module docs.
pub(super) fn flow(
    t: &Table,
    options: &Row,
    w: u32,
    h: u32,
    o: &RenderOptions,
    place: Place,
) -> Out {
    if !t.has("flow") && t.has("status") {
        return crate::note_svg(None, &unsolved(t), w, h).finish(place);
    }
    t.need(&["source", "sink", "flow"])?;
    let (source, sink) = (t.text("source"), t.text("sink"));
    let fill = t.num("fill_rate")?;
    let models = panels(
        t,
        &[
            "source",
            "sink",
            "flow",
            "unit_cost",
            "cost",
            "supply",
            "demand",
            "priority",
            "unmet",
            "fill_rate",
            "shadow_price",
        ],
        &[],
    );
    let rows: Vec<Row> = (0..t.rows.len())
        .map(|i| {
            let mut row = text_of(&source[i]).unwrap_or_default();
            let mut col = text_of(&sink[i]).unwrap_or_default();
            match (&models, fin(&fill[i])) {
                (Some(m), _) => row = format!("{} · {row}", text_of(&m[i]).unwrap_or_default()),
                (None, Some(f)) if f < 0.9995 => {
                    col = format!("{col} ({:.0} % served)", (100.0 * f).floor())
                }
                _ => {}
            }
            [
                ("row", J::from(row)),
                ("col", J::from(col)),
                ("value", t.rows[i]["flow"].clone()),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect()
        })
        .collect();
    matrix::matrix(
        &Table {
            rows: &rows,
            renamed: &[],
        },
        options,
        w,
        h,
        o,
        place,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(plot: &str, rows: &str) -> Result<String, String> {
        let rows: Vec<Row> = serde_json::from_str(rows).unwrap();
        super::super::render(
            plot,
            &rows,
            &Row::new(),
            640,
            400,
            &RenderOptions::default(),
            Place::Doc,
        )
        .map(|(svg, _)| svg)
        .map_err(|e| e.to_string())
    }

    const CHOICE_ROWS: &str = r#"[
        {"unit":"a","option":"none","value":0,"cost":[0,0],"budget":[10,4],"selected":false,"status":"optimal"},
        {"unit":"a","option":"robot","value":18,"cost":[6,1],"budget":[10,4],"selected":true,"status":"optimal"},
        {"unit":"b","option":"none","value":0,"cost":[0,0],"budget":[10,4],"selected":true,"status":"optimal"},
        {"unit":"b","option":"shift","value":30,"cost":[9,0],"budget":[10,4],"selected":false,"status":"optimal"}]"#;

    #[test]
    fn a_choice_names_the_chosen_option_and_the_budget_use() {
        let svg = draw("auto", CHOICE_ROWS).unwrap();
        assert_eq!(svg, draw("choice", CHOICE_ROWS).unwrap());
        assert!(
            svg.contains(">robot</text>") && !svg.contains(">shift</text>"),
            "{svg}"
        );
        assert!(
            svg.contains("total 18 · budget 1: 6 of 10 (60 %) · budget 2: 1 of 4 (25 %)"),
            "{svg}"
        );
    }

    #[test]
    fn an_infeasible_result_says_so() {
        let choice = CHOICE_ROWS
            .replace("true", "null")
            .replace("false", "null")
            .replace("optimal", "infeasible");
        assert!(draw("auto", &choice)
            .unwrap()
            .contains(">infeasible</text>"));
        let plan = r#"[{"item":"a","period":1,"production":null,"status":"infeasible","violated":"capacity[oven,p1]"}]"#;
        assert!(draw("auto", plan)
            .unwrap()
            .contains("infeasible: capacity[oven,p1]"));
        let flow = r#"[{"source":"a","sink":"b","flow":null,"status":"infeasible"}]"#;
        assert!(draw("auto", flow).unwrap().contains(">infeasible<"));
    }

    #[test]
    fn a_plan_has_a_panel_per_item_and_backlog_only_when_there_is_some() {
        let rows = r#"[
            {"item":"cake","period":1,"production":30,"inventory":20,"demand":10,"backlog":0},
            {"item":"cake","period":2,"production":0,"inventory":0,"demand":20,"backlog":BL},
            {"item":"rolls","period":1,"production":5,"inventory":0,"demand":5,"backlog":0}]"#;
        let on_time = draw("auto", &rows.replace("BL", "0")).unwrap();
        assert!(on_time.contains(">cake</text>") && on_time.contains(">rolls</text>"));
        assert!(!on_time.contains(">backlog</text>"));
        assert_eq!(
            on_time.matches(">demand</text>").count(),
            1,
            "one legend entry"
        );
        let late = draw("plan", &rows.replace("BL", "4")).unwrap();
        assert!(late.contains(">backlog</text>"));
        assert!(late.contains("2 · backlog: 4"), "{late}");
    }

    #[test]
    fn a_flow_names_the_sinks_that_go_short() {
        let rows = r#"[
            {"source":"p","sink":"x","flow":30,"fill_rate":0.757},
            {"source":"p","sink":"y","flow":9,"fill_rate":1}]"#;
        let svg = draw("auto", rows).unwrap();
        assert!(svg.contains("x (75 % served)"), "{svg}");
        assert!(svg.contains(">y</text>"), "{svg}");
        assert!(draw("flow", r#"[{"source":"p"}]"#)
            .unwrap_err()
            .contains("sink"));
    }
}
