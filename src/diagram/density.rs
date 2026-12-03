//! A continuous node's belief in a Bayesian network (#1445): the `density`
//! of a node's `::BELIEF` JSON (the `bayes-net` plugin's Gaussian and
//! mixture nodes), drawn as a small density in its box — the posterior over
//! the prior, the 90 % interval darker under the curve, an observed or set
//! value marked, the mean and the interval as text.
//!
//! `{"kind": "continuous", "density": {"mix": [[w, mean, sd], …], "prior":
//! [[w, mean, sd], …], "lo", "hi", "mean", "q": [q05, q95]}, "evidence":
//! {"value", "mode"}}`: `lo..hi` is the span drawn; `mix` may be empty when
//! only the evidence value is known.

use crate::format::{format_number_l, Locale};
use crate::MetricFmt;
use ggplot_rs::graph::NodeDensity;
use serde_json::Value as J;

/// Points along the span a curve is drawn at.
const POINTS: usize = 49;

/// A vague prior's curve still this high against the posterior's peak, so
/// it reads as a flat line, not as nothing.
const PRIOR_FLOOR: f64 = 0.3;

#[derive(Clone, Debug, PartialEq)]
pub struct Density {
    /// The node's kind, for its card.
    pub kind: Option<String>,
    /// The posterior's components (weight, mean, sd).
    pub mix: Vec<(f64, f64, f64)>,
    /// The prior's components.
    pub prior: Vec<(f64, f64, f64)>,
    pub lo: f64,
    pub hi: f64,
    pub mean: Option<f64>,
    /// The 90 % interval.
    pub q: Option<(f64, f64)>,
    /// The evidence: the value, and `observe` or `do`.
    pub evidence: Option<(f64, String)>,
    /// The JSON the browser's card reads, as given.
    pub card: String,
    /// The line under the curve, in the locale ([`Density::localize`]).
    text: String,
}

