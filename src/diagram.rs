//! `::DIAGRAM` — a data-driven node/edge diagram (process, pipeline, lineage;
//! design: `docs/plans/plan-diagram.md`).
//!
//! **One row per node.** The `::DIAGRAM` column is the node id; `::LABEL` the
//! box text; a KPI format (`::METRIC`/`::MONEY`/`::PERCENT`/`::COMPACT`) a
//! value line; `::BADGE` a status pill; `::THRESHOLDS` colours a node by its
//! value; `::CATEGORY` gives nodes a palette accent. Edges come from
//! `::UPSTREAM` (an id or a list of ids feeding the row's node) and/or
//! `::EDGES` (a list of structs `{from, to [, value, label, style]}`, usually a
//! scalar subquery — `source`/`target` are accepted for `from`/`to`).
//! `::DIRECTION` picks `'LR'` (default) or `'TB'`; `::EDGE_ROUTING`
//! `'orthogonal'` runs the edges at right angles (`routing`).
//!
//! The layout and the drawing are ggplot-rs's (`graph_layout::layered`,
//! `graph::draw`; #1153): a deterministic layered (Sugiyama) layout, ties
//! broken by row order, then node boxes and edges as `<rect>` / `<polyline>`
//! marks with a `<title>` — the mark contract the browser's hover, selection
//! and accessibility layers read. This module prepares the data (roles →
//! nodes and edges, lints) and decides what each mark says and its colour.

use crate::format::{escape_xml as esc, format_number_l, Locale};
use crate::theme::hex;
use crate::thresholds::{Rules, Status};
use crate::{key_text, svg_open, with_root_attr, Column, MetricFmt, Place, RenderOptions, Role};
use ggplot_rs::prelude::{Aes, GGPlot, GeomRect, GeomText, Value};
use serde_json::Value as J;

mod density;
mod policy;
mod routing;
pub use density::Density;

/// At most this many nodes are drawn (the first ones in row order).
pub const MAX_NODES: usize = 150;
/// At most this many edges are drawn.
pub const MAX_EDGES: usize = 300;
/// The `::DIRECTION` values.
pub const DIRECTIONS: &[&str] = &["LR", "TB"];
/// The edge `style` values of `::EDGES`.
pub const EDGE_STYLES: &[&str] = &[
    "solid",
    "dashed",
    "flow",
    "flow-dots",
    "flow-volume",
    "flow-dots-volume",
    "dotted",
];

/// Layout direction: layers run left to right or top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    LR,
    TB,
}

impl Dir {
    fn as_str(self) -> &'static str {
        match self {
            Dir::LR => "LR",
            Dir::TB => "TB",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeStyle {
    Solid,
    Dashed,
    /// Moving dashes in the browser (`class="dp-flow"`), still dashes in
    /// static output; `true` = faster the more the edge carries
    /// (`'flow-volume'`).
    Flow(bool),
    /// Moving dots (`'flow-dots'`): dots travelling along the edge, still
    /// dots in static output; `true` = speed by volume (`'flow-dots-volume'`).
    Dots(bool),
    /// Still round dots (`'dotted'`, #1279): an influence diagram's
    /// information arc.
    Dotted,
}

impl EdgeStyle {
    /// A style word (`solid`, `dashed`, `flow`, `flow-dots`, and the
    /// speed-by-volume `flow-volume`, `flow-dots-volume`); `None` for an
    /// unknown one.
    fn parse(s: &str) -> Option<EdgeStyle> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "" | "solid" => EdgeStyle::Solid,
            "dashed" => EdgeStyle::Dashed,
            "flow" => EdgeStyle::Flow(false),
            "flow-volume" => EdgeStyle::Flow(true),
            "flow-dots" | "dots" => EdgeStyle::Dots(false),
            "flow-dots-volume" | "dots-volume" => EdgeStyle::Dots(true),
            "dotted" => EdgeStyle::Dotted,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub value: Option<f64>,
    /// The value as the box shows it (the column's KPI format, the locale).
    pub fvalue: Option<String>,
    pub badge: Option<String>,
    pub status: Option<Status>,
    /// Palette slot of the node's `::CATEGORY` (first-appearance order).
    pub category: Option<usize>,
    /// The node's `::STORY` caption: a story step that lights it up.
    pub story: Option<String>,
    /// A sentence for the node's tooltip (`::TOOLTIP`, #1166).
    pub note: Option<String>,
    /// The node's swimlane (`::LANE`), an index into [`Diagram::lanes`].
    pub lane: Option<usize>,
    /// A pinned layer (`::XAXIS`) and, with `::YAXIS`, a pinned position.
    pub pin: (Option<f64>, Option<f64>),
    /// A mini trend in the box (`list(v)::SPARKLINE`).
    pub spark: Vec<f64>,
    /// The node's belief (`::BELIEF`, #1166): a value range and per
    /// iteration (iteration, mean, sd).
    pub belief: Option<Belief>,
    /// The node's mark (`::SHAPE`, #1151); `None` is a box.
    pub shape: Option<ggplot_rs::graph::NodeShape>,
    /// A discrete node's states (`::BELIEF` with `states`, #1275): a
    /// Bayesian network's node, its belief per state as bars in the box.
    pub states: Option<States>,
    /// A continuous node's belief (`::BELIEF` with `density`, #1445): a
    /// Bayesian network's Gaussian or mixture node, a density in its box.
    pub density: Option<Density>,
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub value: Option<f64>,
    pub fvalue: Option<String>,
    pub label: Option<String>,
    pub style: EdgeStyle,
    /// The edge's health (`::EDGES` `status`): warn / bad colour the edge.
    pub status: Option<Status>,
    /// The label names a variable (`::EDGES` `math`, #1172: Forney style,
    /// the edge is the variable): set as mathematics.
    pub math: bool,
    /// What its tooltip says after its name (`::EDGES` `tip`, #1275), in
    /// place of its label or value: a label on hover only.
    pub tip: Option<String>,
    /// Its line width in px (`::EDGES` `width`, #1275), in place of the
    /// width by value.
    pub width: Option<f64>,
    /// Undirected (`::EDGES` `undirected`, #1282): no arrowhead — an arc
    /// whose direction the data can't tell.
    pub undirected: bool,
    /// Cut (`::EDGES` `cut`, #1276): its child is set by an intervention,
    /// so the parent no longer acts on it — drawn grey with a break mark.
    pub cut: bool,
    /// Its colour, blocked mark and legend entry (#1278).
    pub marks: EdgeMarks,
}

/// An edge's colour, blocked mark and legend entry (`::EDGES` `color`,
/// `blocked`, `key`, #1278): a causal diagram's back-door paths, a
/// structure diff's matching / extra / missing / reversed arcs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EdgeMarks {
    /// `color`: a status word (`good`, `warn`, `bad`, `neutral`), `accent`
    /// (the palette's first colour), a palette slot (a number) or
    /// `#rrggbb`.
    pub color: Option<EdgeColor>,
    /// `blocked`: a bar across the edge (a path through it is closed).
    pub blocked: bool,
    /// `key`: the edge's entry in the legend under the graph (its colour
    /// and line, then this text).
    pub key: Option<String>,
}

/// An `::EDGES` item's `color`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EdgeColor {
    Level(crate::thresholds::LevelColor),
    /// A palette slot (`accent` is 0).
    Slot(usize),
}

impl EdgeColor {
    fn parse(v: &J) -> Option<EdgeColor> {
        match v {
            J::Number(n) => n.as_u64().map(|k| EdgeColor::Slot(k as usize)),
            J::String(s) => {
                let s = s.trim();
                if s.eq_ignore_ascii_case("accent") || s.eq_ignore_ascii_case("brand") {
                    return Some(EdgeColor::Slot(0));
                }
                if let Ok(k) = s.parse::<usize>() {
                    return Some(EdgeColor::Slot(k));
                }
                // a status word or #rrggbb, as in a ::COLORS level map
                (!s.contains([':', ';', ',']))
                    .then(|| crate::thresholds::parse_level_colors(&format!("c:{s}")).ok())
                    .flatten()
                    .and_then(|v| v.first().map(|(_, c)| EdgeColor::Level(*c)))
            }
            _ => None,
        }
    }

    fn rgb(self, t: &crate::theme::ResolvedTheme) -> crate::theme::Rgb {
        match self {
            EdgeColor::Level(crate::thresholds::LevelColor::Status(Status::Neutral)) => {
                t.colors.muted
            }
            EdgeColor::Level(l) => l.rgb(t),
            EdgeColor::Slot(k) => t.color(k),
        }
    }
}

/// Something the author should know (`dashboard --check`: `diagram/*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub code: &'static str,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Diagram {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub dir: Dir,
    /// `'orthogonal'::EDGE_ROUTING`: edges run horizontally and vertically.
    pub orthogonal: bool,
    /// Swimlane names (`::LANE`), in first-appearance order.
    pub lanes: Vec<String>,
    /// Every node has `::XAXIS` and `::YAXIS`: drawn where it is placed.
    pub explicit: bool,
    /// The `::ANIMATE` mode, when it is one the browser plays.
    pub animate: Option<String>,
    /// `'tween'::TRANSITION`: a re-run changes widths, colours and values in place.
    pub tween: bool,
    /// Nodes / edges in the data before the [`MAX_NODES`] / [`MAX_EDGES`] cut.
    pub total_nodes: usize,
    pub total_edges: usize,
    pub problems: Vec<Problem>,
    /// A `::COLORS` level map's colour per `::CATEGORY` slot (#699:
    /// `'supplier:#2a9d8f; stock:good'`) — a type keeps its colour however
    /// the rows (or an edit) order the types; `None` = the theme palette.
    pub category_colors: Vec<Option<crate::thresholds::LevelColor>>,
    /// Story steps along edges (`::EDGES` `steps`, #1152), in step order: a
    /// message passed along an edge, lit with its direction.
    pub messages: Vec<Message>,
    /// What the edge legend ends with (`::EDGES` `caption`, #1278: a
    /// structure diff's distance).
    pub edge_caption: Option<String>,
}

/// A node's belief over the iterations (#1166).
#[derive(Clone, Debug)]
pub struct Belief {
    pub lo: f64,
    pub hi: f64,
    /// (iteration, mean, sd), in iteration order.
    pub its: Vec<(f64, f64, f64)>,
    /// The prior's (mean, sd) (#1172).
    pub prior: Option<(f64, f64)>,
    /// How many observations reach the node (#1172).
    pub obs: usize,
    /// Each observation's influence on the node, 0..=1 against the largest
    /// (#1172): the browser widens its edge while the node is hovered.
    pub infl: Option<String>,
}

impl Belief {
    fn parse(s: &str) -> Option<Belief> {
        let v: J = serde_json::from_str(s).ok()?;
        let (lo, hi) = (v.get("lo")?.as_f64()?, v.get("hi")?.as_f64()?);
        let its: Vec<(f64, f64, f64)> = v
            .get("its")?
            .as_array()?
            .iter()
            .filter_map(|t| {
                let a = t.as_array()?;
                Some((
                    a.first()?.as_f64()?,
                    a.get(1)?.as_f64()?,
                    a.get(2)?.as_f64()?,
                ))
            })
            .filter(|t| t.2 > 0.0 && t.1.is_finite())
            .collect();
        let prior = v
            .get("prior")
            .and_then(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?)))
            .filter(|p| p.0.is_finite() && p.1 > 0.0);
        let obs = v.get("n").and_then(J::as_u64).unwrap_or(0) as usize;
        let infl = v
            .get("infl")
            .filter(|i| i.is_object())
            .map(|i| i.to_string());
        (hi > lo && !its.is_empty()).then_some(Belief {
            lo,
            hi,
            its,
            prior,
            obs,
            infl,
        })
    }
    /// The sharpest sd, prior included: every curve's peak against it.
    fn min_sd(&self) -> f64 {
        self.its
            .iter()
            .map(|t| t.2)
            .chain(self.prior.map(|p| p.1))
            .fold(f64::INFINITY, f64::min)
    }
    fn curve(&self, m: f64, sd: f64, peak: f64) -> Vec<f64> {
        (0..25)
            .map(|i| {
                let x = self.lo + (self.hi - self.lo) * i as f64 / 24.0;
                peak * (-0.5 * ((x - m) / sd).powi(2)).exp()
            })
            .collect()
    }
    /// The prior's curve on the same scale, its peak at least 0.3 (a vague
    /// prior still reads as a flat line, not as nothing).
    pub fn prior_heights(&self) -> Option<Vec<f64>> {
        let (m, sd) = self.prior?;
        Some(self.curve(m, sd, (self.min_sd() / sd).max(0.3)))
    }
    /// The curve of iteration `k` (a normal density over `lo..hi`), 0..=1
    /// against the sharpest curve's peak, at 25 points.
    pub fn heights(&self, k: usize) -> Vec<f64> {
        let (_, m, sd) = self.its[k.min(self.its.len() - 1)];
        self.curve(m, sd, self.min_sd() / sd)
    }
}

/// A discrete node's belief (#1275, a Bayesian network): `::BELIEF` JSON
/// `{kind, states: [{state, p, prior, lo, hi, was}], evidence: {state, mode,
/// likelihood}, cpt: {parents, states, rows: [{parents, p}]}}`. Only
/// `states` (with a `state` each) is needed; `was` (#1276) is the belief
/// before the evidence last changed.
#[derive(Clone, Debug)]
pub struct States {
    /// The node's kind (`chance`, `observed`, `latent`, `decision`,
    /// `utility`, `deterministic`), for its card.
    pub kind: Option<String>,
    /// (state, belief, prior, lo, hi), in the given order.
    pub rows: Vec<StateRow>,
    /// The evidence on the node: the state (hard), and the mode
    /// (`observe`, `do`, `soft` for a likelihood).
    pub evidence: Option<(Option<String>, String)>,
    /// The JSON the browser's card reads (states, evidence, the CPT), as given.
    pub card: String,
    /// A decision's policy (#1279), drawn as a table in its box.
    pub policy: Option<policy::Policy>,
    /// Its part in a causal diagram (#1278): `treatment`, `outcome`,
    /// `adjust` (in the adjustment set: ringed) or `mediator` (a
    /// front-door mediator) — X, Y and M in its badge.
    pub causal: Option<String>,
    /// Its world in a twin network (#1278): `factual`, `counterfactual`
    /// or `shared`.
    pub world: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateRow {
    pub state: String,
    pub p: Option<f64>,
    pub prior: Option<f64>,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    /// The belief before the evidence last changed (#1276): its change is
    /// drawn after the bar.
    pub was: Option<f64>,
}

impl States {
    fn parse(s: &str) -> Option<States> {
        let v: J = serde_json::from_str(s).ok()?;
        let o = v.as_object()?;
        let fnum = |o: &serde_json::Map<String, J>, k: &[&str]| {
            field(o, k)
                .and_then(|v| match v {
                    J::Number(n) => n.as_f64(),
                    J::String(s) => s.trim().parse().ok(),
                    _ => None,
                })
                .filter(|f: &f64| f.is_finite())
        };
        let rows: Vec<StateRow> = field(o, &["states"])?
            .as_array()?
            .iter()
            .filter_map(|r| {
                let r = r.as_object()?;
                Some(StateRow {
                    state: field(r, &["state", "name"]).and_then(json_id)?,
                    p: fnum(r, &["p", "probability"]),
                    prior: fnum(r, &["prior"]),
                    lo: fnum(r, &["lo"]),
                    hi: fnum(r, &["hi"]),
                    was: fnum(r, &["was", "previous"]),
                })
            })
            .collect();
        if rows.is_empty() {
            return None;
        }
        let evidence = field(o, &["evidence"]).and_then(J::as_object).map(|e| {
            let state = field(e, &["state"]).and_then(json_id);
            let mode = field(e, &["mode"])
                .and_then(json_id)
                .map(|m| m.to_ascii_lowercase())
                .unwrap_or_else(|| if state.is_some() { "observe" } else { "soft" }.into());
            (state, mode)
        });
        Some(States {
            kind: field(o, &["kind"]).and_then(json_id),
            rows,
            evidence,
            card: v.to_string(),
            policy: field(o, &["policy"]).and_then(policy::Policy::parse),
            causal: field(o, &["causal"])
                .and_then(json_id)
                .map(|c| c.to_ascii_lowercase()),
            world: field(o, &["world"])
                .and_then(json_id)
                .map(|c| c.to_ascii_lowercase()),
        })
    }

    /// The observed state (hard evidence, observed or set).
    pub fn observed(&self) -> Option<&str> {
        self.evidence.as_ref().and_then(|e| e.0.as_deref())
    }

    /// Set by an intervention (`do`, #1276).
    pub fn intervened(&self) -> bool {
        self.evidence.as_ref().is_some_and(|e| e.1 == "do")
    }

    /// Whether any state has a belief from before the last change.
    fn has_was(&self) -> bool {
        self.rows.iter().any(|r| r.was.is_some())
    }

    /// How far the belief moved since the last change (#1276): the
    /// Jensen–Shannon distance, 0..=1; `None` without every `was`.
    pub fn moved(&self) -> Option<f64> {
        let was: Option<Vec<f64>> = self.rows.iter().map(|r| r.was).collect();
        let now: Vec<f64> = self.rows.iter().map(|r| r.p.unwrap_or(0.0)).collect();
        Some(ggplot_rs::graph::js_distance(&now, &was?))
    }

    /// The most likely state and its belief.
    fn top(&self) -> Option<(&str, f64)> {
        self.rows
            .iter()
            .filter_map(|r| Some((r.state.as_str(), r.p?)))
            .fold(None, |best: Option<(&str, f64)>, (s, p)| match best {
                Some((_, b)) if b >= p => best,
                _ => Some((s, p)),
            })
    }
}

/// A probability as a state row shows it: whole percent, `<1%` / `>99%`
/// near the ends.
pub fn percent(p: f64) -> String {
    let p = p.clamp(0.0, 1.0);
    if p > 0.0 && p < 0.005 {
        "<1%".into()
    } else if p < 1.0 && p > 0.995 {
        ">99%".into()
    } else {
        format!("{:.0}%", p * 100.0)
    }
}

/// One edge story step: the edge (index into [`Diagram::edges`]), whether
/// it runs against the edge's drawn direction, and its caption.
#[derive(Clone, Debug)]
pub struct Message {
    pub edge: usize,
    pub back: bool,
    pub text: String,
    /// The iteration the step belongs to (a factor graph's schedule).
    pub iteration: Option<f64>,
}

/// At most this many edge steps (a long schedule is cut).
pub const MAX_MESSAGES: usize = 500;

impl Diagram {
    /// A factor graph (#1151): some node has a factor graph's `::SHAPE`
    /// (anything but a box, a rect, a diamond or a double box) — lanes
    /// become straight bands, edges undirected with their label at the
    /// factor.
    pub fn factor_graph(&self) -> bool {
        self.nodes.iter().any(|n| {
            n.shape
                .is_some_and(|s| !s.boxed() && s != ggplot_rs::graph::NodeShape::Diamond)
        })
    }

