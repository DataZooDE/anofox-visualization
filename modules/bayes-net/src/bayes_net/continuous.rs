//! Continuous nodes (#1445): a conditional linear Gaussian node (bnlearn's
//! gnet / cgnet, credentia's hybrid networks) whose marginal is a Normal or
//! a mixture of Normals. Its `beliefs :=` rows carry `mean, sd` (and
//! `weight`: several rows are a mixture's components) or a `mixture` cell
//! (`[[weight, mean, sd], …]`); the prior the same way with `prior_mean,
//! prior_sd, prior_weight` or `prior_mixture`. Evidence on it is a `value`.
//!
//! The card the host draws: `{"kind": "continuous", "settable": false,
//! "density": {"mix", "prior", "lo", "hi", "mean", "q": [q05, q95]},
//! "evidence": {"value", "mode"}}` — the span covers the posterior (and the
//! value), the prior only as far as it doesn't flatten the posterior.

use super::{field, get, num, Row};
use serde_json::{json, Map, Value as J};

/// A component: (weight, mean, sd).
type Comp = (f64, f64, f64);

/// How many sds of the posterior the span covers each side.
const SPAN_SD: f64 = 4.0;

/// The prior widens the span to at most this many times the posterior's.
const PRIOR_SPAN: f64 = 3.0;

/// Components from a `mixture`-style cell: `[[w, m, sd], …]`, a list of
/// structs `{weight, mean, sd}`, or its JSON text.
fn cell(v: Option<&J>) -> Vec<Comp> {
    let v = match v {
        Some(J::String(s)) => serde_json::from_str::<J>(s).ok(),
        Some(v) => Some(v.clone()),
        None => None,
    };
    let Some(J::Array(a)) = v else {
        return Vec::new();
    };
    a.iter()
        .filter_map(|c| match c {
            J::Array(x) => Some((
                x.first()?.as_f64()?,
                x.get(1)?.as_f64()?,
                x.get(2)?.as_f64()?,
            )),
            J::Object(o) => Some((
                num(o, &["weight", "w"]).unwrap_or(1.0),
                num(o, &["mean", "mu"])?,
                num(o, &["sd", "sigma"])?,
            )),
            _ => None,
        })
        .collect()
}

/// A node's posterior and prior components from its beliefs rows.
fn components(rows: &[Row]) -> (Vec<Comp>, Vec<Comp>) {
    let (mut post, mut prior) = (Vec::new(), Vec::new());
    for r in rows {
        if let (Some(m), Some(sd)) = (num(r, &["mean"]), num(r, &["sd"])) {
            post.push((num(r, &["weight"]).unwrap_or(1.0), m, sd));
        }
        if let (Some(m), Some(sd)) = (num(r, &["prior_mean"]), num(r, &["prior_sd"])) {
            prior.push((num(r, &["prior_weight"]).unwrap_or(1.0), m, sd));
        }
        post.extend(cell(field(r, &["mixture"])));
        prior.extend(cell(field(r, &["prior_mixture"])));
    }
    (post, prior)
}

/// Do these rows describe a continuous belief (a mean, or a mixture)?
pub(crate) fn has_density(rows: &[Row]) -> bool {
    rows.iter()
        .any(|r| num(r, &["mean"]).is_some() || field(r, &["mixture"]).is_some())
}

fn valid(c: &Comp) -> bool {
    c.0 > 0.0 && c.0.is_finite() && c.1.is_finite() && c.2 > 0.0 && c.2.is_finite()
}

/// The components with their weights summing to 1 (invalid ones dropped).
fn normalized(cs: &[Comp]) -> Vec<Comp> {
    let cs: Vec<Comp> = cs.iter().copied().filter(valid).collect();
    let total: f64 = cs.iter().map(|c| c.0).sum();
    cs.into_iter()
        .map(|(w, m, sd)| (w / total, m, sd))
        .collect()
}

/// erf (Abramowitz & Stegun 7.1.26, |error| < 1.5e-7).
fn erf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs());
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-x * x).exp();
    if x >= 0.0 {
        y
    } else {
        -y
    }
}

fn cdf(mix: &[Comp], x: f64) -> f64 {
    mix.iter()
        .map(|(w, m, sd)| w * 0.5 * (1.0 + erf((x - m) / (sd * std::f64::consts::SQRT_2))))
        .sum()
}

/// The mixture's `p` quantile, by bisection between `lo` and `hi`.
fn quantile(mix: &[Comp], p: f64, lo: f64, hi: f64) -> f64 {
    let (mut a, mut b) = (lo, hi);
    for _ in 0..80 {
        let c = 0.5 * (a + b);
        if cdf(mix, c) < p {
            a = c;
        } else {
            b = c;
        }
    }
    0.5 * (a + b)
}

/// The evidence on a continuous node: its value and mode.
pub(crate) fn evidence(ev: &[Row]) -> Option<(f64, String)> {
    let e = ev.iter().find(|e| num(e, &["value"]).is_some())?;
    let mode = get(e, &["mode"])
        .map(|m| m.to_ascii_lowercase())
        .filter(|m| m == "do")
        .unwrap_or_else(|| "observe".into());
    Some((num(e, &["value"])?, mode))
}