fn components(v: Option<&J>) -> Vec<(f64, f64, f64)> {
    v.and_then(J::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| {
                    let c = c.as_array()?;
                    let (w, m, sd) = (
                        c.first()?.as_f64()?,
                        c.get(1)?.as_f64()?,
                        c.get(2)?.as_f64()?,
                    );
                    (w > 0.0 && m.is_finite() && sd > 0.0 && sd.is_finite()).then_some((w, m, sd))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The mixture's density at `x` (weights as given; the curves are scaled
/// to their peak, so they need not sum to 1).
fn pdf(mix: &[(f64, f64, f64)], x: f64) -> f64 {
    mix.iter()
        .map(|(w, m, sd)| w / sd * (-0.5 * ((x - m) / sd).powi(2)).exp())
        .sum()
}

impl Density {
    pub fn parse(s: &str) -> Option<Density> {
        let v: J = serde_json::from_str(s).ok()?;
        let d = v.get("density")?.as_object()?;
        let (lo, hi) = (d.get("lo")?.as_f64()?, d.get("hi")?.as_f64()?);
        if !(lo.is_finite() && hi.is_finite() && hi > lo) {
            return None;
        }
        let num = |k: &str| d.get(k).and_then(J::as_f64).filter(|f| f.is_finite());
        let q = d
            .get("q")
            .and_then(J::as_array)
            .and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?)))
            .filter(|(a, b)| a.is_finite() && b.is_finite() && b >= a);
        let evidence = v.get("evidence").and_then(J::as_object).and_then(|e| {
            let value = e.get("value")?.as_f64().filter(|f| f.is_finite())?;
            let mode = e
                .get("mode")
                .and_then(J::as_str)
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| "observe".into());
            Some((value, mode))
        });
        let mix = components(d.get("mix"));
        if mix.is_empty() && evidence.is_none() {
            return None;
        }
        let mut out = Density {
            kind: v.get("kind").and_then(J::as_str).map(str::to_string),
            mix,
            prior: components(d.get("prior")),
            lo,
            hi,
            mean: num("mean"),
            q,
            evidence,
            card: v.to_string(),
            text: String::new(),
        };
        out.localize(&Locale::default());
        Some(out)
    }

    /// Is the node set by an intervention (`do`)?
    pub fn intervened(&self) -> bool {
        self.evidence.as_ref().is_some_and(|(_, m)| m == "do")
    }

    /// Write the text line in `locale`: the mean and the interval, or the
    /// evidence value (`= 12.5`); the mean and interval rounded to what the
    /// interval's width shows.
    pub fn localize(&mut self, locale: &Locale) {
        let width = self
            .q
            .map(|(a, b)| b - a)
            .filter(|w| *w > 0.0)
            .unwrap_or(self.hi - self.lo);
        let dec = (1.0 - width.log10().floor()).clamp(0.0, 4.0) as i32;
        let f = |v: f64| {
            let k = 10f64.powi(dec);
            format_number_l((v * k).round() / k, MetricFmt::Plain, locale)
        };
        self.text = match (&self.evidence, self.mean) {
            // the value as given (the locale's two decimals at most)
            (Some((v, _)), _) => format!("= {}", format_number_l(*v, MetricFmt::Plain, locale)),
            (None, Some(m)) => match self.q {
                Some((a, b)) => format!("{} ({}–{})", f(m), f(a), f(b)),
                None => f(m),
            },
            (None, None) => String::new(),
        };
    }

    /// The text line under the curve.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// A fraction of the span.
    fn at(&self, x: f64) -> f64 {
        (x - self.lo) / (self.hi - self.lo)
    }

    /// What ggplot-rs draws: the posterior and the prior on one scale (the
    /// prior at least [`PRIOR_FLOOR`] high), the interval, the marked value.
    pub fn draw(&self) -> NodeDensity {
        let xs: Vec<f64> = (0..POINTS)
            .map(|i| self.lo + (self.hi - self.lo) * i as f64 / (POINTS - 1) as f64)
            .collect();
        let post: Vec<f64> = xs.iter().map(|&x| pdf(&self.mix, x)).collect();
        let prior: Vec<f64> = xs.iter().map(|&x| pdf(&self.prior, x)).collect();
        let peak = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
        let top = peak(&post).max(peak(&prior));
        let scale = |v: &[f64]| -> Vec<f64> { v.iter().map(|h| h / top).collect() };
        let mut prior_h = (top > 0.0 && !self.prior.is_empty()).then(|| scale(&prior));
        if let Some(h) = prior_h.as_mut() {
            let p = peak(h);
            if p > 0.0 && p < PRIOR_FLOOR {
                h.iter_mut().for_each(|v| *v *= PRIOR_FLOOR / p);
            }
        }
        NodeDensity {
            heights: if top > 0.0 && !self.mix.is_empty() {
                scale(&post)
            } else {
                vec![0.0; POINTS]
            },
            prior: prior_h,
            band: self.q.map(|(a, b)| (self.at(a), self.at(b))),
            marker: self.evidence.as_ref().map(|(v, _)| self.at(*v)),
            text: self.text.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = r#"{"kind": "continuous", "density": {"mix": [[1, 10, 2]], "prior": [[1, 8, 6]], "lo": 2, "hi": 18, "mean": 10, "q": [6.71, 13.29]}}"#;

    #[test]
    fn reads_a_gaussian_and_draws_it_on_one_scale() {
        let d = Density::parse(CARD).unwrap();
        assert_eq!(d.mix, vec![(1.0, 10.0, 2.0)]);
        assert_eq!(d.text(), "10 (6.7–13.3)");
        let n = d.draw();
        assert_eq!(n.heights.len(), POINTS);
        // the peak at the mean (the middle point), 1
        assert!((n.heights[POINTS / 2] - 1.0).abs() < 1e-9);
        let prior = n.prior.unwrap();
        assert!(prior.iter().all(|h| *h <= 1.0) && prior.iter().any(|h| *h >= PRIOR_FLOOR - 1e-9));
        let (a, b) = n.band.unwrap();
        assert!((a - 0.294375).abs() < 1e-6 && (b - 0.705625).abs() < 1e-6);
        assert!(n.marker.is_none());
    }

    #[test]
    fn a_mixture_has_two_peaks() {
        let d = Density::parse(
            r#"{"density": {"mix": [[0.5, 0, 1], [0.5, 6, 1]], "lo": -4, "hi": 10, "mean": 3, "q": [-1.2, 7.2]}}"#,
        )
        .unwrap();
        let h = d.draw().heights;
        let peaks = (1..h.len() - 1)
            .filter(|&i| h[i] > h[i - 1] && h[i] >= h[i + 1])
            .count();
        assert_eq!(peaks, 2);
    }

    #[test]
    fn evidence_marks_the_value_in_the_locale() {
        let mut d = Density::parse(
            r#"{"density": {"mix": [], "lo": 0, "hi": 20}, "evidence": {"value": 12.5, "mode": "do"}}"#,
        )
        .unwrap();
        assert!(d.intervened());
        d.localize(&Locale::from_tag("de-DE").unwrap());
        assert_eq!(d.text(), "= 12,5");
        let n = d.draw();
        assert_eq!(n.marker, Some(0.625));
        assert!(n.heights.iter().all(|h| *h == 0.0));
        // neither components nor evidence, or no span: no density
        assert!(Density::parse(r#"{"density": {"mix": [], "lo": 0, "hi": 1}}"#).is_none());
        assert!(Density::parse(r#"{"density": {"mix": [[1, 0, 1]], "lo": 1, "hi": 1}}"#).is_none());
    }
}