    /// A Bayesian network (#1275): some node has states (`::BELIEF` with
    /// `states`), and it is not a factor graph.
    pub fn bayes_net(&self) -> bool {
        !self.factor_graph()
            && self
                .nodes
                .iter()
                .any(|n| n.states.is_some() || n.density.is_some())
    }
}

/// A `::SHAPE` value as a mark: a shape name or a factor graph's node kind.
fn shape_of(s: &str) -> Option<ggplot_rs::graph::NodeShape> {
    use ggplot_rs::graph::NodeShape as S;
    Some(
        match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            // #1275: a Bayesian network's (influence diagram's) kinds
            "box" | "chance" | "latent" => S::Box,
            "rect" | "rectangle" | "decision" => S::Rect,
            "diamond" | "utility" => S::Diamond,
            "double-box" | "double" => S::DoubleBox,
            // #1166: a factor graph's factor is a compact glyph square
            "factor" | "glyph" => S::Glyph,
            "circle" | "variable" | "random" => S::Circle,
            "filled-circle" => S::FilledCircle,
            // #1172: an observation in Forney style, a terminal square at the
            // end of its edge, labelled beside it
            "terminal" | "data" | "observed" => S::Terminal,
            "square" | "equality" | "=" => S::Square,
            "filled-square" | "delta" | "deterministic" => S::FilledSquare,
            // #1152: a collapsed run of slices (`⋯ n more`)
            "text" | "constant" | "more" => S::Text,
            _ => return None,
        },
    )
}

/// A cell as an id: text, or a number written without a trailing `.0`.
/// Text as an SVG may carry it: trimmed, without the control characters XML
/// forbids (a stray NUL in a name would break the whole document).
fn clean(s: &str) -> String {
    s.trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r'))
        .collect()
}

fn id_of(v: &Value) -> Option<String> {
    key_text(v).map(|s| clean(&s)).filter(|s| !s.is_empty())
}

fn json_id(v: &J) -> Option<String> {
    match v {
        J::String(s) => Some(clean(s)).filter(|s| !s.is_empty()),
        J::Number(n) => n.as_f64().map(|f| f.to_string()),
        J::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Str(s) => s.trim().parse::<f64>().ok(),
        v => v.as_f64(),
    }
    .filter(|f| f.is_finite())
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::Na => None,
        Value::Str(s) => Some(clean(s)),
        v => key_text(v).map(|s| clean(&s)),
    }
    .filter(|s| !s.is_empty())
}

/// The ids of an `::UPSTREAM` cell: a JSON list (how a LIST column arrives),
/// DuckDB's list text `[a, b]`, or one id.
fn upstream_ids(v: &Value) -> Vec<String> {
    let Value::Str(s) = v else {
        return id_of(v).into_iter().collect();
    };
    let t = s.trim();
    if t.starts_with('[') {
        if let Ok(J::Array(a)) = serde_json::from_str::<J>(t) {
            return a.iter().filter_map(json_id).collect();
        }
        return t
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|p| clean(p.trim().trim_matches(|c| c == '\'' || c == '"')))
            .filter(|p| !p.is_empty())
            .collect();
    }
    Some(clean(t))
        .filter(|t| !t.is_empty())
        .into_iter()
        .collect()
}

/// A struct field by any of `names` (case-insensitive).
fn field<'a>(o: &'a serde_json::Map<String, J>, names: &[&str]) -> Option<&'a J> {
    o.iter()
        .find(|(k, _)| names.iter().any(|n| k.eq_ignore_ascii_case(n)))
        .map(|(_, v)| v)
        .filter(|v| !v.is_null())
}

impl Diagram {
    /// The diagram of a panel's columns, `None` without a `::DIAGRAM` column.
    pub fn from_columns<'a>(cols: &'a [Column], locale: &Locale) -> Option<Diagram> {
        let idc = cols.iter().find(|c| c.role == Role::Diagram)?;
        let col = |r: Role| cols.iter().find(|c| c.role == r);
        let label = col(Role::Label);
        let metric = cols.iter().find_map(|c| match c.role {
            Role::Metric(f) => Some((c, f)),
            _ => None,
        });
        let badge = col(Role::Badge);
        // #699: a check's status on the node wins over its thresholds / badge
        let check = col(Role::DiagramCheck);
        let category = col(Role::Category);
        let upstream = col(Role::Upstream);
        let edges_col = col(Role::Edges);
        let story = col(Role::Story);
        let note = col(Role::Tooltip);
        let line_style = col(Role::LineStyle);
        let lane_col = col(Role::Lane);
        let shape_col = col(Role::Shape);
        let belief_col = col(Role::Belief);
        let mut bad_shapes: Vec<String> = Vec::new();
        let (xcol, ycol) = (col(Role::X), col(Role::Y));
        let spark_col = col(Role::Value(crate::Kind::Sparkline));
        let first_text = |r: Role| col(r).and_then(|c| c.values.iter().find_map(text));
        let mut problems = Vec::new();
        let mut problem = |code, message: String| problems.push(Problem { code, message });

        let dir = match first_text(Role::Direction) {
            None => Dir::LR,
            Some(d) => match d.to_ascii_uppercase().as_str() {
                "LR" => Dir::LR,
                "TB" => Dir::TB,
                _ => {
                    problem(
                        "diagram/bad-direction",
                        format!("::DIRECTION `{d}` is not 'LR' or 'TB' — drawn left to right"),
                    );
                    Dir::LR
                }
            },
        };
        let orthogonal = match first_text(Role::EdgeRouting) {
            None => false,
            Some(r) => match r.to_ascii_lowercase().as_str() {
                "straight" => false,
                "orthogonal" => true,
                _ => {
                    problem(
                        "diagram/bad-routing",
                        format!("::EDGE_ROUTING `{r}` is not 'straight' or 'orthogonal' — drawn straight"),
                    );
                    false
                }
            },
        };
        let rules = match first_text(Role::Thresholds).map(|s| Rules::parse(&s)) {
            Some(Ok(r)) => Some(r),
            _ => None, // a malformed rule set is reported by the thresholds lint
        };
        let fmt = metric.map(|(_, f)| f).unwrap_or(MetricFmt::Plain);

        // Nodes, first row wins; rows are kept for their ::UPSTREAM.
        let mut nodes: Vec<Node> = Vec::new();
        let mut rows: Vec<usize> = Vec::new(); // node → its row
        let mut cats: Vec<String> = Vec::new();
        let mut lanes: Vec<String> = Vec::new();
        let mut bad_pins = 0usize;
        let (mut nulls, mut dups) = (0usize, Vec::new());
        for (i, v) in idc.values.iter().enumerate() {
            let Some(id) = id_of(v) else {
                nulls += 1;
                continue;
            };
            if nodes.iter().any(|n| n.id == id) {
                if !dups.contains(&id) {
                    dups.push(id);
                }
                continue;
            }
            let cell = |c: Option<&'a Column>| c.and_then(|c| c.values.get(i));
            let value = metric.and_then(|(c, _)| c.values.get(i)).and_then(num);
            let badge = cell(badge).and_then(text);
            let status = cell(check)
                .and_then(text)
                .and_then(|w| badge_status(&w))
                .or_else(|| value.and_then(|v| rules.as_ref().and_then(|r| r.status(v))))
                .or_else(|| badge.as_deref().and_then(badge_status));
            let category = cell(category).and_then(text).map(|k| {
                cats.iter().position(|c| *c == k).unwrap_or_else(|| {
                    cats.push(k);
                    cats.len() - 1
                })
            });
            nodes.push(Node {
                label: cell(label).and_then(text).unwrap_or_else(|| id.clone()),
                id,
                fvalue: value.map(|v| format_number_l(v, fmt, locale)),
                value,
                badge,
                status,
                category,
                story: cell(story).and_then(text),
                note: cell(note).and_then(text),
                lane: cell(lane_col).and_then(text).map(|k| {
                    lanes.iter().position(|c| *c == k).unwrap_or_else(|| {
                        lanes.push(k);
                        lanes.len() - 1
                    })
                }),
                pin: {
                    let mut pin = |c: Option<&'a Column>| match cell(c) {
                        None | Some(Value::Na) => None,
                        Some(v) => num(v).or_else(|| {
                            bad_pins += 1;
                            None
                        }),
                    };
                    (pin(xcol), pin(ycol))
                },
                belief: cell(belief_col)
                    .and_then(text)
                    .and_then(|b| Belief::parse(&b)),
                states: cell(belief_col)
                    .and_then(text)
                    .and_then(|b| States::parse(&b))
                    .map(|mut st| {
                        // #1279: a policy's numbers in the locale
                        if let Some(p) = st.policy.as_mut() {
                            p.localize(locale);
                        }
                        st
                    }),
                density: cell(belief_col)
                    .and_then(text)
                    .and_then(|b| Density::parse(&b))
                    .map(|mut d| {
                        d.localize(locale);
                        d
                    }),
                shape: cell(shape_col).and_then(text).and_then(|s| {
                    let shape = shape_of(&s);
                    if shape.is_none() && !bad_shapes.contains(&s) {
                        bad_shapes.push(s);
                    }
                    shape
                }),
                spark: cell(spark_col)
                    .map(crate::kpi::spark_values)
                    .unwrap_or_default(),
            });
            rows.push(i);
        }
        if nulls > 0 {
            problem(
                "diagram/null-id",
                format!("{nulls} row(s) with a NULL ::DIAGRAM id are not drawn"),
            );
        }
        if !dups.is_empty() {
            problem(
                "diagram/duplicate-node",
                format!(
                    "node id(s) {} appear more than once — the first row is drawn",
                    quoted(&dups)
                ),
            );
        }
        if !bad_shapes.is_empty() {
            problem(
                "diagram/bad-shape",
                format!(
                    "::SHAPE {} is not box, rect, diamond, double-box, circle, filled-circle, square, filled-square, terminal, text, a factor graph kind or a Bayesian network kind — drawn as a box",
                    quoted(&bad_shapes)
                ),
            );
        }
        if bad_pins > 0 {
            problem(
                "diagram/bad-pin",
                format!("{bad_pins} ::XAXIS / ::YAXIS value(s) are not numbers — those nodes are placed by the layout"),
            );
        }
        // every node pinned in x and y: drawn where placed; some: x pins a layer
        let pinned_xy = nodes
            .iter()
            .filter(|n| n.pin.0.is_some() && n.pin.1.is_some())
            .count();
        let explicit = !nodes.is_empty() && pinned_xy == nodes.len();
        if pinned_xy > 0 && !explicit {
            problem(
                "diagram/partial-pins",
                format!(
                    "{pinned_xy} of {} nodes have ::XAXIS and ::YAXIS — exact positions need both on every node; ::XAXIS only pins a node's stage",
                    nodes.len()
                ),
            );
        }
        let total_nodes = nodes.len();
        if total_nodes > MAX_NODES {
            nodes.truncate(MAX_NODES);
            rows.truncate(MAX_NODES);
        }
        let index = |id: &str, nodes: &[Node]| nodes.iter().position(|n| n.id == id);

        // Edges: (from id, to id, value, label, style), merged by (from, to).
        let mut raw: Vec<RawEdge> = Vec::new();
        let mut bad_styles: Vec<String> = Vec::new();
        let mut edge_caption: Option<String> = None;
        if let Some(e) = edges_col {
            let cell = e.values.iter().find(|v| !matches!(v, Value::Na));
            if let Some(cell) = cell {
                let parsed = match cell {
                    Value::Str(s) => serde_json::from_str::<J>(s).ok(),
                    _ => None,
                };
                match parsed {
                    Some(J::Array(items)) => {
                        let mut missing = 0usize;
                        for it in &items {
                            let Some(o) = it.as_object() else {
                                missing += 1;
                                continue;
                            };
                            let from = field(o, &["from", "source"]).and_then(json_id);
                            let to = field(o, &["to", "target"]).and_then(json_id);
                            let (Some(from), Some(to)) = (from, to) else {
                                missing += 1;
                                continue;
                            };
                            let value = field(o, &["value"]).and_then(|v| match v {
                                J::Number(n) => n.as_f64(),
                                J::String(s) => s.trim().parse().ok(),
                                _ => None,
                            });
                            let label =
                                field(o, &["label"]).and_then(json_id).filter(|l| !l.is_empty());
                            let style = field(o, &["style"])
                                .and_then(|v| v.as_str())
                                .and_then(|s| {
                                    let st = EdgeStyle::parse(s);
                                    if st.is_none() && !bad_styles.iter().any(|b| b == s) {
                                        bad_styles.push(s.to_string());
                                    }
                                    st
                                });
                            if edge_caption.is_none() {
                                edge_caption = field(o, &["caption"]).and_then(json_id).filter(|c| !c.is_empty());
                            }
                            // a health word (`ok`, `delayed`, `failed`, …) colours the edge
                            let status = field(o, &["status"]).and_then(json_id).and_then(|w| badge_status(&w));
                            raw.push(RawEdge {
                                tip: field(o, &["tip", "tooltip"]).and_then(json_id),
                                width: field(o, &["width"])
                                    .and_then(J::as_f64)
                                    .filter(|w| w.is_finite())
                                    .map(|w| w.clamp(0.5, 12.0)),
                                from,
                                to,
                                value: value.filter(|v| v.is_finite()),
                                label,
                                style,
                                status,
                                math: field(o, &["math"]).and_then(J::as_bool).unwrap_or(false),
                                undirected: field(o, &["undirected"]).and_then(J::as_bool).unwrap_or(false),
                                cut: field(o, &["cut"]).and_then(J::as_bool).unwrap_or(false),
                                // #1278
                                marks: EdgeMarks {
                                    color: field(o, &["color", "colour"]).and_then(EdgeColor::parse),
                                    blocked: field(o, &["blocked"]).and_then(J::as_bool).unwrap_or(false),
                                    key: field(o, &["key"]).and_then(json_id).filter(|k| !k.is_empty()),
                                },
                                steps: edge_steps(field(o, &["steps"])),
                            });
                        }
                        if missing > 0 {
                            problem(
                                "diagram/bad-edges",
                                format!(
                                    "{missing} ::EDGES item(s) are not a struct with `from` and `to` (or `source` and `target`) — skipped"
                                ),
                            );
                        }
                    }
                    _ => problem(
                        "diagram/bad-edges",
                        "::EDGES is not a list of structs — write (SELECT list({'from': a, 'to': b}) FROM edges)::EDGES"
                            .into(),
                    ),
                }
            }
        }
        // ::LINESTYLE per row: the default style of the edges into the row's
        // node (a constant column styles every edge)
        let row_style: Vec<Option<EdgeStyle>> = rows
            .iter()
            .map(|&r| {
                let s = line_style.and_then(|c| c.values.get(r)).and_then(text)?;
                let st = EdgeStyle::parse(&s);
                if st.is_none() && !bad_styles.contains(&s) {
                    bad_styles.push(s);
                }
                st
            })
            .collect();
        if !bad_styles.is_empty() {
            problem(
                "diagram/bad-style",
                format!(
                    "edge style(s) {} are not {} — drawn solid",
                    quoted(&bad_styles),
                    EDGE_STYLES.join(", ")
                ),
            );
        }
        if let Some(up) = upstream {
            for (n, &row) in rows.iter().enumerate() {
                for from in up.values.get(row).map(upstream_ids).unwrap_or_default() {
                    raw.push(RawEdge {
                        from,
                        to: nodes[n].id.clone(),
                        ..RawEdge::default()
                    });
                }
            }
        }

        let mut edges: Vec<Edge> = Vec::new();
        let mut styles: Vec<Option<EdgeStyle>> = Vec::new(); // as given in ::EDGES
        let mut unknown: Vec<String> = Vec::new();
        let mut total_edges = 0usize;
        let mut steps: Vec<(f64, usize, String, bool, Option<f64>)> = Vec::new(); // (order, edge, caption, back, iteration)
        for RawEdge {
            from,
            to,
            value,
            label,
            style,
            status,
            math,
            steps: edge_steps,
            tip,
            width,
            undirected,
            cut,
            marks,
        } in raw
        {
            let (Some(f), Some(t)) = (index(&from, &nodes), index(&to, &nodes)) else {
                // an id beyond the node cut is no author error
                for id in [&from, &to] {
                    if index(id, &nodes).is_none()
                        && !idc.values.iter().any(|v| id_of(v).as_deref() == Some(id))
                        && !unknown.contains(id)
                    {
                        unknown.push(id.clone());
                    }
                }
                continue;
            };
            let at = edges.iter().position(|e| e.from == f && e.to == t);
            let k = at.unwrap_or(edges.len());
            if k < MAX_EDGES {
                steps.extend(edge_steps.into_iter().map(|(n, t, b, i)| (n, k, t, b, i)));
            }
            match at {
                Some(k) => {
                    let e = &mut edges[k];
                    e.value = e.value.or(value);
                    e.label = e.label.take().or(label);
                    e.status = e.status.or(status);
                    e.math |= math;
                    e.tip = e.tip.take().or(tip);
                    e.width = e.width.or(width);
                    e.undirected |= undirected;
                    e.cut |= cut;
                    e.marks.color = e.marks.color.or(marks.color);
                    e.marks.blocked |= marks.blocked;
                    e.marks.key = e.marks.key.take().or(marks.key);
                    styles[k] = styles[k].or(style);
                }
                None => {
                    total_edges += 1;
                    if edges.len() < MAX_EDGES {
                        edges.push(Edge {
                            from: f,
                            to: t,
                            value,
                            fvalue: None,
                            label,
                            style: EdgeStyle::Solid,
                            status,
                            math,
                            tip,
                            width,
                            undirected,
                            cut,
                            marks,
                        });
                        styles.push(style);
                    }
                }
            }
        }
        for (e, st) in edges.iter_mut().zip(styles) {
            e.fvalue = e.value.map(|v| format_number_l(v, fmt, locale));
            e.style = st.or(row_style[e.to]).unwrap_or(EdgeStyle::Solid);
        }
        if !unknown.is_empty() {
            problem(
                "diagram/unknown-node",
                format!(
                    "edges name node id(s) {} that are not ::DIAGRAM rows — those edges are not drawn",
                    quoted(&unknown)
                ),
            );
        }
        if total_nodes > MAX_NODES || total_edges > MAX_EDGES {
            problem(
                "diagram/too-large",
                format!(
                    "{total_nodes} nodes and {total_edges} edges — a diagram draws at most {MAX_NODES} nodes and {MAX_EDGES} edges (the first ones); filter or aggregate the rows"
                ),
            );
        }
        let animate = first_text(Role::Animate)
            .map(|a| a.to_ascii_lowercase())
            .filter(|a| crate::ANIMATE_MODES.contains(&a.as_str()));
        let tween = first_text(Role::Transition).is_some_and(|t| t.eq_ignore_ascii_case("tween"));
        let level_map = first_text(Role::GaugeColors)
            .filter(|s| crate::thresholds::is_level_map(s))
            .and_then(|s| crate::thresholds::parse_level_colors(&s).ok())
            .unwrap_or_default();
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        if steps.len() > MAX_MESSAGES {
            problem(
                "diagram/too-many-steps",
                format!(
                    "{} edge steps — a diagram steps through at most {MAX_MESSAGES} (the first ones)",
                    steps.len()
                ),
            );
        }
        let messages = steps
            .into_iter()
            .filter(|s| s.1 < edges.len())
            .take(MAX_MESSAGES)
            .map(|(_, edge, text, back, iteration)| Message {
                edge,
                back,
                text,
                iteration,
            })
            .collect();
        let category_colors = cats
            .iter()
            .map(|c| level_map.iter().find(|(l, _)| l == c).map(|(_, lc)| *lc))
            .collect();
        Some(Diagram {
            nodes,
            edges,
            dir,
            orthogonal,
            lanes,
            explicit,
            animate,
            tween,
            total_nodes,
            total_edges,
            problems,
            category_colors,
            messages,
            edge_caption,
        })
    }

    /// The edges drawn against the flow (one per cycle the layout breaks).
    pub fn back_edges(&self) -> Vec<usize> {
        layout(self)
            .back
            .iter()
            .enumerate()
            .filter(|(_, &b)| b)
            .map(|(k, _)| k)
            .collect()
    }

    fn edge_name(&self, k: usize) -> String {
        let e = &self.edges[k];
        format!("{} → {}", self.nodes[e.from].label, self.nodes[e.to].label)
    }
}