/// The card of a continuous node, from its beliefs and evidence rows; `None`
/// without a valid component or an evidence value.
pub(crate) fn card(beliefs: &[Row], ev: &[Row]) -> Option<Map<String, J>> {
    let (post, prior) = components(beliefs);
    let (post, prior) = (normalized(&post), normalized(&prior));
    let value = evidence(ev);
    if post.is_empty() && value.is_none() {
        return None;
    }
    // the span: the posterior's ±4 sd and the value, the prior within reason
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for (_, m, sd) in &post {
        lo = lo.min(m - SPAN_SD * sd);
        hi = hi.max(m + SPAN_SD * sd);
    }
    if let Some((v, _)) = &value {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    let (plo, phi) = prior
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, m, sd)| {
            (a.min(m - 2.0 * sd), b.max(m + 2.0 * sd))
        });
    if !prior.is_empty() {
        if lo.is_finite() && hi > lo {
            let room = (hi - lo) * (PRIOR_SPAN - 1.0) / 2.0;
            lo = lo.min(plo.max(lo - room));
            hi = hi.max(phi.min(hi + room));
        } else {
            // only a value: the prior's span around it
            lo = lo.min(plo);
            hi = hi.max(phi);
        }
    }
    if hi.partial_cmp(&lo) != Some(std::cmp::Ordering::Greater) {
        // a value alone, nothing to scale it by
        let v = value.as_ref().map(|(v, _)| *v).unwrap_or(0.0);
        let pad = (v.abs() * 0.1).max(1.0);
        (lo, hi) = (v - pad, v + pad);
    }
    let mut d = Map::new();
    let comps = |cs: &[Comp]| J::Array(cs.iter().map(|(w, m, sd)| json!([w, m, sd])).collect());
    d.insert("mix".into(), comps(&post));
    if !prior.is_empty() {
        d.insert("prior".into(), comps(&prior));
    }
    d.insert("lo".into(), json!(lo));
    d.insert("hi".into(), json!(hi));
    if !post.is_empty() {
        let mean: f64 = post.iter().map(|(w, m, _)| w * m).sum();
        let (qlo, qhi) = (lo - 10.0 * (hi - lo), hi + 10.0 * (hi - lo));
        d.insert("mean".into(), json!(mean));
        d.insert(
            "q".into(),
            json!([
                quantile(&post, 0.05, qlo, qhi),
                quantile(&post, 0.95, qlo, qhi)
            ]),
        );
    }
    let mut card = Map::new();
    card.insert("kind".into(), J::String("continuous".into()));
    // a click can't pick a value: the producer sets the evidence
    card.insert("settable".into(), J::Bool(false));
    card.insert("density".into(), J::Object(d));
    if let Some((v, mode)) = value {
        card.insert("evidence".into(), json!({"value": v, "mode": mode}));
    }
    Some(card)
}

/// What the lint says about a continuous node's beliefs: components
/// without a positive sd or weight.
pub(crate) fn bad_components(beliefs: &[Row]) -> bool {
    let (post, prior) = components(beliefs);
    post.iter().chain(&prior).any(|c| !valid(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(v: J) -> Vec<Row> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_object().unwrap().clone())
            .collect()
    }

    #[test]
    fn a_normal_has_its_mean_and_90_percent_interval() {
        let c = card(
            &rows(json!([{"node": "x", "mean": 10, "sd": 2, "prior_mean": 8, "prior_sd": 6}])),
            &[],
        )
        .unwrap();
        let d = c["density"].as_object().unwrap();
        assert_eq!(d["mean"], json!(10.0));
        let q = d["q"].as_array().unwrap();
        assert!((q[0].as_f64().unwrap() - 6.710).abs() < 1e-3, "{q:?}");
        assert!((q[1].as_f64().unwrap() - 13.290).abs() < 1e-3);
        // the span: ±4 sd, widened toward the prior by at most 3×
        let (lo, hi) = (d["lo"].as_f64().unwrap(), d["hi"].as_f64().unwrap());
        assert!((2.0 - 16.0..2.0).contains(&lo) && hi == 20.0, "{lo} {hi}");
        assert_eq!(c["settable"], J::Bool(false));
    }

    #[test]
    fn a_mixture_from_rows_or_a_cell() {
        let a = card(
            &rows(json!([
                {"node": "x", "weight": 1, "mean": 0, "sd": 1},
                {"node": "x", "weight": 3, "mean": 6, "sd": 1}
            ])),
            &[],
        )
        .unwrap();
        let b = card(
            &rows(json!([{"node": "x", "mixture": "[[0.25, 0, 1], [0.75, 6, 1]]"}])),
            &[],
        )
        .unwrap();
        assert_eq!(a["density"]["mix"], b["density"]["mix"]);
        assert_eq!(a["density"]["mean"], json!(4.5));
        // the median-ish point sits in the heavier component
        let q = a["density"]["q"].as_array().unwrap();
        assert!(q[0].as_f64().unwrap() < 0.0 && q[1].as_f64().unwrap() > 6.0);
    }

    #[test]
    fn evidence_is_a_value() {
        let c = card(
            &rows(json!([{"node": "x", "mean": 10, "sd": 2}])),
            &rows(json!([{"node": "x", "value": 25, "mode": "do"}])),
        )
        .unwrap();
        assert_eq!(c["evidence"], json!({"value": 25.0, "mode": "do"}));
        assert_eq!(c["density"]["hi"], json!(25.0));
        // a value alone: a span around it
        let c = card(&[], &rows(json!([{"node": "x", "value": 4}]))).unwrap();
        assert_eq!(c["density"]["lo"], json!(3.0));
        assert!(c["density"].get("mean").is_none());
        // nothing: no card; a bad sd is the lint's
        assert!(card(&rows(json!([{"node": "x", "mean": 1, "sd": 0}])), &[]).is_none());
        assert!(bad_components(&rows(
            json!([{"node": "x", "mean": 1, "sd": 0}])
        )));
    }
}