/// A badge's status from its words — the lists the browser's table pills
/// use (`badgeHtml` in `web/app.js`): good words first, then warn, then bad.
pub(crate) fn badge_status(text: &str) -> Option<Status> {
    const GOOD: &[&str] = &[
        "ok",
        "good",
        "ontrack",
        "pass",
        "passed",
        "active",
        "done",
        "up",
        "healthy",
        "nominal",
        "green",
        "low",
        "grow",
        "growing",
        "growth",
        "rise",
        "rising",
        "improved",
        "improving",
        "correct",
        "right",
        "met",
        "achieved",
        "erreicht",
        "gut",
        "aktiv",
        "erledigt",
    ];
    const WARN: &[&str] = &[
        "warn",
        "warning",
        "risk",
        "atrisk",
        "pending",
        "review",
        "amber",
        "medium",
        "hold",
        "watch",
        "flat",
        "stable",
        "knapp",
        "prüfen",
        "offen",
        "delayed",
        "late",
        "slow",
        "verzögert",
    ];
    const BAD: &[&str] = &[
        "bad",
        "fail",
        "failed",
        "error",
        "down",
        "critical",
        "red",
        "overdue",
        "stale",
        "high",
        "breach",
        "alarm",
        "alert",
        "shrink",
        "shrinking",
        "decline",
        "declining",
        "fall",
        "falling",
        "wrong",
        "miss",
        "missed",
        "verfehlt",
        "fehler",
        "kritisch",
    ];
    let t = text.to_lowercase();
    let words: Vec<&str> = t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    // "on track" / "at risk" (any separator) read as one word
    let pairs: Vec<String> = words
        .windows(2)
        .map(|p| format!("{}{}", p[0], p[1]))
        .collect();
    let has = |list: &[&str]| {
        words.iter().any(|w| list.contains(w)) || pairs.iter().any(|p| list.contains(&p.as_str()))
    };
    if has(GOOD) {
        Some(Status::Good)
    } else if has(WARN) {
        Some(Status::Warn)
    } else if has(BAD) {
        Some(Status::Bad)
    } else {
        None
    }
}

fn quoted(v: &[String]) -> String {
    let mut s: Vec<String> = v.iter().take(5).map(|x| format!("`{x}`")).collect();
    if v.len() > 5 {
        s.push(format!("and {} more", v.len() - 5));
    }
    s.join(", ")
}

// ---- layout ----------------------------------------------------------------

/// A laid-out diagram, in px with the origin at the top-left margin: the
/// layered placement (`graph_layout`, #1153) and each node's label wrapped
/// to fit its box.
struct Placed {
    g: ggplot_rs::graph_layout::GraphLayout,
    lines: Vec<Vec<String>>,
    /// Where a right-angled edge's label goes.
    labels: Vec<Option<(f64, f64)>>,
}

impl std::ops::Deref for Placed {
    type Target = ggplot_rs::graph_layout::GraphLayout;
    fn deref(&self) -> &Self::Target {
        &self.g
    }
}

/// `keys` ordered by `(primary, secondary, index)`, as the indices.
fn ordered(mut keys: Vec<(f64, f64, usize)>) -> Vec<usize> {
    keys.sort_unstable_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(a.1.total_cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    keys.into_iter().map(|k| k.2).collect()
}

/// The layout: box sizes (the label wrapped, the value, badge and
/// sparkline) and the layered placement, both ggplot-rs's (#1153, #497).
fn layout(d: &Diagram) -> Placed {
    use ggplot_rs::graph::{
        diamond_box, edge_label_width, node_box, node_size, states_box_with_deltas, NodeShape,
    };
    use ggplot_rs::graph_layout as gl;
    let boxes: Vec<_> = d
        .nodes
        .iter()
        .map(|n| match (n.shape, &n.states) {
            (Some(NodeShape::Diamond), _) => diamond_box(&n.label, n.fvalue.as_deref()),
            (Some(shape), _) if !shape.boxed() => node_size(shape, &n.label),
            // #1279: a decision's policy, a table
            (
                _,
                Some(States {
                    policy: Some(pol), ..
                }),
            ) => ggplot_rs::graph::table_box(
                &n.label,
                n.fvalue.as_deref(),
                n.badge.as_deref(),
                &pol.table(),
            ),
            // #1445: a continuous node's density
            (_, None) if n.density.is_some() => ggplot_rs::graph::density_box(
                &n.label,
                n.fvalue.as_deref(),
                n.badge.as_deref(),
                n.density.as_ref().map(Density::text).unwrap_or_default(),
            ),
            // #1275: a discrete node's states, a row each
            (_, Some(st)) => states_box_with_deltas(
                &n.label,
                n.fvalue.as_deref(),
                n.badge.as_deref(),
                &st.rows.iter().map(|r| r.state.clone()).collect::<Vec<_>>(),
                st.has_was(),
            ),
            _ => node_box(
                &n.label,
                n.fvalue.as_deref(),
                n.badge.as_deref(),
                n.spark.len() >= 2,
            ),
        })
        .collect();
    let nodes: Vec<gl::GraphNode> = d
        .nodes
        .iter()
        .zip(&boxes)
        .map(|(n, b)| gl::GraphNode {
            w: b.w,
            h: b.h,
            lane: n.lane,
            pin: n.pin,
        })
        .collect();
    let edges: Vec<gl::GraphEdge> = d
        .edges
        .iter()
        .map(|e| gl::GraphEdge {
            from: e.from,
            to: e.to,
            label_w: e.label.as_deref().map(edge_label_width),
        })
        .collect();
    let params = gl::LayeredParams {
        direction: match d.dir {
            Dir::LR => gl::Direction::LeftRight,
            Dir::TB => gl::Direction::TopBottom,
        },
        lanes: d.lanes.len(),
        ..Default::default()
    };
    let mut g = if d.factor_graph() {
        // #1151: a factor graph's layers as straight bands (a chain on one
        // row, a branch dropping into its band)
        let banded = gl::BandedParams {
            bands: d.lanes.len(),
            // room for a belief curve over a top-row node (#1166)
            margin: if d.nodes.iter().any(|n| n.belief.is_some()) {
                params.margin + 26.0
            } else {
                params.margin
            },
            ..Default::default()
        };
        gl::banded(&nodes, &edges, &banded)
    } else {
        gl::layered(&nodes, &edges, &params)
    };
    let mut labels = Vec::new();
    // a factor graph keeps its own bus routing
    if d.orthogonal && !d.factor_graph() {
        labels = orthogonalize(d, &mut g);
    }
    Placed {
        g,
        lines: boxes.into_iter().map(|b| b.lines).collect(),
        labels,
    }
}

/// `g`'s edges replaced by right-angled ones with rounded corners, and where
/// each edge label goes. The drawing's own label placement is switched off
/// (`routed`); [`draw_labels`] sets them.
fn orthogonalize(
    d: &Diagram,
    g: &mut ggplot_rs::graph_layout::GraphLayout,
) -> Vec<Option<(f64, f64)>> {
    let ends: Vec<(usize, usize)> = d.edges.iter().map(|e| (e.from, e.to)).collect();
    let widths: Vec<Option<f64>> = d
        .edges
        .iter()
        .map(|e| e.label.as_deref().map(ggplot_rs::graph::edge_label_width))
        .collect();
    let routes = routing::route(g, &ends, &widths, d.dir == Dir::LR, d.explicit);
    let sizes: Vec<_> = d
        .edges
        .iter()
        .map(|e| e.label.as_deref().map(label_size))
        .collect();
    // a short edge's label prefers its roomier end, a longer one's its
    // longest run
    let sides: Vec<_> = routing::label_at_source(&ends)
        .into_iter()
        .zip(&ends)
        .map(|(side, &(u, v))| (g.nodes[u].layer.abs_diff(g.nodes[v].layer) == 1).then_some(side))
        .collect();
    let at = routing::place_labels(&routes, &sizes, &sides, &g.nodes);
    g.edges = routes
        .iter()
        .map(|r| routing::rounded(r, routing::RADIUS))
        .collect();
    for (k, l) in at.iter().enumerate() {
        g.routed[k] = l.is_some();
    }
    make_room(g, at, &sizes)
}

/// Grows the canvas where a way round the outermost boxes, or a label on it,
/// runs past its edge (the drawing would cut it off). Returns the labels'
/// spots on the grown canvas.
fn make_room(
    g: &mut ggplot_rs::graph_layout::GraphLayout,
    mut labels: Vec<Option<(f64, f64)>>,
    sizes: &[Option<(f64, f64)>],
) -> Vec<Option<(f64, f64)>> {
    /// Half of the widest edge, and a little air.
    const AIR: f64 = 8.0;
    let (mut x0, mut y0, mut x1, mut y1) = (0.0f64, 0.0f64, g.w, g.h);
    let mut hold = |x: f64, y: f64, dx: f64, dy: f64| {
        (x0, y0) = (x0.min(x - dx), y0.min(y - dy));
        (x1, y1) = (x1.max(x + dx), y1.max(y + dy));
    };
    for &(x, y) in g.edges.iter().flatten() {
        hold(x, y, AIR, AIR);
    }
    for (at, size) in labels.iter().zip(sizes) {
        if let (Some((x, y)), Some((w, h))) = (at, size) {
            hold(*x, *y, w / 2.0, h / 2.0);
        }
    }
    let (dx, dy) = ((-x0).ceil(), (-y0).ceil());
    (g.w, g.h) = ((x1 + dx).ceil(), (y1 + dy).ceil());
    for n in &mut g.nodes {
        (n.cx, n.cy) = (n.cx + dx, n.cy + dy);
    }
    for p in g.edges.iter_mut().flatten() {
        *p = (p.0 + dx, p.1 + dy);
    }
    for b in &mut g.bands {
        (b.1, b.2, b.3, b.4) = (b.1 + dx, b.2 + dy, b.3 + dx, b.4 + dy);
    }
    for p in labels.iter_mut().flatten() {
        *p = (p.0 + dx, p.1 + dy);
    }
    labels
}

/// The card behind an edge label (11 px lines).
fn label_size(label: &str) -> (f64, f64) {
    let lines = label.split('\n').count() as f64;
    (
        ggplot_rs::graph::edge_label_width(label) + 6.0,
        lines * 11.0 * 1.2 + 3.0,
    )
}

/// The labels of right-angled edges, each on its placed spot: the same marks
/// (card and text, classes and `data-*`) the straight drawing makes.
fn draw_labels(d: &Diagram, p: &Placed, mut plot: GGPlot, o: &RenderOptions) -> GGPlot {
    let h = p.h.ceil().max(1.0);
    let (mut x, mut y, mut x0, mut x1, mut y0, mut y1) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let (mut text, mut from, mut to) = (Vec::new(), Vec::new(), Vec::new());
    for (e, at) in d.edges.iter().zip(&p.labels) {
        let (Some(label), Some((cx, cy))) = (&e.label, at) else {
            continue;
        };
        let (w, lh) = label_size(label);
        x.push(Value::Float(*cx));
        y.push(Value::Float(h - cy));
        x0.push(Value::Float(cx - w / 2.0));
        x1.push(Value::Float(cx + w / 2.0));
        y0.push(Value::Float(h - cy - lh / 2.0));
        y1.push(Value::Float(h - cy + lh / 2.0));
        text.push(Value::Str(label.clone()));
        from.push(Value::Str(d.nodes[e.from].id.clone()));
        to.push(Value::Str(d.nodes[e.to].id.clone()));
    }
    if x.is_empty() {
        return plot;
    }
    let inert = [("pointer-events", "none"), ("aria-hidden", "true")];
    let col = |n: &str, v: Vec<Value>| (n.to_string(), v);
    plot = plot
        .geom_rect_with(
            GeomRect {
                fill: o.theme.colors.card,
                alpha: 1.0,
                line_width: 0.0,
                ..Default::default()
            }
            .with_radius(3.0),
        )
        .layer_data(vec![
            col("x0", x0),
            col("x1", x1),
            col("y0", y0),
            col("y1", y1),
        ])
        .layer_aes(Aes::new().xmin("x0").xmax("x1").ymin("y0").ymax("y1"))
        .decorative()
        .layer_svg_attrs(inert)
        .layer_svg_attrs([("class", "dp-edge-label-box")]);
    plot.geom_text_with(GeomText {
        size: 11.0,
        color: o.theme.colors.muted,
        ..Default::default()
    })
    .layer_data(vec![
        col("x", x),
        col("y", y),
        col("label", text),
        col("from", from),
        col("to", to),
    ])
    .layer_aes(
        Aes::new()
            .x("x")
            .y("y")
            .label("label")
            .data_attr("from", "from")
            .data_attr("to", "to"),
    )
    .layer_svg_attrs(inert)
    .layer_svg_attrs([("class", "dp-edge-label")])
}

/// An edge as read, before its ids are resolved.
#[derive(Default)]
struct RawEdge {
    from: String,
    to: String,
    value: Option<f64>,
    label: Option<String>,
    style: Option<EdgeStyle>,
    status: Option<Status>,
    math: bool,
    tip: Option<String>,
    width: Option<f64>,
    undirected: bool,
    cut: bool,
    marks: EdgeMarks,
    /// Story steps along the edge: (order, caption, against the edge,
    /// iteration).
    steps: Vec<(f64, String, bool, Option<f64>)>,
}

/// An `::EDGES` item's `steps`: a list of `{n, t, dir}` (order, caption,
/// `'back'` for a step against the edge's direction).
fn edge_steps(v: Option<&J>) -> Vec<(f64, String, bool, Option<f64>)> {
    let Some(J::Array(items)) = v else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|it| {
            let o = it.as_object()?;
            let n = match field(o, &["n", "step", "order"])? {
                J::Number(n) => n.as_f64()?,
                J::String(s) => s.trim().parse().ok()?,
                _ => return None,
            };
            let t = field(o, &["t", "text", "caption"])
                .and_then(json_id)
                .unwrap_or_default();
            let back = field(o, &["dir", "direction"])
                .and_then(|d| d.as_str())
                .is_some_and(|d| {
                    d.eq_ignore_ascii_case("back") || d.eq_ignore_ascii_case("reverse")
                });
            let it = field(o, &["i", "iteration"]).and_then(J::as_f64);
            n.is_finite().then_some((n, t, back, it))
        })
        .collect()
}

// ---- text alternative ------------------------------------------------------

/// Nodes in reading order (layer by layer).
fn reading(p: &Placed) -> Vec<usize> {
    ordered(
        (0..p.nodes.len())
            .map(|i| (p.nodes[i].order as f64, 0.0, i))
            .collect(),
    )
}

fn list_names(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        _ if names.len() <= 3 => {
            format!(
                "{} and {}",
                names[..names.len() - 1].join(", "),
                names[names.len() - 1]
            )
        }
        _ => format!("{}, and {} more", names[..3].join(", "), names.len() - 3),
    }
}

/// One sentence for screen readers (without the panel title and the
/// trailing full stop): steps, stages, where it starts and ends, the
/// connections, loops and the largest value.
fn summary(d: &Diagram, p: &Placed) -> String {
    if d.bayes_net() {
        return match bn_story(d) {
            Some(l) => format!("{l} {}", bayes_net_summary(d)),
            None => bayes_net_summary(d),
        };
    }
    if d.factor_graph() {
        return match learned(d) {
            Some(l) => format!("{l} {}", factor_graph_summary(d)),
            None => factor_graph_summary(d),
        };
    }
    let n = d.nodes.len();
    let order = reading(p);
    let has_in = |v: usize| d.edges.iter().any(|e| e.to == v && e.from != v);
    let has_out = |v: usize| d.edges.iter().any(|e| e.from == v && e.to != v);
    let names = |f: &dyn Fn(usize) -> bool| -> Vec<String> {
        order
            .iter()
            .filter(|&&v| f(v))
            .map(|&v| d.nodes[v].label.clone())
            .collect()
    };
    let mut first = format!("{n} step{}", if n == 1 { "" } else { "s" });
    if p.layers > 1 {
        first.push_str(&format!(" in {} stages", p.layers));
    }
    let starts = names(&|v| !has_in(v) && has_out(v));
    let ends = names(&|v| has_in(v) && !has_out(v));
    if !starts.is_empty() {
        first.push_str(&format!(", from {}", list_names(&starts)));
    }
    if !ends.is_empty() {
        first.push_str(&format!(" to {}", list_names(&ends)));
    }
    let mut parts = vec![first];
    let m = d.edges.len();
    if m > 0 {
        parts.push(format!("{m} connection{}", if m == 1 { "" } else { "s" }));
    }
    let back: Vec<String> = (0..m)
        .filter(|&k| p.back[k] || d.edges[k].from == d.edges[k].to)
        .map(|k| d.edge_name(k))
        .collect();
    if !back.is_empty() {
        parts.push(format!(
            "{} loop{} ({})",
            back.len(),
            if back.len() == 1 { "" } else { "s" },
            list_names(&back)
        ));
    }
    if let Some(top) = d
        .nodes
        .iter()
        .filter(|x| x.value.is_some())
        .max_by(|a, b| a.value.unwrap_or(0.0).total_cmp(&b.value.unwrap_or(0.0)))
    {
        if d.nodes.iter().filter(|x| x.value.is_some()).count() > 1 {
            parts.push(format!(
                "largest {} ({})",
                top.label,
                top.fvalue.clone().unwrap_or_default()
            ));
        }
    }
    if d.total_nodes > n {
        parts.push(format!("showing {n} of {} nodes", d.total_nodes));
    }
    parts.join("; ")
}

/// #1172: what the model learned, in one plain sentence: "After 4
/// observations, θ is 0.56 ± 0.16 (prior 0.4 ± 0.2)." — the variables that
/// observations reach, grouped by how many.
fn learned(d: &Diagram) -> Option<String> {
    let num = |v: f64| {
        crate::format::format_number_l(
            v,
            crate::MetricFmt::Plain,
            &crate::format::Locale::default(),
        )
    };
    let mut groups: Vec<(usize, Vec<String>)> = vec![];
    for n in &d.nodes {
        let (Some(b), Some(v)) = (n.belief.as_ref(), n.fvalue.as_ref()) else {
            continue;
        };
        if b.obs == 0 {
            continue;
        }
        let mut s = format!("{} is {v}", n.label);
        if let Some(sd) = n.badge.as_ref().filter(|b| b.starts_with('±')) {
            s.push_str(&format!(" {sd}"));
        }
        if let Some((m, sd)) = b.prior {
            s.push_str(&format!(" (prior {} ± {})", num(m), num(sd)));
        }
        match groups.iter_mut().find(|g| g.0 == b.obs) {
            Some(g) => g.1.push(s),
            None => groups.push((b.obs, vec![s])),
        }
    }
    let parts: Vec<String> = groups
        .into_iter()
        .map(|(k, v)| {
            format!(
                "After {k} observation{}, {}",
                if k == 1 { "" } else { "s" },
                list_names(&v)
            )
        })
        .collect();
    (!parts.is_empty()).then(|| format!("{}.", parts.join("; ")))
}

/// A factor graph's sentence (#1152): its nodes by kind, its layers, its
/// connections and what the variables are estimated at: "Factor graph: 6
/// factors, 1 variable, 4 observed, 1 equality node and 2 constants in 2
/// layers (param, obs); 11 connections; θ 0.56 (± 0.16)".
fn factor_graph_summary(d: &Diagram) -> String {
    use ggplot_rs::graph::NodeShape as S;
    let count = |f: &dyn Fn(Option<S>) -> bool| d.nodes.iter().filter(|n| f(n.shape)).count();
    let kinds: Vec<String> = [
        (
            count(&|s| matches!(s, None | Some(S::Box | S::Glyph))),
            "factor",
            "factors",
        ),
        (
            // a Forney edge is a variable too (#1172)
            count(&|s| s == Some(S::Circle)) + d.edges.iter().filter(|e| e.math).count(),
            "variable",
            "variables",
        ),
        (
            count(&|s| matches!(s, Some(S::FilledCircle | S::Terminal))),
            "observed",
            "observed",
        ),
        (
            count(&|s| s == Some(S::Square)),
            "equality node",
            "equality nodes",
        ),
        (
            count(&|s| s == Some(S::FilledSquare)),
            "deterministic node",
            "deterministic nodes",
        ),
        (count(&|s| s == Some(S::Text)), "constant", "constants"),
    ]
    .into_iter()
    .filter(|(n, _, _)| *n > 0)
    .map(|(n, one, many)| format!("{n} {}", if n == 1 { one } else { many }))
    .collect();
    // every kind, "a, b and c"
    let all = match kinds.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => kinds.join(""),
    };
    let mut first = format!("Factor graph: {all}");
    if d.lanes.len() > 1 {
        first.push_str(&format!(
            " in {} layers ({})",
            d.lanes.len(),
            d.lanes.join(", ")
        ));
    }
    let mut parts = vec![first];
    let m = d.edges.len();
    if m > 0 {
        parts.push(format!("{m} connection{}", if m == 1 { "" } else { "s" }));
    }
    let estimates: Vec<String> = d
        .nodes
        .iter()
        .filter_map(|n| {
            let v = n.fvalue.as_ref()?;
            Some(match &n.badge {
                Some(b) => format!("{} {v} ({b})", n.label),
                None => format!("{} {v}", n.label),
            })
        })
        .collect();
    if !estimates.is_empty() {
        parts.push(list_names(&estimates));
    }
    if d.total_nodes > d.nodes.len() {
        parts.push(format!(
            "showing {} of {} nodes",
            d.nodes.len(),
            d.total_nodes
        ));
    }
    parts.join("; ")
}

/// A Bayesian network's sentence (#1275): its nodes and arcs, the
/// evidence, and each node's most likely state: "Bayesian network: 4
/// nodes, 4 arcs; evidence: Wet grass = yes; Cloudy most likely yes (58%,
/// prior 50%), Rain yes (71%, prior 50%), …".
fn bayes_net_summary(d: &Diagram) -> String {
    let (n, m) = (d.nodes.len(), d.edges.len());
    let mut parts = vec![format!(
        "Bayesian network: {n} node{}, {m} arc{}",
        if n == 1 { "" } else { "s" },
        if m == 1 { "" } else { "s" }
    )];
    // #1282: the arcs whose direction is still open
    let open: Vec<String> = d
        .edges
        .iter()
        .filter(|e| e.undirected)
        .map(|e| format!("{} – {}", d.nodes[e.from].label, d.nodes[e.to].label))
        .collect();
    if !open.is_empty() {
        parts.push(format!("direction open: {}", list_names(&open)));
    }
    let evidence: Vec<String> = d
        .nodes
        .iter()
        .filter_map(|nd| {
            let (state, mode) = nd.states.as_ref()?.evidence.as_ref()?;
            Some(match (state, mode.as_str()) {
                (Some(s), "do") => format!("{} set to {s}", nd.label),
                (Some(s), _) => format!("{} = {s}", nd.label),
                (None, _) => format!("{} (soft evidence)", nd.label),
            })
        })
        .collect();
    if !evidence.is_empty() {
        parts.push(format!("evidence: {}", list_names(&evidence)));
    }
    let beliefs: Vec<String> = d
        .nodes
        .iter()
        .filter(|nd| nd.states.as_ref().is_some_and(|st| st.observed().is_none()))
        .filter_map(|nd| {
            let st = nd.states.as_ref()?;
            let (s, p) = st.top()?;
            let prior = st
                .rows
                .iter()
                .find(|r| r.state == s)
                .and_then(|r| r.prior)
                .map(|q| format!(", prior {}", percent(q)))
                .unwrap_or_default();
            Some(format!("{} {s} ({}{prior})", nd.label, percent(p)))
        })
        .collect();
    if !beliefs.is_empty() {
        parts.push(format!("most likely: {}", beliefs.join(", ")));
    }
    // #1279: what each decision's policy chooses
    parts.extend(d.nodes.iter().filter_map(|nd| {
        let p = nd.states.as_ref()?.policy.as_ref()?;
        Some(format!("decide {}: {}", nd.label, p.summary()))
    }));
    if d.total_nodes > n {
        parts.push(format!("showing {n} of {} nodes", d.total_nodes));
    }
    parts.join("; ")
}

/// A state that reads as the node itself ("Rain" for Rain = yes).
fn yes_like(state: &str) -> bool {
    matches!(
        state.to_ascii_lowercase().as_str(),
        "yes" | "true" | "1" | "present" | "on" | "positive" | "y"
    )
}

/// How far a belief has to move to be told (#1276).
const STORY_MIN: f64 = 0.02;

/// What the evidence did to a Bayesian network (#1276), a line under the
/// graph and the start of its screen-reader text: "Given Wet grass = yes,
/// Rain rose from 50% to 71%, Sprinkler on from 30% to 43% and Cloudy from
/// 50% to 58%." — the (at most three) beliefs that moved most against the
/// prior; then, when the beliefs before the last change are given and
/// differ, which one that change moved most. `None` without evidence.
fn bn_story(d: &Diagram) -> Option<String> {
    // #1278: a twin network tells what the change did across the worlds
    if let Some(t) = twin_story(d) {
        return Some(t);
    }
    let evidence: Vec<String> = d
        .nodes
        .iter()
        .filter_map(|nd| {
            let (state, mode) = nd.states.as_ref()?.evidence.as_ref()?;
            Some(match (state, mode.as_str()) {
                (Some(s), "do") => format!("{} set to {s}", nd.label),
                (Some(s), _) if yes_like(s) => nd.label.clone(),
                (Some(s), _) => format!("{} = {s}", nd.label),
                (None, _) => format!("soft evidence on {}", nd.label),
            })
        })
        .collect();
    if evidence.is_empty() {
        return None;
    }
    // the state a node is told by: a yes-like one, else the one that moved most
    let told =
        |st: &States, from: &dyn Fn(&StateRow) -> Option<f64>| -> Option<(String, f64, f64)> {
            let rows: Vec<(&StateRow, f64, f64)> = st
                .rows
                .iter()
                .filter_map(|r| Some((r, from(r)?, r.p?)))
                .collect();
            let pick = rows
                .iter()
                .find(|(r, _, _)| yes_like(&r.state))
                .or_else(|| {
                    rows.iter()
                        .max_by(|a, b| (a.2 - a.1).total_cmp(&(b.2 - b.1)))
                })?;
            Some((pick.0.state.clone(), pick.1, pick.2))
        };
    let name = |nd: &Node, state: &str| {
        if yes_like(state) {
            nd.label.clone()
        } else {
            format!("{} {state}", nd.label)
        }
    };
    let mut moves: Vec<(f64, String)> = d
        .nodes
        .iter()
        .filter_map(|nd| {
            let st = nd.states.as_ref().filter(|st| st.evidence.is_none())?;
            let (state, before, now) = told(st, &|r| r.prior)?;
            ((now - before).abs() >= STORY_MIN).then(|| {
                let verb = if now > before { "rose" } else { "fell" };
                (
                    (now - before).abs(),
                    format!(
                        "{} {verb} from {} to {}",
                        name(nd, &state),
                        percent(before),
                        percent(now)
                    ),
                )
            })
        })
        .collect();
    moves.sort_by(|a, b| b.0.total_cmp(&a.0));
    let moves: Vec<String> = moves.into_iter().take(3).map(|m| m.1).collect();
    let given = format!("Given {}", list_names(&evidence));
    let mut out = if moves.is_empty() {
        format!(
            "{given}, no belief moved by more than {}.",
            percent(STORY_MIN)
        )
    } else {
        format!("{given}, {}.", list_names(&moves))
    };
    // the last change, when it moved something
    let last = d
        .nodes
        .iter()
        .filter_map(|nd| {
            let st = nd.states.as_ref().filter(|st| st.observed().is_none())?;
            let (state, before, now) = told(st, &|r| r.was)?;
            ((now - before).abs() >= STORY_MIN)
                .then(|| ((now - before).abs(), nd, state, before, now))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, nd, state, before, now)) = last {
        out.push_str(&format!(
            " The last change moved {} most: from {} to {}.",
            name(nd, &state),
            percent(before),
            percent(now)
        ));
    }
    Some(out)
}

/// What a twin network (#1278) says: "If Got the discount had been set to
/// no: Renewed yes 80% (as it happened 100%), Uses it weekly yes 57% (as
/// it happened 81%)." — each counterfactual node against its factual twin
/// (same label), the ones that moved most first, at most three. `None`
/// without a counterfactual world.
fn twin_story(d: &Diagram) -> Option<String> {
    let world = |nd: &Node| nd.states.as_ref().and_then(|st| st.world.clone());
    let cf: Vec<&Node> = d
        .nodes
        .iter()
        .filter(|nd| world(nd).as_deref() == Some("counterfactual"))
        .collect();
    if cf.is_empty() {
        return None;
    }
    let set: Vec<String> = cf
        .iter()
        .filter_map(|nd| {
            let st = nd.states.as_ref()?;
            st.intervened().then(|| {
                format!(
                    "{} had been set to {}",
                    nd.label,
                    st.observed().unwrap_or("?")
                )
            })
        })
        .collect();
    let mut moves: Vec<(f64, String)> = cf
        .iter()
        .filter(|nd| !nd.states.as_ref().is_some_and(States::intervened))
        .filter_map(|nd| {
            let fact = d
                .nodes
                .iter()
                .find(|f| f.label == nd.label && world(f).as_deref() == Some("factual"))?;
            let (s, p) = nd.states.as_ref()?.top()?;
            let q = fact
                .states
                .as_ref()?
                .rows
                .iter()
                .find(|r| r.state == s)?
                .p?;
            Some((
                (p - q).abs(),
                format!(
                    "{} {s} {} (as it happened {})",
                    nd.label,
                    percent(p),
                    percent(q)
                ),
            ))
        })
        .collect();
    moves.sort_by(|a, b| b.0.total_cmp(&a.0));
    let moves: Vec<String> = moves.into_iter().take(3).map(|m| m.1).collect();
    let had = if set.is_empty() {
        "In the counterfactual world".to_string()
    } else {
        format!("If {}", list_names(&set))
    };
    Some(if moves.is_empty() {
        format!("{had}: nothing downstream changes.")
    } else {
        format!("{had}: {}.", list_names(&moves))
    })
}

/// The steps in reading order, each with its value, status and where it
/// leads: "1. Ingest (10K) → Build twin, Replay."
fn steps_text(d: &Diagram, p: &Placed) -> String {
    reading(p)
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let nd = &d.nodes[v];
            let mut s = format!("{}. {}", i + 1, nd.label);
            let extra: Vec<&str> = [nd.fvalue.as_deref(), nd.badge.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            if !extra.is_empty() {
                s.push_str(&format!(" ({})", extra.join(", ")));
            }
            let next: Vec<String> = d
                .edges
                .iter()
                .filter(|e| e.from == v)
                .map(|e| {
                    let mut t = d.nodes[e.to].label.clone();
                    if let Some(l) = e.label.as_deref().or(e.fvalue.as_deref()) {
                        t.push_str(&format!(" ({l})"));
                    }
                    t
                })
                .collect();
            if !next.is_empty() {
                s.push_str(&format!(" → {}", next.join(", ")));
            }
            s.push('.');
            s
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ---- drawing (ggplot-rs) -----------------------------------------------------
//
// ggplot-rs draws the laid-out graph (`ggplot_rs::graph`, #497); here is
// what each mark says and what colour it takes. The mark contract
// web/anim.js and web/app.js read stays as before: `rect[data-node]` boxes
// and `polyline[data-edge]` edges with a `<title>`, arrowheads
// (`polygon[data-from]`) and edge labels carrying `data-from`/`data-to`,
// and a node's contents (accent, label, value, badge, sparkline) inside one
// `<g data-of="<id>">`, inert (`pointer-events="none"`,
// `aria-hidden="true"`) so hover, click and screen readers reach the box
// below.

/// `'flow-volume'`/`'flow-dots-volume'`: an edge's animation speed bucket
/// from what it carries, on the same area-true sqrt scale as its width.
/// Five fixed, equal-width buckets of `sqrt(v / max)` (not quantiles: a
/// diagram's few edges would make quantile buckets jump around between
/// refreshes, and equal steps keep "twice as busy" looking faster
/// everywhere). `flow-speed-1` is the busiest (fastest, 0.6 s a cycle) …
/// `flow-speed-5` a trickle (2.4 s) — the durations live in
/// web/theme-base.css, a class instead of an inline `style`, so a strict
/// CSP holds.
fn speed_class(v: f64, vmax: f64) -> &'static str {
    let r = (v.max(0.0) / vmax).sqrt();
    match r {
        r if r >= 0.8 => "flow-speed-1",
        r if r >= 0.6 => "flow-speed-2",
        r if r >= 0.4 => "flow-speed-3",
        r if r >= 0.2 => "flow-speed-4",
        _ => "flow-speed-5",
    }
}

/// `(name, value)` as a `data-*` attribute.
fn attr(name: &str, v: Option<String>) -> ggplot_rs::graph::DataAttr {
    (name.to_string(), v)
}

/// #1172: a factor graph's one hue (teal, lighter on a dark theme), its
/// dark shade for observations and its tint for factor boxes, and the math
/// font its labels are set in.
struct FgLook {
    line: crate::theme::Rgb,
    observed: crate::theme::Rgb,
    tint: crate::theme::Rgb,
}

const MATH_FONT: &str =
    "KaTeX_Math, 'Latin Modern Math', 'STIX Two Math', 'Cambria Math', 'Times New Roman', serif";

/// `a` mixed with a share `k` of `b`.
fn mix(a: crate::theme::Rgb, b: crate::theme::Rgb, k: f64) -> crate::theme::Rgb {
    let m = |x: u8, y: u8| (x as f64 * (1.0 - k) + y as f64 * k).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

fn fg_look(t: &crate::theme::ResolvedTheme) -> FgLook {
    let dark = matches!(t.variant, crate::theme::Variant::Dark);
    let line = if dark { (45, 212, 191) } else { (13, 148, 136) };
    FgLook {
        line,
        observed: if dark { (94, 234, 212) } else { (17, 94, 89) },
        tint: mix(t.colors.card, line, 0.08),
    }
}

/// The edge legend laid out in rows that fit `w`: (text, swatch colour
/// (none: the caption), dashed, width incl. the gap after it).
type LegendItem = (String, Option<crate::theme::Rgb>, bool, f64);

fn legend_rows(d: &Diagram, t: &crate::theme::ResolvedTheme, w: f64) -> Vec<Vec<LegendItem>> {
    let tw = |s: &str| ggplot_rs::render::text::text_width(s, 11.0);
    let mut items: Vec<LegendItem> = edge_legend(d, t)
        .into_iter()
        .map(|(k, c, dashed)| {
            let width = 23.0 + tw(&k) + 16.0;
            (k, Some(c), dashed, width)
        })
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    if let Some(c) = &d.edge_caption {
        items.push((c.clone(), None, false, tw(c)));
    }
    let mut rows: Vec<Vec<LegendItem>> = vec![Vec::new()];
    for it in items {
        let used: f64 = rows.last().map_or(0.0, |r| r.iter().map(|x| x.3).sum());
        if used > 0.0 && used + it.3 > w - 16.0 && rows.len() < 3 {
            rows.push(Vec::new());
        }
        if let Some(r) = rows.last_mut() {
            r.push(it);
        }
    }
    rows
}

/// An edge's colour: cut grey, its own colour (#1278), its health (warn /
/// bad), a flowing edge in the brand colour, else the line colour.
fn edge_rgb(e: &Edge, t: &crate::theme::ResolvedTheme, fg: Option<&FgLook>) -> crate::theme::Rgb {
    let muted = t.colors.muted;
    match (e.status, e.style) {
        // #1276: cut by an intervention, grey
        _ if e.cut => mix(t.colors.card, muted, 0.45),
        // #1278: a colour of its own (a causal path, a diff's kind)
        _ if e.marks.color.is_some() => e.marks.color.map_or(muted, |c| c.rgb(t)),
        (Some(st @ (Status::Bad | Status::Warn)), _) => st.color(t),
        (_, EdgeStyle::Flow(_) | EdgeStyle::Dots(_)) => t.color(0),
        _ => fg.map_or(muted, |f| f.line),
    }
}

/// The edge legend (#1278): each `key` once, in edge order, with the first
/// such edge's colour and whether it is dashed.
fn edge_legend(
    d: &Diagram,
    t: &crate::theme::ResolvedTheme,
) -> Vec<(String, crate::theme::Rgb, bool)> {
    let fg = d.factor_graph().then(|| fg_look(t));
    let mut out: Vec<(String, crate::theme::Rgb, bool)> = Vec::new();
    for e in &d.edges {
        if let Some(k) = &e.marks.key {
            if !out.iter().any(|x| x.0 == *k) {
                out.push((
                    k.clone(),
                    edge_rgb(e, t, fg.as_ref()),
                    e.style != EdgeStyle::Solid,
                ));
            }
        }
    }
    out
}

/// The drawing as a nested `<svg>` of `pw` × `ph` (the layout's own size).
fn draw(d: &Diagram, p: &Placed, pw: u32, ph: u32, o: &RenderOptions) -> String {
    use ggplot_rs::graph::{self, DrawEdge, DrawNode, EdgeLine, GraphStyle};

    let t = &o.theme;
    let muted = t.colors.muted;
    let fg = d.factor_graph().then(|| fg_look(t));
    let vmax = d.edges.iter().filter_map(|e| e.value).fold(0.0, f64::max);
    let edges: Vec<DrawEdge> = d
        .edges
        .iter()
        .enumerate()
        .map(|(k, e)| {
            let line = match e.style {
                EdgeStyle::Solid => EdgeLine::Solid,
                EdgeStyle::Dashed | EdgeStyle::Flow(_) => EdgeLine::Dashed,
                EdgeStyle::Dots(_) | EdgeStyle::Dotted => EdgeLine::Dots,
            };
            let colour = edge_rgb(e, t, fg.as_ref());
            let class = match e.style {
                EdgeStyle::Solid | EdgeStyle::Dashed | EdgeStyle::Dotted => None,
                EdgeStyle::Flow(_) => Some("dp-flow"),
                EdgeStyle::Dots(_) => Some("dp-flow dp-dots"),
            };
            let speed = match (e.style, e.value) {
                (EdgeStyle::Flow(true) | EdgeStyle::Dots(true), Some(v)) if vmax > 0.0 => {
                    Some(speed_class(v, vmax))
                }
                _ => None,
            };
            let class = match (class, speed) {
                (Some(c), Some(s)) => Some(format!("{c} {s}")),
                (c, _) => c.map(str::to_string),
            };
            let (a, b) = (&d.nodes[e.from], &d.nodes[e.to]);
            let name = format!("{} → {}", a.label, b.label);
            let tooltip = match (&e.tip, &e.label, &e.fvalue) {
                (Some(tip), _, _) => format!("{name}: {tip}"),
                (None, Some(l), _) => format!("{name}: {l}"),
                (None, None, Some(v)) => format!("{name}: {v}"),
                _ => name.clone(),
            };
            let tooltip = if e.cut {
                format!("{tooltip} (cut: {} is set by an intervention)", b.label)
            } else {
                tooltip
            };
            // #1151: a factor graph's edges are undirected, their label (the
            // interface) at the factor's end
            let factor_graph = d.factor_graph();
            let is_factor = |n: &Node| {
                matches!(
                    n.shape,
                    None | Some(graph::NodeShape::Box | graph::NodeShape::Glyph)
                )
            };
            let label_at = factor_graph.then(|| match (is_factor(a), is_factor(b)) {
                (false, true) => 0.8,
                (true, false) => 0.2,
                _ => 0.5,
            });
            DrawEdge {
                // #1282: an arc the data can't orient has no arrowhead
                undirected: factor_graph || e.undirected,
                label_at,
                colour,
                width: e
                    .width
                    .unwrap_or_else(|| graph::flow_width(e.value, vmax, line)),
                line,
                class,
                tooltip,
                label: e.label.clone(),
                label_math: e.math,
                attrs: vec![
                    attr("edge", Some(format!("{}>{}", a.id, b.id))),
                    // #1172: the variable a Forney edge stands for (its card)
                    attr("var", e.math.then(|| e.label.clone()).flatten()),
                    attr("from", Some(a.id.clone())),
                    attr("to", Some(b.id.clone())),
                    attr("xtext", Some(name)),
                    attr("value", e.value.map(|v| v.to_string())),
                    attr(
                        "vtext",
                        e.value.map(|_| e.fvalue.clone().unwrap_or_default()),
                    ),
                    attr("status", e.status.map(|s| s.as_str().to_string())),
                    attr("back", p.back[k].then(|| "1".to_string())),
                    // #1276: cut by an intervention on its child
                    attr("cut", e.cut.then(|| "1".to_string())),
                    // #1278: a closed path's bar, the legend entry
                    attr("blocked", e.marks.blocked.then(|| "1".to_string())),
                    attr("key", e.marks.key.clone()),
                    // #1282: no direction yet
                    attr("undirected", e.undirected.then(|| "1".to_string())),
                ],
                label_attrs: vec![
                    attr("from", Some(a.id.clone())),
                    attr("to", Some(b.id.clone())),
                ],
                cut: e.cut,
                // #1278: a path through it is closed
                blocked: e.marks.blocked,
            }
        })
        .collect();
    let nodes: Vec<DrawNode> = d
        .nodes
        .iter()
        .enumerate()
        .map(|(v, nd)| {
            let pn = &p.nodes[v];
            let alarm = nd
                .status
                .filter(|s| *s == Status::Bad || *s == Status::Warn);
            let mut tooltip = nd.label.clone();
            if let Some(fv) = &nd.fvalue {
                tooltip.push_str(&format!(": {fv}"));
            }
            // #1275: a discrete node's belief per state
            if let Some(st) = nd.states.as_ref().filter(|_| nd.fvalue.is_none()) {
                let rows: Vec<String> = st
                    .rows
                    .iter()
                    .filter_map(|r| Some(format!("{} {}", r.state, percent(r.p?))))
                    .collect();
                if !rows.is_empty() {
                    tooltip.push_str(&format!(": {}", rows.join(", ")));
                }
            }
            // #1445: a continuous node's mean and interval, or its value
            if let Some(dn) = nd.density.as_ref().filter(|d| !d.text().is_empty()) {
                tooltip.push_str(&format!(": {}", dn.text()));
            }
            // #1279: what a decision's policy chooses
            if let Some(p) = nd.states.as_ref().and_then(|st| st.policy.as_ref()) {
                tooltip.push_str(&format!(": {}", p.summary()));
            }
            if let Some(b) = &nd.badge {
                tooltip.push_str(&format!(" ({b})"));
            }
            // #1166: the note goes to the browser's node card (data-note), not
            // into the plain title
            let accent = nd
                .status
                .filter(|s| *s != Status::Neutral)
                .map(|s| s.color(t))
                .or_else(|| {
                    nd.category
                        .map(|c| match d.category_colors.get(c).copied().flatten() {
                            Some(lc) => lc.rgb(t),
                            None => t.color(c),
                        })
                });
            DrawNode {
                id: nd.id.clone(),
                shape: nd.shape.unwrap_or_default(),
                lines: p.lines[v].clone(),
                value: nd.fvalue.clone(),
                badge: nd
                    .badge
                    .clone()
                    .map(|b| (b, nd.status.map(|s| s.color(t)).unwrap_or(muted))),
                stroke: alarm
                    .map(|s| s.color(t))
                    .or(fg.as_ref().map(|f| f.line))
                    // #1275: a Bayesian network's outlines read (a
                    // deterministic node's double one)
                    .or(d.bayes_net().then(|| mix(t.colors.card, muted, 0.55)))
                    .unwrap_or(t.chart.line),
                accent,
                // #1166: the final belief as a curve over the node, a
                // colour of its own
                belief: nd.belief.as_ref().map(|b| (b.heights(b.its.len() - 1), t.color(v))),
                // #1172: the prior, faint behind it
                prior: nd.belief.as_ref().and_then(|b| b.prior_heights()).map(|h| (h, muted)),
                // #1275: a discrete node's states as bars, the prior behind
                // each; a node with evidence shaded
                states: nd.states.as_ref().filter(|st| st.policy.is_none()).map(|st| {
                    let rows = st
                        .rows
                        .iter()
                        .map(|r| graph::StateBar {
                            name: r.state.clone(),
                            p: r.p.unwrap_or(0.0),
                            prior: r.prior,
                            text: r.p.map(percent).unwrap_or_default(),
                            observed: st.observed() == Some(r.state.as_str()),
                            // #1276: the change since the evidence last
                            // changed (not on a node with a state set: the
                            // click itself)
                            was: r.was.filter(|_| st.observed().is_none()),
                        })
                        .collect();
                    (rows, t.color(0))
                }),
                // #1445: a continuous node's density, its interval, its value
                density: nd.density.as_ref().map(|dn| (dn.draw(), t.color(0))),
                fill: (nd
                    .states
                    .as_ref()
                    .is_some_and(|st| st.evidence.is_some() || st.kind.as_deref() == Some("observed"))
                    || nd.density.as_ref().is_some_and(|dn| dn.evidence.is_some()))
                .then(|| mix(t.colors.card, t.color(0), 0.16)),
                // #1279: a decision's policy as a table, the chosen
                // options tinted
                table: nd
                    .states
                    .as_ref()
                    .and_then(|st| st.policy.as_ref())
                    .map(|p| (p.table(), t.color(0))),
                // #1276: a hand on a node set by an intervention; #1278: X,
                // Y, M on a causal diagram's treatment, outcome, mediator
                icon: nd
                    .states
                    .as_ref()
                    .and_then(|st| {
                        if st.intervened() {
                            return Some(graph::NodeIcon::Hand);
                        }
                        match st.causal.as_deref()? {
                            "treatment" => Some(graph::NodeIcon::Letter('X')),
                            "outcome" => Some(graph::NodeIcon::Letter('Y')),
                            "mediator" => Some(graph::NodeIcon::Letter('M')),
                            _ => None,
                        }
                    })
                    // #1445: a continuous node set by an intervention
                    .or_else(|| {
                        nd.density
                            .as_ref()
                            .filter(|dn| dn.intervened())
                            .map(|_| graph::NodeIcon::Hand)
                    }),
                // #1278: a ring around a node in the adjustment set
                ring: nd
                    .states
                    .as_ref()
                    .filter(|st| st.causal.as_deref() == Some("adjust"))
                    .map(|_| t.color(0)),
                spark: (nd.spark.len() >= 2).then(|| {
                    (
                        nd.spark.clone(),
                        alarm.map(|s| s.color(t)).unwrap_or_else(|| t.color(0)),
                    )
                }),
                tooltip,
                attrs: vec![
                    attr("node", Some(nd.id.clone())),
                    attr("x", Some(nd.id.clone())),
                    attr("series", Some(nd.id.clone())),
                    attr("xtext", Some(nd.label.clone())),
                    attr("layer", Some(pn.layer.to_string())),
                    attr("order", Some(pn.order.to_string())),
                    attr("value", nd.value.map(|v| v.to_string())),
                    attr(
                        "vtext",
                        nd.value.map(|_| nd.fvalue.clone().unwrap_or_default()),
                    ),
                    attr("status", nd.status.map(|s| s.as_str().to_string())),
                    attr("badge", nd.badge.clone()),
                    // #1275: what the browser's card shows (states, evidence,
                    // the CPT)
                    attr(
                        "bn",
                        nd.states
                            .as_ref()
                            .map(|st| st.card.clone())
                            .or_else(|| nd.density.as_ref().map(|dn| dn.card.clone())),
                    ),
                    // #1276: how far its belief moved since the evidence
                    // last changed (Jensen–Shannon distance)
                    attr(
                        "moved",
                        nd.states
                            .as_ref()
                            .and_then(States::moved)
                            .map(|m| format!("{:.3}", m)),
                    ),
                ]
                .into_iter()
                // #1152: a factor graph's shaped node has no box for its
                // ::SPARKLINE — the tooltip draws it (data-spark), its first
                // and last value under it (data-trend)
                .chain(
                    d.factor_graph()
                        .then(|| {
                            let shaped = !matches!(nd.shape, None | Some(graph::NodeShape::Box));
                            let sp = (shaped && nd.spark.len() >= 2).then_some(&nd.spark);
                            let f = |v: f64| {
                                crate::format::format_number_l(
                                    v,
                                    crate::MetricFmt::Plain,
                                    &crate::format::Locale::default(),
                                )
                            };
                            [
                                attr("note", nd.note.clone()),
                                attr("influence", nd.belief.as_ref().and_then(|b| b.infl.clone())),
                                attr(
                                    "beliefs",
                                    nd.belief.as_ref().map(|b| {
                                        serde_json::json!({
                                            "its": b.its.iter().map(|t| t.0).collect::<Vec<_>>(),
                                            "h": (0..b.its.len()).map(|k| b.heights(k)).collect::<Vec<_>>(),
                                        })
                                        .to_string()
                                    }),
                                ),
                                attr("spark", sp.map(|s| J::from(s.clone()).to_string())),
                                attr(
                                    "trend",
                                    sp.map(|s| {
                                        format!(
                                            "{} → {} over {} values",
                                            f(s[0]),
                                            f(s[s.len() - 1]),
                                            s.len()
                                        )
                                    }),
                                ),
                            ]
                        })
                        .into_iter()
                        .flatten(),
                )
                .collect(),
            }
        })
        .collect();
    let mut style = GraphStyle {
        card: t.colors.card,
        band: t.colors.line,
        muted,
        heading: t.colors.heading,
        ink: t.colors.ink,
        class_prefix: "dp-".to_string(),
        // #1276: a node tinted by how far its belief moved
        moved: d.bayes_net().then(|| t.color(1)),
        ..Default::default()
    };
    // #1172: a factor graph in one hue, its labels as mathematics
    if let Some(f) = &fg {
        style.observed_fill = f.observed;
        style.variable_fill = f.tint;
        style.glyph_fill = Some(f.tint);
        style.glyph_ink = Some(f.line);
        style.math_font = Some(MATH_FONT.to_string());
    }
    let plot = graph::draw(
        &p.g,
        &d.lanes,
        &[],
        &nodes,
        &edges,
        &style,
        crate::void_theme(o),
    );
    draw_labels(d, p, plot, o)
        .render_svg_native_at(0.0, 0.0, pw, ph)
        .unwrap_or_default()
}

/// Render the diagram as a whole `<svg>` (or a nested fragment at `place`)
/// of `width` × `height`: the drawing scaled down to fit (never up) and
/// centred, with `data-diagram` (the direction) and `data-summary` on the
/// root and the text alternative as its `<desc>`.
pub(crate) fn render(
    d: &Diagram,
    place: Place,
    width: u32,
    height: u32,
    o: &RenderOptions,
) -> String {
    let t = &o.theme;
    let (w, h) = (width as f64, height as f64);
    let font = esc(&t.font.family);
    if d.nodes.is_empty() {
        let body = format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" dominant-baseline=\"middle\" font-family=\"{font}\" font-size=\"13\" fill=\"{}\">No data</text>",
            w / 2.0,
            h / 2.0,
            hex(t.chart.note)
        );
        return format!("{}{body}</svg>", svg_open(place, width, height));
    }
    let p = layout(d);
    let summary = summary(d, &p);
    let note = (d.total_nodes > d.nodes.len() || d.total_edges > d.edges.len()).then(|| {
        format!(
            "Showing the first {} of {} nodes and {} of {} edges",
            d.nodes.len(),
            d.total_nodes,
            d.edges.len(),
            d.total_edges
        )
    });
    // #1172: what the model learned, a line under the graph; #1276: what
    // the evidence did to a Bayesian network
    let lead = d
        .factor_graph()
        .then(|| learned(d))
        .flatten()
        .or_else(|| d.bayes_net().then(|| bn_story(d)).flatten());
    let note = match (lead, note) {
        (Some(l), Some(n)) => Some(format!("{l} {n}")),
        (l, n) => l.or(n),
    };
    // wrapped to the width (#1276: what the evidence did runs long), at
    // most three lines
    let note_lines: Vec<String> = note
        .as_deref()
        .map(|n| {
            let mut l = ggplot_rs::render::text::wrap_text(n, (w - 24.0).max(60.0), 11.0);
            if l.len() > 3 {
                l.truncate(3);
                l[2].push('…');
            }
            l
        })
        .unwrap_or_default();
    let note_h = if note_lines.is_empty() {
        0.0
    } else {
        4.0 + 14.0 * note_lines.len() as f64
    };
    // #1278: the edge legend, rows of (swatch, key), above the note
    let legend_rows = legend_rows(d, t, w);
    let note_h = note_h + 18.0 * legend_rows.len() as f64;
    // the drawing's own canvas: whole px, so a data unit stays a pixel
    let (pw, ph) = (p.w.ceil().max(1.0), p.h.ceil().max(1.0));
    let (aw, ah) = ((w - 4.0).max(10.0), (h - 4.0 - note_h).max(10.0));
    let s = (aw / pw).min(ah / ph).min(1.0);
    let s = (s * 1000.0).floor() / 1000.0;
    let tx = ((w - pw * s) / 2.0).max(0.0);
    let ty = ((h - note_h - ph * s) / 2.0).max(0.0);

    let mut out = svg_open(place, width, height);
    out.push_str(&format!(
        "<desc>{}</desc>",
        esc(&if d.factor_graph() || d.bayes_net() {
            format!("{summary}. Nodes: {}", steps_text(d, &p))
        } else {
            format!("Diagram: {summary}. Steps: {}", steps_text(d, &p))
        })
    ));
    out.push_str(&format!(
        "<g class=\"dp-diagram\" transform=\"translate({:.1},{:.1}) scale({})\" font-family=\"{font}\">",
        tx, ty, s
    ));
    out.push_str(&draw(d, &p, pw as u32, ph as u32, o));
    out.push_str("</g>");
    let n = note_lines.len();
    let below = if n == 0 { 0.0 } else { 4.0 + 14.0 * n as f64 };
    let rows_n = legend_rows.len();
    for (r, row) in legend_rows.iter().enumerate() {
        let y = h - below - 18.0 * (rows_n - r) as f64 + 9.0;
        let total: f64 = row.iter().map(|x| x.3).sum();
        let mut x = (w - total) / 2.0;
        out.push_str("<g class=\"dp-edge-legend\" aria-hidden=\"true\">");
        for (label, colour, dashed, width) in row {
            if let Some(c) = colour {
                out.push_str(&format!(
                    "<line x1=\"{:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"{}\" stroke-width=\"2.4\"{}/>",
                    x,
                    x + 18.0,
                    hex(*c),
                    if *dashed { " stroke-dasharray=\"5,3\"" } else { "" }
                ));
            }
            let tx = if colour.is_some() { x + 23.0 } else { x };
            out.push_str(&format!(
                "<text x=\"{tx:.1}\" y=\"{:.1}\" font-family=\"{font}\" font-size=\"11\" fill=\"{}\">{}</text>",
                y + 3.8,
                hex(if colour.is_some() { t.chart_label() } else { t.chart.note }),
                esc(label)
            ));
            x += width;
        }
        out.push_str("</g>");
    }
    for (k, line) in note_lines.iter().enumerate() {
        out.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"{font}\" font-size=\"11\" fill=\"{}\">{}</text>",
            w / 2.0,
            h - 5.0 - 14.0 * (n - 1 - k) as f64,
            hex(t.chart.note),
            esc(line)
        ));
    }
    out.push_str("</svg>");
    let mut out = with_root_attr(out, "data-summary", &summary);
    // motion (web/anim.js): steps keyed by node id, or along edges (#1152:
    // `e` the edge's data-edge, `d` -1 against it), the entrance mode
    let steps: Vec<J> = if d.messages.is_empty() {
        d.nodes
            .iter()
            .filter_map(|n| Some(serde_json::json!({ "k": n.id, "t": n.story.as_ref()? })))
            .collect()
    } else {
        d.messages
            .iter()
            .map(|m| {
                let e = &d.edges[m.edge];
                {
                    let mut o = serde_json::json!({
                        "e": format!("{}>{}", d.nodes[e.from].id, d.nodes[e.to].id),
                        "d": if m.back { -1 } else { 1 },
                        "t": m.text,
                    });
                    if let Some(i) = m.iteration {
                        o["i"] = J::from(i);
                    }
                    o
                }
            })
            .collect()
    };
    if !steps.is_empty() {
        out = with_root_attr(out, "data-story-by", "x");
        out = with_root_attr(out, "data-story", &J::Array(steps).to_string());
    }
    if let Some(a) = &d.animate {
        out = with_root_attr(out, "data-animate", a);
    }
    if d.tween {
        out = with_root_attr(out, "data-transition", "tween");
    }
    // the width (px) at which the drawing shows at its own size: a narrow
    // screen scrolls the panel sideways instead of shrinking the text.
    // For an extreme diagram/canvas aspect ratio `s` can floor to exactly
    // 0.0 (#149: case 373 of the spec fuzzer — a huge layout squeezed into a
    // clamped-to-32px canvas), and `w / 0.0` is a non-finite `data-fit`.
    // Fall back to the diagram's own (always-finite) unscaled width.
    let fit = if s > 0.0 { w / s } else { p.w };
    out = with_root_attr(out, "data-fit", &format!("{:.0}", fit));
    with_root_attr(out, "data-diagram", d.dir.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{render_with, Kind};

    fn s(v: &str) -> Value {
        Value::Str(v.into())
    }

    /// The inventory pipeline of inventory-rs#28: 7 stages, a loop
    /// calibrate → build.
    fn pipeline() -> Vec<Column> {
        let ids = [
            "ingest",
            "build",
            "step",
            "monitor",
            "calibrate",
            "recommend",
            "replay",
        ];
        let up = [
            "[]",
            "[\"ingest\",\"calibrate\"]",
            "[\"build\"]",
            "[\"step\",\"replay\"]",
            "[\"monitor\"]",
            "[\"step\"]",
            "[\"build\"]",
        ];
        vec![
            Column::new("c0", Role::Diagram, ids.iter().map(|i| s(i)).collect()),
            Column::new(
                "c1",
                Role::Label,
                [
                    "Ingest",
                    "Build twin",
                    "Step & project",
                    "Monitor drift",
                    "Calibrate",
                    "Recommend orders",
                    "Replay history",
                ]
                .iter()
                .map(|i| s(i))
                .collect(),
            ),
            Column::new(
                "c2",
                Role::Metric(MetricFmt::Compact),
                [10000.0, 9800.0, 9800.0, 412.0, 37.0, 1200.0, 9800.0]
                    .iter()
                    .map(|&v| Value::Float(v))
                    .collect(),
            ),
            Column::new("c3", Role::Upstream, up.iter().map(|i| s(i)).collect()),
        ]
    }

    #[test]
    fn parses_nodes_and_upstream_edges() {
        let d = Diagram::from_columns(&pipeline(), &Locale::default()).unwrap();
        assert_eq!(d.nodes.len(), 7);
        assert_eq!(d.edges.len(), 8);
        assert_eq!(d.nodes[1].fvalue.as_deref(), Some("9.8K"));
        assert!(d.problems.is_empty(), "{:?}", d.problems);
        let back: Vec<String> = d.back_edges().iter().map(|&k| d.edge_name(k)).collect();
        assert_eq!(back, ["Calibrate → Build twin"]);
    }

    #[test]
    fn no_diagram_column_is_none() {
        let cols = vec![Column::new(
            "c0",
            Role::Value(Kind::Bar),
            vec![Value::Float(1.0)],
        )];
        assert!(Diagram::from_columns(&cols, &Locale::default()).is_none());
    }

    #[test]
    fn edges_struct_list_merges_with_upstream() {
        let mut cols = pipeline();
        cols.push(Column::new(
            "c4",
            Role::Edges,
            vec![
                s(r#"[{"from":"ingest","to":"build","value":9800,"label":"9.8K records","style":"flow"},
                      {"source":"monitor","target":"calibrate","value":3},
                      {"from":"nowhere","to":"build"},
                      {"to":"x"}]"#),
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
            ],
        ));
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert_eq!(d.edges.len(), 8, "merged by (from, to)");
        let e = &d.edges[0];
        assert_eq!((e.from, e.to, e.style), (0, 1, EdgeStyle::Flow(false)));
        assert_eq!(e.label.as_deref(), Some("9.8K records"));
        let codes: Vec<&str> = d.problems.iter().map(|p| p.code).collect();
        assert_eq!(codes, ["diagram/bad-edges", "diagram/unknown-node"]);
    }

    /// #519: an embedded "\n" in an edge label (e.g. "5.4K\norders") is one
    /// `geom_text` row, drawn as two haloed `<text>` lines `size * 1.2` px
    /// apart (ggplot-rs 0.31.0's native multi-line layout, sipemu/
    /// ggplot-rs#249) — not the #229 hand-stacked row per line.
    #[test]
    fn multiline_edge_label_uses_native_line_breaks() {
        let mut cols = pipeline();
        cols.push(Column::new(
            "c4",
            Role::Edges,
            vec![
                s(r#"[{"from":"ingest","to":"build","value":5400,"label":"5.4K\norders","style":"flow"}]"#),
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
            ],
        ));
        let svg = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        let doc = roxmltree::Document::parse(&svg).expect("well-formed");
        let lines: Vec<_> = doc
            .descendants()
            .filter(|n| n.attribute("class") == Some("gg-mark gg-text dp-edge-label"))
            .collect();
        assert_eq!(lines.len(), 2, "one <text> per line, not a chip per line");
        assert_eq!(lines[0].text(), Some("5.4K"));
        assert_eq!(lines[1].text(), Some("orders"));
        // same x (centred on the midpoint), halo on every line, line height
        // exactly `size * 1.2` = 13.2px apart.
        let y0: f64 = lines[0].attribute("y").unwrap().parse().unwrap();
        let y1: f64 = lines[1].attribute("y").unwrap().parse().unwrap();
        assert_eq!(lines[0].attribute("x"), lines[1].attribute("x"));
        assert!((y1 - y0 - 13.2).abs() < 1e-6);
        for l in &lines {
            assert_eq!(l.attribute("stroke-width"), Some("4.00"), "halo");
            assert_eq!(l.attribute("aria-hidden"), Some("true"));
        }
    }

    #[test]
    fn problems_are_reported() {
        let cols = vec![
            Column::new("c0", Role::Diagram, vec![s("a"), s("a"), Value::Na, s("b")]),
            Column::new(
                "c1",
                Role::Upstream,
                vec![s("b"), Value::Na, Value::Na, s("a")],
            ),
            Column::new(
                "c2",
                Role::Direction,
                vec![s("down"), s("down"), s("down"), s("down")],
            ),
            Column::new(
                "c3",
                Role::Edges,
                vec![s("not json"), Value::Na, Value::Na, Value::Na],
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        let codes: Vec<&str> = d.problems.iter().map(|p| p.code).collect();
        assert_eq!(
            codes,
            [
                "diagram/bad-direction",
                "diagram/null-id",
                "diagram/duplicate-node",
                "diagram/bad-edges"
            ]
        );
    }

    #[test]
    fn limits_cut_and_report() {
        let n = MAX_NODES + 10;
        let cols = vec![
            Column::new(
                "c0",
                Role::Diagram,
                (0..n).map(|i| s(&format!("n{i}"))).collect(),
            ),
            Column::new(
                "c1",
                Role::Upstream,
                (0..n)
                    .map(|i| {
                        if i == 0 {
                            Value::Na
                        } else {
                            s(&format!("n{}", i - 1))
                        }
                    })
                    .collect(),
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert_eq!(d.nodes.len(), MAX_NODES);
        assert_eq!(d.total_nodes, n);
        assert!(d.problems.iter().any(|p| p.code == "diagram/too-large"));
        assert!(!d.problems.iter().any(|p| p.code == "diagram/unknown-node"));
        let svg = render_with(&cols, 800, 400, &RenderOptions::default()).unwrap();
        assert!(svg.contains("Showing the first 150 of 160 nodes"));
    }

    #[test]
    fn layout_runs_left_to_right_without_overlaps() {
        let d = Diagram::from_columns(&pipeline(), &Locale::default()).unwrap();
        let p = layout(&d);
        let x = |id: &str| p.nodes[d.nodes.iter().position(|n| n.id == id).unwrap()].cx;
        assert!(x("ingest") < x("build") && x("build") < x("step") && x("step") < x("monitor"));
        assert!(x("monitor") < x("calibrate"));
        for (i, a) in p.nodes.iter().enumerate() {
            for b in &p.nodes[i + 1..] {
                let apart = (a.cx - b.cx).abs() >= (a.w + b.w) / 2.0
                    || (a.cy - b.cy).abs() >= (a.h + b.h) / 2.0;
                assert!(apart, "nodes overlap");
            }
        }
        // every edge starts at its source's box and ends at its target's
        for (k, e) in d.edges.iter().enumerate() {
            let pts = &p.edges[k];
            let near = |pt: (f64, f64), v: usize| {
                let n = &p.nodes[v];
                (pt.0 - n.cx).abs() <= n.w / 2.0 + 0.5 && (pt.1 - n.cy).abs() <= n.h / 2.0 + 0.5
            };
            assert!(
                near(pts[0], e.from) && near(*pts.last().unwrap(), e.to),
                "edge {k}"
            );
        }
    }

    #[test]
    fn top_to_bottom_stacks_layers_vertically() {
        let mut cols = pipeline();
        cols.push(Column::new("c9", Role::Direction, vec![s("tb"); 7]));
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert_eq!(d.dir, Dir::TB);
        let p = layout(&d);
        assert!(p.nodes[0].cy < p.nodes[1].cy && p.nodes[1].cy < p.nodes[2].cy);
    }

    /// A 40-node random DAG: no crossings lost to chance — the output is a
    /// pure function of the rows (same SVG every time).
    #[test]
    fn deterministic() {
        let mut seed: u64 = 7;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        let n = 40;
        let mut up: Vec<Vec<String>> = vec![Vec::new(); n];
        for (i, u) in up.iter_mut().enumerate().skip(1) {
            for _ in 0..2 {
                let j = format!("\"v{}\"", next() % i);
                if !u.contains(&j) {
                    u.push(j);
                }
            }
        }
        let cols = vec![
            Column::new(
                "c0",
                Role::Diagram,
                (0..n).map(|i| s(&format!("v{i}"))).collect(),
            ),
            Column::new(
                "c1",
                Role::Upstream,
                up.iter()
                    .map(|u| s(&format!("[{}]", u.join(","))))
                    .collect(),
            ),
        ];
        let a = render_with(&cols, 1200, 700, &RenderOptions::default()).unwrap();
        for _ in 0..3 {
            assert_eq!(
                render_with(&cols, 1200, 700, &RenderOptions::default()).unwrap(),
                a
            );
        }
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.back_edges().is_empty());
        roxmltree::Document::parse(&a).expect("well-formed");
    }

    #[test]
    fn svg_carries_the_mark_contract_and_text_alternative() {
        let mut cols = pipeline();
        cols.push(Column::new(
            "c5",
            Role::Badge,
            ["ok", "ok", "ok", "alarm", "ok", "ok", "ok"]
                .iter()
                .map(|i| s(i))
                .collect(),
        ));
        let svg = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        assert!(svg.starts_with("<svg") && svg.contains(" data-diagram=\"LR\""));
        assert!(svg.contains(
            "data-node=\"build\" data-x=\"build\" data-series=\"build\" data-xtext=\"Build twin\""
        ));
        assert!(svg.contains("<title>Monitor drift: 412 (alarm)</title>"));
        assert!(svg.contains("data-edge=\"calibrate&gt;build\""));
        assert!(svg.contains(" data-back=\"1\""));
        assert!(svg.contains(
            "data-summary=\"7 steps in 5 stages, from Ingest to Recommend orders; 8 connections; 1 loop (Calibrate → Build twin); largest Ingest (10K)\""
        ));
        assert!(svg.contains("Steps: 1. Ingest (10K, ok) → Build twin."));
        assert!(svg.contains("data-status=\"bad\""));
        // a hostile label stays text
        let mut cols = pipeline();
        cols[1].values[0] = s("<script>alert(1)</script>");
        let svg = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        assert!(!svg.contains("<script>"));
        roxmltree::Document::parse(&svg).expect("well-formed");
    }

    /// #699: a ::COLORS level map pins a type's colour, whatever slot the
    /// rows give it; an unnamed type keeps the theme palette.
    #[test]
    fn colors_map_pins_category_colours() {
        let col =
            |n: &str, r: Role, v: &[&str]| Column::new(n, r, v.iter().map(|x| s(x)).collect());
        let cols = vec![
            col("id", Role::Diagram, &["a", "b", "c"]),
            col("k", Role::Category, &["stock", "supplier", "demand"]),
            col(
                "m",
                Role::GaugeColors,
                &["supplier:#123456; stock:bad", "", ""],
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.category_colors[0].is_some() && d.category_colors[1].is_some());
        assert!(d.category_colors[2].is_none());
        let svg = render_with(&cols, 600, 240, &RenderOptions::default()).unwrap();
        assert!(svg.contains("#123456"), "{svg}");
        let o = RenderOptions::default();
        let bad = crate::theme::hex(Status::Bad.color(&o.theme));
        assert!(
            svg.to_lowercase().contains(&bad.to_lowercase()),
            "stock → {bad}: {svg}"
        );
    }

    #[test]
    fn dark_theme_uses_its_own_card_colour() {
        let o = RenderOptions {
            theme: std::sync::Arc::new(
                crate::theme::resolve("dark")
                    .expect("dark theme")
                    .pick(crate::theme::Variant::Dark)
                    .clone(),
            ),
            ..RenderOptions::default()
        };
        let svg = render_with(&pipeline(), 900, 320, &o).unwrap();
        assert!(svg.contains(&format!("fill=\"{}\"", hex(o.theme.colors.card))));
        let light = render_with(&pipeline(), 900, 320, &RenderOptions::default()).unwrap();
        assert_ne!(svg, light);
    }

    #[test]
    fn badge_words_match_the_table_pills() {
        assert_eq!(badge_status("OK"), Some(Status::Good));
        assert_eq!(badge_status("on track"), Some(Status::Good));
        assert_eq!(badge_status("at-risk"), Some(Status::Warn));
        assert_eq!(badge_status("alarm"), Some(Status::Bad));
        assert_eq!(badge_status("Fehler"), Some(Status::Bad));
        assert_eq!(badge_status("rerun"), None);
    }

    /// #553: "late" is its own warning (amber), distinct from "failed"
    /// (red) — before this, both landed in the BAD bucket and a late node
    /// and a failed node were colour-identical in the diagram. "delayed"
    /// (already warn) and "late" share the warn colour, which is fine:
    /// they're both timing problems, as opposed to a hard failure.
    #[test]
    fn late_is_a_warning_not_a_failure() {
        assert_eq!(badge_status("late"), Some(Status::Warn));
        assert_eq!(badge_status("running late"), Some(Status::Warn));
        assert_eq!(badge_status("delayed"), Some(Status::Warn));
        assert_eq!(badge_status("failed"), Some(Status::Bad));
        assert_ne!(badge_status("late"), badge_status("failed"));
    }

    /// M2 motion: story steps keyed by node id, the entrance mode, edge
    /// styles from ::EDGES over a per-row ::LINESTYLE, and everything a step
    /// dims tagged with the node (`data-of`) or edge (`data-from`) it belongs to.
    #[test]
    fn motion_attributes() {
        let mut cols = pipeline();
        let story = |v: &[Option<&str>]| v.iter().map(|c| c.map_or(Value::Na, s)).collect();
        cols.push(Column::new(
            "c5",
            Role::Story,
            story(&[
                Some("Records arrive"),
                None,
                None,
                Some("Twins drift"),
                None,
                None,
                None,
            ]),
        ));
        cols.push(Column::new("c6", Role::Animate, vec![s("auto"); 7]));
        cols.push(Column::new(
            "c7",
            Role::LineStyle,
            story(&[
                None,
                Some("flow-dots"),
                None,
                None,
                None,
                None,
                Some("wobbly"),
            ]),
        ));
        cols.push(Column::new(
            "c8",
            Role::Edges,
            vec![
                s(r#"[{"from":"calibrate","to":"build","style":"dashed"}]"#),
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
            ],
        ));
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        let style = |f: &str, t: &str| {
            d.edges
                .iter()
                .find(|e| d.nodes[e.from].id == f && d.nodes[e.to].id == t)
                .unwrap()
                .style
        };
        assert_eq!(
            style("ingest", "build"),
            EdgeStyle::Dots(false),
            "the row's ::LINESTYLE"
        );
        assert_eq!(
            style("calibrate", "build"),
            EdgeStyle::Dashed,
            "::EDGES wins"
        );
        assert_eq!(style("build", "step"), EdgeStyle::Solid);
        let codes: Vec<&str> = d.problems.iter().map(|p| p.code).collect();
        assert_eq!(codes, ["diagram/bad-style"]);

        let svg = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        let root = &svg[..svg.find('>').unwrap()];
        assert!(root.contains(
            r#"data-story="[{&quot;k&quot;:&quot;ingest&quot;,&quot;t&quot;:&quot;Records arrive&quot;},{&quot;k&quot;:&quot;monitor&quot;,&quot;t&quot;:&quot;Twins drift&quot;}]""#
        ));
        assert!(root.contains(r#"data-story-by="x""#) && root.contains(r#"data-animate="auto""#));
        // the moving-dots edge: round-capped zero-length dashes and its
        // classes (beside ggplot-rs's own `gg-mark gg-line`)
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let find = |tag: &str, k: &str, v: &str| {
            doc.descendants()
                .find(|n| n.has_tag_name(tag) && n.attribute(k) == Some(v))
                .unwrap_or_else(|| panic!("no <{tag} {k}={v:?}>"))
        };
        let dots = find("polyline", "data-edge", "ingest>build");
        assert_eq!(dots.attribute("stroke-dasharray"), Some("0,10"));
        assert_eq!(dots.attribute("stroke-linecap"), Some("round"));
        let class = dots.attribute("class").unwrap();
        assert!(
            class.split(' ').any(|c| c == "dp-flow") && class.split(' ').any(|c| c == "dp-dots")
        );
        // a node's contents in one `data-of` group, every part inert
        let g = find("g", "data-of", "build");
        let parts: Vec<_> = g.children().filter(|n| n.is_element()).collect();
        assert!(parts.iter().any(|n| n.text() == Some("Build twin")));
        assert!(parts
            .iter()
            .all(|n| n.attribute("pointer-events") == Some("none")
                && n.attribute("aria-hidden") == Some("true")));
        // the arrowhead: tagged with its edge, hidden from screen readers
        let head = doc
            .descendants()
            .find(|n| {
                n.has_tag_name("polygon")
                    && n.attribute("data-part") == Some("arrow")
                    && n.attribute("data-from") == Some("ingest")
                    && n.attribute("data-to") == Some("build")
            })
            .expect("arrowhead");
        assert_eq!(head.attribute("aria-hidden"), Some("true"));
        // no story, no animate: no motion attributes
        let plain = render_with(&pipeline(), 900, 320, &RenderOptions::default()).unwrap();
        assert!(!plain.contains("data-story") && !plain.contains("data-animate"));
    }

    /// #1152: a factor graph's sentence names its kinds, layers and
    /// estimates, not "steps in stages".
    #[test]
    fn a_factor_graph_reads_as_one() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let cols = vec![
            Column::new("id", Role::Diagram, v(&["f", "t", "y", "c"])),
            Column::new("l", Role::Label, v(&["Beta", "θ", "y", "2"])),
            Column::new(
                "k",
                Role::Shape,
                v(&["factor", "variable", "data", "constant"]),
            ),
            Column::new("b", Role::Lane, v(&["param", "param", "obs", "param"])),
            Column::new(
                "m",
                Role::Metric(MetricFmt::Plain),
                vec![Value::Na, Value::Float(0.56), Value::Na, Value::Na],
            ),
            Column::new(
                "e",
                Role::Edges,
                vec![
                    s(
                        r#"[{"from": "f", "to": "t"}, {"from": "t", "to": "y"}, {"from": "c", "to": "f"}]"#,
                    ),
                    Value::Na,
                    Value::Na,
                    Value::Na,
                ],
            ),
        ];
        let svg = render_with(&cols, 600, 300, &RenderOptions::default()).unwrap();
        let sum = "Factor graph: 1 factor, 1 variable, 1 observed and 1 constant in 2 layers (param, obs); 3 connections; θ 0.56";
        assert!(
            svg.contains(&format!(r#"data-summary="{sum}""#)),
            "{}",
            &svg[..svg.find('>').unwrap()]
        );
        assert!(svg.contains(&format!("<desc>{sum}. Nodes: ")));
    }

    /// #1275: a Bayesian network — states as bars in the box (the
    /// observed one bold, its node shaded), the influence diagram's shapes,
    /// a directed layout (not a factor graph's bands), arcs with a width
    /// and a hover text of their own, the card's JSON on the box.
    #[test]
    fn a_bayes_net_draws_states_and_shapes() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let st = |states: &str, extra: &str| {
            s(&format!(
                r#"{{"kind": "chance", "states": [{states}]{extra}}}"#
            ))
        };
        let cols = vec![
            Column::new(
                "id",
                Role::Diagram,
                v(&["rain", "grass", "act", "cost", "either"]),
            ),
            Column::new(
                "l",
                Role::Label,
                v(&["Rain", "Wet grass", "Water?", "Cost", "Either"]),
            ),
            Column::new(
                "k",
                Role::Shape,
                v(&["chance", "chance", "decision", "utility", "double-box"]),
            ),
            Column::new(
                "b",
                Role::Belief,
                vec![
                    st(
                        r#"{"state": "yes", "p": 0.7079, "prior": 0.5}, {"state": "no", "p": 0.2921, "prior": 0.5}"#,
                        "",
                    ),
                    st(
                        r#"{"state": "yes", "p": 1.0, "prior": 0.65}, {"state": "no", "p": 0.0, "prior": 0.35}"#,
                        r#", "evidence": {"state": "yes", "mode": "observe"}"#,
                    ),
                    Value::Na,
                    Value::Na,
                    st(r#"{"state": "yes"}, {"state": "no"}"#, ""),
                ],
            ),
            Column::new(
                "e",
                Role::Edges,
                vec![
                    s(
                        r#"[{"from": "rain", "to": "grass", "value": 0.4, "width": 1.8, "style": "dashed", "tip": "strength 0.4"},
                            {"from": "act", "to": "cost"}, {"from": "grass", "to": "cost"}]"#,
                    ),
                    Value::Na,
                    Value::Na,
                    Value::Na,
                    Value::Na,
                ],
            ),
            Column::new("d", Role::Direction, v(&["TB", "", "", "", ""])),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.bayes_net() && !d.factor_graph(), "a network, directed");
        assert!(d.problems.is_empty(), "{:?}", d.problems);
        assert_eq!(d.nodes[1].states.as_ref().unwrap().observed(), Some("yes"));
        assert_eq!(d.edges[0].tip.as_deref(), Some("strength 0.4"));
        let svg = render_with(&cols, 900, 500, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        for want in [
            "dp-node-rect",
            "dp-node-diamond",
            "dp-node-double-box",
            "dp-node-state-bar",
            "dp-node-state-prior",
            ">71%<",
            ">100%<",
            "data-part=\"arrow\"",
            "<title>Rain → Wet grass: strength 0.4</title>",
            "<title>Rain: yes 71%, no 29%</title>",
            "stroke-width=\"1.80\"",
            "data-bn=\"{&quot;kind&quot;:&quot;chance&quot;",
        ] {
            assert!(svg.contains(want), "{want}");
        }
        let sum = "Given Wet grass, Rain rose from 50% to 71%. Bayesian network: 5 nodes, 3 arcs; evidence: Wet grass = yes; most likely: Rain yes (71%, prior 50%)";
        assert!(
            svg.contains(&format!(r#"data-summary="{sum}""#)),
            "{}",
            &svg[..svg.find('>').unwrap()]
        );
        // the observed node shaded: its box is not the card colour
        let fill_of = |id: &str| {
            let at = svg.find(&format!("data-node=\"{id}\"")).unwrap();
            let tag = &svg[svg[..at].rfind("<rect").unwrap()..at];
            tag.split("fill=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_string()
        };
        assert_ne!(fill_of("grass"), fill_of("rain"));
        // the states without beliefs: names, no bars' percentages
        assert!(svg.contains("data-xtext=\"Either\""));
    }

    /// #1276: interactive evidence — each state's change since the last
    /// one (`was`), the node tinted by how far it moved, an intervention's
    /// hand and its cut incoming arcs, and what the evidence did as a line
    /// under the graph (and the screen-reader text).
    /// #1278: a causal view — X / Y letters and a ring from the cards'
    /// `causal`, edge colours, a blocked bar and the edge legend with its
    /// caption; a twin network's story across the worlds.
    #[test]
    fn a_causal_view_rings_letters_blocked_edges_and_a_legend() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let card = |extra: &str| {
            s(&format!(
                r#"{{"states": [{{"state": "yes", "p": 0.5}}, {{"state": "no", "p": 0.5}}]{extra}}}"#
            ))
        };
        let cols = vec![
            Column::new("id", Role::Diagram, v(&["z", "x", "y"])),
            Column::new("l", Role::Label, v(&["Engaged", "Discount", "Renewed"])),
            Column::new(
                "b",
                Role::Belief,
                vec![
                    card(r#", "causal": "adjust""#),
                    card(r#", "causal": "treatment""#),
                    card(r#", "causal": "outcome""#),
                ],
            ),
            Column::new(
                "e",
                Role::Edges,
                vec![
                    s(
                        r##"[{"from": "z", "to": "x", "style": "dashed", "key": "back-door path, blocked", "caption": "SHD 2"},
                          {"from": "z", "to": "y", "style": "dashed", "blocked": true, "key": "back-door path, blocked"},
                          {"from": "x", "to": "y", "color": "accent", "key": "causal path"},
                          {"from": "y", "to": "x", "color": "#ff0000"}]"##,
                    ),
                    Value::Na,
                    Value::Na,
                ],
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.edges[1].marks.blocked && !d.edges[0].marks.blocked);
        assert_eq!(d.edges[2].marks.color, Some(EdgeColor::Slot(0)));
        assert!(matches!(d.edges[3].marks.color, Some(EdgeColor::Level(_))));
        assert_eq!(d.edge_caption.as_deref(), Some("SHD 2"));
        let o = RenderOptions::default();
        let svg = render_with(&cols, 700, 420, &o).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        for want in [
            "dp-node-ring",
            ">X<",
            ">Y<",
            "dp-edge-block",
            "data-blocked=\"1\"",
            "dp-edge-legend",
            ">back-door path, blocked<",
            ">causal path<",
            ">SHD 2<",
            "stroke=\"#FF0000\"",
        ] {
            assert!(
                svg.contains(want)
                    || svg
                        .to_ascii_uppercase()
                        .contains(&want.to_ascii_uppercase()),
                "{want}"
            );
        }
        // one legend entry per key
        assert_eq!(svg.matches(">back-door path, blocked<").count(), 1);
        let accent = hex(o.theme.color(0));
        assert!(
            svg.contains(&format!("stroke=\"{accent}\"")),
            "the causal path in the accent"
        );
    }

    #[test]
    fn a_twin_network_tells_what_the_change_did() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let cols = vec![
            Column::new("id", Role::Diagram, v(&["x", "y", "x*", "y*"])),
            Column::new(
                "l",
                Role::Label,
                v(&["Discount", "Renewed", "Discount", "Renewed"]),
            ),
            Column::new(
                "b",
                Role::Belief,
                vec![
                    s(
                        r#"{"world": "factual", "states": [{"state": "yes", "p": 1.0}, {"state": "no", "p": 0.0}], "evidence": {"state": "yes"}}"#,
                    ),
                    s(
                        r#"{"world": "factual", "states": [{"state": "yes", "p": 1.0}, {"state": "no", "p": 0.0}], "evidence": {"state": "yes"}}"#,
                    ),
                    s(
                        r#"{"world": "counterfactual", "states": [{"state": "yes", "p": 0.0}, {"state": "no", "p": 1.0}], "evidence": {"state": "no", "mode": "do"}}"#,
                    ),
                    s(
                        r#"{"world": "counterfactual", "states": [{"state": "yes", "p": 0.8}, {"state": "no", "p": 0.2}]}"#,
                    ),
                ],
            ),
            Column::new(
                "lane",
                Role::Lane,
                v(&[
                    "Factual world",
                    "Factual world",
                    "Counterfactual world",
                    "Counterfactual world",
                ]),
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert_eq!(
            twin_story(&d).as_deref(),
            Some("If Discount had been set to no: Renewed yes 80% (as it happened 100%).")
        );
        let svg = render_with(&cols, 700, 420, &RenderOptions::default()).unwrap();
        assert!(
            svg.contains("If Discount had been set to no"),
            "the line under the graph"
        );
    }

    #[test]
    fn a_bayes_net_shows_deltas_do_and_what_changed() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let cols = vec![
            Column::new(
                "id",
                Role::Diagram,
                v(&["cloudy", "sprinkler", "rain", "grass"]),
            ),
            Column::new(
                "l",
                Role::Label,
                v(&["Cloudy", "Sprinkler on", "Rain", "Wet grass"]),
            ),
            Column::new(
                "k",
                Role::Shape,
                v(&["chance", "chance", "chance", "chance"]),
            ),
            Column::new(
                "b",
                Role::Belief,
                vec![
                    s(
                        r#"{"states": [{"state": "yes", "p": 0.5, "prior": 0.5, "was": 0.5}, {"state": "no", "p": 0.5, "prior": 0.5, "was": 0.5}]}"#,
                    ),
                    s(
                        r#"{"states": [{"state": "yes", "p": 1.0, "prior": 0.3, "was": 0.43}, {"state": "no", "p": 0.0, "prior": 0.7, "was": 0.57}], "evidence": {"state": "yes", "mode": "do"}}"#,
                    ),
                    s(
                        r#"{"states": [{"state": "yes", "p": 0.32, "prior": 0.5, "was": 0.71}, {"state": "no", "p": 0.68, "prior": 0.5, "was": 0.29}]}"#,
                    ),
                    s(
                        r#"{"states": [{"state": "yes", "p": 1.0, "prior": 0.65, "was": 1.0}, {"state": "no", "p": 0.0, "prior": 0.35, "was": 0.0}], "evidence": {"state": "yes"}}"#,
                    ),
                ],
            ),
            Column::new(
                "e",
                Role::Edges,
                vec![
                    s(
                        r#"[{"from": "cloudy", "to": "sprinkler", "cut": true}, {"from": "cloudy", "to": "rain"},
                          {"from": "sprinkler", "to": "grass"}, {"from": "rain", "to": "grass"}]"#,
                    ),
                    Value::Na,
                    Value::Na,
                    Value::Na,
                ],
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.edges[0].cut && !d.edges[1].cut);
        assert!(d.nodes[1].states.as_ref().unwrap().intervened());
        let m = d.nodes[2].states.as_ref().unwrap().moved().unwrap();
        assert!(m > 0.2 && m < 0.5, "{m}");
        let svg = render_with(&cols, 900, 500, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        for want in [
            ">▼39<",
            ">▲39<",
            "dp-node-state-delta",
            "dp-node-icon",
            "dp-edge-cut",
            "data-cut=\"1\"",
            "data-moved=\"0.",
            "data-state=\"yes\"",
            "<title>Cloudy → Sprinkler on (cut: Sprinkler on is set by an intervention)</title>",
        ] {
            assert!(svg.contains(want), "{want}");
        }
        let story = "Given Sprinkler on set to yes and Wet grass, Rain fell from 50% to 32%. The last change moved Rain most: from 71% to 32%.";
        assert!(
            svg.contains(&format!("data-summary=\"{story} Bayesian network")),
            "{}",
            &svg[..svg.find('>').unwrap()]
        );
        assert!(
            svg.contains(&format!(">{story}</text>")),
            "the line under the graph"
        );
        // Cloudy did not move: no change shown, not tinted
        assert!(svg.contains("data-moved=\"0.000\""));
    }

    /// #1282: an arc whose direction the data can't tell is drawn without
    /// an arrowhead, marked, and named in the screen-reader text.
    #[test]
    fn a_bayes_net_draws_undirected_arcs_without_heads() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let st = r#"{"states": [{"state": "yes", "p": 0.5}, {"state": "no", "p": 0.5}]}"#;
        let cols = vec![
            Column::new("id", Role::Diagram, v(&["smoke", "lung", "dysp"])),
            Column::new(
                "l",
                Role::Label,
                v(&["Smoker", "Lung cancer", "Short of breath"]),
            ),
            Column::new("b", Role::Belief, vec![s(st), s(st), s(st)]),
            Column::new(
                "e",
                Role::Edges,
                vec![
                    s(
                        r#"[{"from": "smoke", "to": "lung", "undirected": true, "tip": "open"},
                          {"from": "lung", "to": "dysp", "label": "✓ dr-a"}]"#,
                    ),
                    Value::Na,
                    Value::Na,
                ],
            ),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.edges[0].undirected && !d.edges[1].undirected);
        let svg = render_with(&cols, 900, 500, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        assert!(svg.contains("data-undirected=\"1\""));
        // one arrowhead: the directed arc's
        assert_eq!(svg.matches("data-part=\"arrow\"").count(), 1, "{svg}");
        assert!(svg.contains(">✓ dr-a<"));
        assert!(
            svg.contains("Bayesian network: 3 nodes, 2 arcs; direction open: Smoker – Lung cancer"),
            "{}",
            &svg[..svg.find('>').unwrap()]
        );
    }

    #[test]
    fn percent_keeps_the_ends_apart() {
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.004), "<1%");
        assert_eq!(percent(0.5), "50%");
        assert_eq!(percent(0.996), ">99%");
        assert_eq!(percent(1.0), "100%");
    }

    /// #1172: what the model learned leads the sentence and shows under
    /// the graph; the prior is a dashed outline behind the belief.
    #[test]
    fn a_factor_graph_says_what_it_learned() {
        let v = |x: &[&str]| x.iter().map(|y| s(y)).collect::<Vec<_>>();
        let belief =
            r#"{"lo": -0.2, "hi": 1.0, "its": [[1, 0.56, 0.16]], "prior": [0.4, 0.2], "n": 4}"#;
        let cols = vec![
            Column::new("id", Role::Diagram, v(&["f", "t", "y"])),
            Column::new("l", Role::Label, v(&["Beta", "θ", "y"])),
            Column::new("k", Role::Shape, v(&["factor", "variable", "data"])),
            Column::new(
                "m",
                Role::Metric(MetricFmt::Plain),
                vec![Value::Na, Value::Float(0.56), Value::Na],
            ),
            Column::new("sd", Role::Badge, vec![Value::Na, s("± 0.16"), Value::Na]),
            Column::new("b", Role::Belief, vec![Value::Na, s(belief), Value::Na]),
            Column::new(
                "e",
                Role::Edges,
                vec![
                    s(r#"[{"from": "f", "to": "t"}, {"from": "t", "to": "y"}]"#),
                    Value::Na,
                    Value::Na,
                ],
            ),
        ];
        let svg = render_with(&cols, 600, 300, &RenderOptions::default()).unwrap();
        let lead = "After 4 observations, θ is 0.56 ± 0.16 (prior 0.4 ± 0.2).";
        assert!(
            svg.contains(&format!(r#"data-summary="{lead} Factor graph: "#)),
            "{}",
            &svg[..svg.find('>').unwrap()]
        );
        assert!(
            svg.contains(&format!(">{lead}</text>")),
            "the line under the graph"
        );
        assert!(svg.contains("dp-node-prior"), "the prior's outline");
    }

    /// #1152: `steps` on ::EDGES items become edge story steps, in their
    /// order across edges, with the direction.
    #[test]
    fn edge_steps_become_the_story() {
        let ids = vec![s("a"), s("b"), s("c")];
        let edges = r#"[{"from": "a", "to": "b", "steps": [{"n": 2, "t": "second", "dir": "back"}]},
                        {"from": "b", "to": "c", "steps": [{"n": 1, "t": "first"}]}]"#;
        let cols = vec![
            Column::new("id", Role::Diagram, ids),
            Column::new("e", Role::Edges, vec![s(edges), Value::Na, Value::Na]),
        ];
        let svg = render_with(&cols, 600, 240, &RenderOptions::default()).unwrap();
        let story = r#"data-story="[{&quot;e&quot;:&quot;b&gt;c&quot;,&quot;d&quot;:1,&quot;t&quot;:&quot;first&quot;},{&quot;e&quot;:&quot;a&gt;b&quot;,&quot;d&quot;:-1,&quot;t&quot;:&quot;second&quot;}]""#;
        assert!(svg.contains(story), "{}", &svg[..svg.find('>').unwrap()]);
    }

    /// Edges are as wide as what they carry (sqrt, 1.4–7 px) and take their
    /// health colour; `'tween'::TRANSITION` and the fit width reach the root.
    #[test]
    fn edge_width_health_and_tween() {
        let mut cols = pipeline();
        cols.push(Column::new(
            "c5",
            Role::Edges,
            vec![
                s(
                    r#"[{"from":"ingest","to":"build","value":10000,"status":"ok"},
                      {"from":"build","to":"step","value":2500,"status":"delayed"},
                      {"from":"step","to":"monitor","value":0,"status":"failed"}]"#,
                ),
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
            ],
        ));
        cols.push(Column::new("c6", Role::Transition, vec![s("tween"); 7]));
        let svg = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        let t = &RenderOptions::default().theme;
        let edge = |id: &str| {
            let i = svg.find(&format!("data-edge=\"{id}\"")).unwrap();
            let start = svg[..i].rfind("<polyline").unwrap();
            svg[start..i].to_lowercase() // ggplot-rs writes #RRGGBB
        };
        assert!(edge("ingest&gt;build").contains(r#"stroke-width="7.00""#));
        assert!(edge("build&gt;step").contains(r#"stroke-width="4.20""#));
        assert!(edge("build&gt;step").contains(&format!("stroke=\"{}\"", hex(t.colors.warning))));
        assert!(edge("step&gt;monitor").contains(r#"stroke-width="1.40""#));
        assert!(edge("step&gt;monitor").contains(&format!("stroke=\"{}\"", hex(t.colors.negative))));
        assert!(svg.contains(r#"data-status="bad""#));
        // an edge without a value keeps the hairline
        assert!(edge("monitor&gt;calibrate").contains(r#"stroke-width="1.60""#));
        let root = &svg[..svg.find('>').unwrap()];
        assert!(root.contains(r#"data-transition="tween""#) && root.contains(" data-fit=\""));
    }

    /// #149: a wide layout (many unconnected nodes, so none wrap into a
    /// second row) squeezed into a canvas clamped down to `MIN_DIM` used to
    /// floor the fit scale to exactly `0.0`, making `data-fit = w / 0.0`
    /// non-finite (fuzz case 373: `data-fit="inf"`). `data-fit` must always
    /// parse as a finite number, however degenerate the aspect ratio.
    #[test]
    fn data_fit_is_finite_for_a_degenerate_aspect_ratio() {
        let n = 40;
        let ids: Vec<Value> = (0..n).map(|i| s(&format!("n{i}"))).collect();
        let cols = vec![Column::new("c0", Role::Diagram, ids)];
        // width=1 is clamped up to MIN_DIM (32px): far too narrow for 40
        // unconnected nodes laid out side by side.
        let svg = render_with(&cols, 1, 640, &RenderOptions::default()).unwrap();
        let doc = roxmltree::Document::parse(&svg).expect("well-formed");
        let fit = doc.root_element().attribute("data-fit").unwrap();
        let v: f64 = fit.parse().unwrap();
        assert!(v.is_finite(), "data-fit=\"{fit}\" is not finite");
    }

    /// M3: swimlanes keep each lane's nodes in one band (bands do not
    /// overlap), `::XAXIS` pins a stage, `::XAXIS` + `::YAXIS` on every node
    /// places it, a sparkline sits in its box, `'flow-volume'` speeds up with
    /// the value.
    #[test]
    fn lanes_pins_sparklines_and_speed() {
        let lane = |v: &[&str]| v.iter().map(|x| s(x)).collect();
        let mut cols = pipeline();
        cols.push(Column::new(
            "c5",
            Role::Lane,
            lane(&["Data", "Twin", "Twin", "Twin", "Twin", "Stores", "Twin"]),
        ));
        cols.push(Column::new(
            "c6",
            Role::Value(Kind::Sparkline),
            vec![
                s("[1,3,2,5]"),
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
            ],
        ));
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert_eq!(d.lanes, ["Data", "Twin", "Stores"]);
        let p = layout(&d);
        assert_eq!(p.bands.len(), 3);
        for w in p.bands.windows(2) {
            assert!(w[0].4 <= w[1].2, "bands overlap: {:?}", p.bands);
        }
        for (v, nd) in d.nodes.iter().enumerate() {
            let (_, _, y0, _, y1) = p.bands[nd.lane.unwrap()];
            assert!(
                p.nodes[v].cy > y0 && p.nodes[v].cy < y1,
                "{} outside its lane",
                nd.id
            );
        }
        let svg = render_with(&cols, 900, 500, &RenderOptions::default()).unwrap();
        roxmltree::Document::parse(&svg).expect("well-formed");
        assert!(svg.contains(r#"data-lane="Stores""#));
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let spark = doc
            .descendants()
            .find(|n| {
                n.attribute("class")
                    .is_some_and(|c| c.split(' ').any(|c| c == "dp-node-spark"))
            })
            .expect("a sparkline");
        assert!(spark.has_tag_name("polyline"));
        assert_eq!(
            spark.parent().and_then(|g| g.attribute("data-of")),
            Some("ingest")
        );

        // ::XAXIS pins a stage: `step` forced to stage 4, an empty stage kept
        let mut cols = pipeline();
        let x = |v: usize| if v == 2 { Value::Float(4.0) } else { Value::Na };
        cols.push(Column::new("c7", Role::X, (0..7).map(x).collect()));
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        let p = layout(&d);
        assert_eq!(p.nodes[2].layer, 4);
        assert!(d.problems.is_empty(), "{:?}", d.problems);

        // ::XAXIS + ::YAXIS everywhere: drawn where placed, edges straight
        let xy = |v: &[f64]| v.iter().map(|&f| Value::Float(f)).collect();
        let cols = vec![
            Column::new("c0", Role::Diagram, lane(&["a", "b", "c"])),
            Column::new("c1", Role::X, xy(&[0.0, 2.0, 1.0])),
            Column::new("c2", Role::Y, xy(&[0.0, 0.0, 1.0])),
            Column::new("c3", Role::Upstream, vec![Value::Na, s("a"), s("a")]),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.explicit);
        let p = layout(&d);
        assert!(p.nodes[0].cx < p.nodes[2].cx && p.nodes[2].cx < p.nodes[1].cx);
        assert!(p.nodes[0].cy == p.nodes[1].cy && p.nodes[2].cy > p.nodes[0].cy);
        assert!(p.edges.iter().all(|e| e.len() == 2));
        // some nodes pinned in x and y: a note, laid out by stages
        let mut cols = cols;
        cols[2].values[2] = Value::Na;
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(!d.explicit && d.problems.iter().any(|p| p.code == "diagram/partial-pins"));

        // speed by volume
        let mut cols = pipeline();
        cols.push(Column::new(
            "c8",
            Role::Edges,
            vec![
                s(
                    r#"[{"from":"ingest","to":"build","value":100,"style":"flow-volume"},
                      {"from":"build","to":"step","value":1,"style":"flow-dots-volume"}]"#,
                ),
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
                Value::Na,
            ],
        ));
        let svg = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        // a speed bucket class (web/theme-base.css), no inline style
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let class = |id: &str| {
            doc.descendants()
                .find(|n| n.has_tag_name("polyline") && n.attribute("data-edge") == Some(id))
                .and_then(|n| n.attribute("class"))
                .unwrap()
                .to_string()
        };
        assert!(class("ingest>build").ends_with(" dp-flow flow-speed-1"));
        assert!(class("build>step").ends_with(" dp-flow dp-dots flow-speed-5"));
        assert!(!svg.contains("animation-duration"));
        assert_eq!(speed_class(0.5, 1.0), "flow-speed-2");
    }

    /// The points of each `<polyline data-edge>`, by edge.
    fn edge_points(svg: &str) -> Vec<(String, Vec<(f64, f64)>)> {
        let doc = roxmltree::Document::parse(svg).expect("well-formed");
        doc.descendants()
            .filter(|n| n.has_tag_name("polyline") && n.attribute("data-edge").is_some())
            .map(|n| {
                let pts = n
                    .attribute("points")
                    .unwrap()
                    .split_whitespace()
                    .map(|p| {
                        let (x, y) = p.split_once(',').unwrap();
                        (x.parse().unwrap(), y.parse().unwrap())
                    })
                    .collect();
                (n.attribute("data-edge").unwrap().to_string(), pts)
            })
            .collect()
    }

    /// The share of the drawn length that is neither horizontal nor vertical.
    fn slanted(svg: &str) -> f64 {
        let (mut all, mut off) = (0.0, 0.0);
        for (_, pts) in edge_points(svg) {
            for w in pts.windows(2) {
                let (dx, dy) = ((w[1].0 - w[0].0).abs(), (w[1].1 - w[0].1).abs());
                all += dx.hypot(dy);
                if dx > 0.05 && dy > 0.05 {
                    off += dx.hypot(dy);
                }
            }
        }
        off / all
    }

    #[test]
    fn edge_routing_orthogonal_turns_at_right_angles_and_keeps_the_marks() {
        let mut cols = pipeline();
        cols.push(Column::new(
            "c4",
            Role::Edges,
            vec![s(r#"[{"from":"ingest","to":"build","value":5400,"label":"5.4K orders","status":"delayed","style":"flow"}]"#)]
                .into_iter()
                .chain((1..7).map(|_| Value::Na))
                .collect(),
        ));
        let straight = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        cols.push(Column::new(
            "c9",
            Role::EdgeRouting,
            vec![s("orthogonal"); 7],
        ));
        for dir in ["LR", "TB"] {
            let mut cols = cols.clone();
            cols.push(Column::new("cd", Role::Direction, vec![s(dir); 7]));
            let svg = render_with(&cols, 900, 500, &RenderOptions::default()).unwrap();
            let edges = edge_points(&svg);
            assert_eq!(edges.len(), 8, "{dir}");
            // only the rounded corners (radius 6) are off the two axes
            assert!(slanted(&svg) < 0.15, "{dir}: {}", slanted(&svg));
            let doc = roxmltree::Document::parse(&svg).unwrap();
            let edge = doc
                .descendants()
                .find(|n| n.attribute("data-edge") == Some("ingest>build"))
                .unwrap();
            assert_eq!(edge.attribute("data-status"), Some("warn"));
            assert!(edge.attribute("class").unwrap().contains("dp-flow"));
            assert!(edge.children().any(|c| c.has_tag_name("title")));
            // one label, its own halo, tagged with its ends
            let labels: Vec<_> = doc
                .descendants()
                .filter(|n| n.text() == Some("5.4K orders") && n.is_text())
                .collect();
            assert_eq!(labels.len(), 1, "{dir}");
            assert!(svg.contains("dp-edge-label-box"), "{dir}");
            let text = labels[0].parent().unwrap();
            assert!(
                text.ancestors()
                    .any(|a| a.attribute("data-from") == Some("ingest"))
                    || text.attribute("data-from") == Some("ingest"),
                "{dir}"
            );
        }
        assert!(slanted(&straight) > 0.15, "{}", slanted(&straight));
    }

    #[test]
    fn edge_routing_stays_on_the_canvas_around_placed_boxes() {
        // three boxes in a row: a > c and c > a have to go round b, over the
        // outermost boxes
        let n = 3;
        let cols = vec![
            Column::new("c0", Role::Diagram, vec![s("a"), s("b"), s("c")]),
            Column::new(
                "c1",
                Role::X,
                (0..n).map(|i| Value::Float(i as f64)).collect(),
            ),
            Column::new("c2", Role::Y, vec![Value::Float(0.0); n]),
            Column::new(
                "c3",
                Role::Edges,
                vec![
                    s(
                        r#"[{"from":"a","to":"c","label":"over"},{"from":"c","to":"a","label":"back"}]"#
                    );
                    n
                ],
            ),
            Column::new("c4", Role::EdgeRouting, vec![s("orthogonal"); n]),
        ];
        let d = Diagram::from_columns(&cols, &Locale::default()).unwrap();
        assert!(d.explicit);
        let p = layout(&d);
        for &(x, y) in p.edges.iter().flatten() {
            assert!(
                x >= 4.0 && y >= 4.0 && x <= p.w - 4.0 && y <= p.h - 4.0,
                "{x},{y}"
            );
        }
        for (e, at) in d.edges.iter().zip(&p.labels) {
            let ((x, y), (w, h)) = (at.unwrap(), label_size(e.label.as_deref().unwrap()));
            assert!(x >= w / 2.0 && y >= h / 2.0 && x <= p.w - w / 2.0 && y <= p.h - h / 2.0);
        }
    }

    #[test]
    fn edge_routing_is_straight_by_default_and_reports_an_unknown_word() {
        let cols = pipeline();
        let plain = render_with(&cols, 900, 320, &RenderOptions::default()).unwrap();
        let mut named = cols.clone();
        named.push(Column::new("c9", Role::EdgeRouting, vec![s("straight"); 7]));
        assert_eq!(
            plain,
            render_with(&named, 900, 320, &RenderOptions::default()).unwrap()
        );
        let mut bad = cols;
        bad.push(Column::new("c9", Role::EdgeRouting, vec![s("curvy"); 7]));
        let d = Diagram::from_columns(&bad, &Locale::default()).unwrap();
        assert!(!d.orthogonal);
        assert_eq!(d.problems[0].code, "diagram/bad-routing");
    }
}
