//! Orthogonal edge routing (`::EDGE_ROUTING` `'orthogonal'`): every edge runs
//! horizontally and vertically, turns at right angles (rounded) and leaves
//! and enters its boxes square.
//!
//! The layered layout stays ggplot-rs's; only the edge points are replaced.
//! An edge leaves the side of its box that faces the flow, keeps the slot
//! the layout's dummy vertex gave it through each stage it passes, and turns
//! only in the gaps between stages, on a track of its own where two turns
//! would meet. Edges the layout does not run stage by stage (pinned or
//! hand-placed nodes) take the shortest right-angled way that clears every box.
//!
//! All routing is in flow coordinates `(a, c)`: `a` along the layers, `c`
//! across them — `(x, y)` left to right, `(y, x)` top to bottom.

use ggplot_rs::graph_layout::{GraphLayout, PlacedNode};

pub(super) type Pt = (f64, f64);

/// Corner radius (px); smaller where a segment is short.
pub(super) const RADIUS: f64 = 6.0;

/// Straight run out of the source box before the first turn.
const OUT_STUB: f64 = 10.0;
/// Straight run into the target box: the corner plus the arrowhead.
const IN_STUB: f64 = 22.0;
/// A layout slot is left for a nearer one when it costs this much extra way.
const DETOUR: f64 = 40.0;
/// Room between a slot and a box beside it, and between two slots.
const SLOT_BOX: f64 = 6.0;
const SLOT_GAP: f64 = 10.0;
/// Least room between two tracks, and where a track holds a label.
const TRACK: f64 = 10.0;
const LABEL_TRACK: f64 = 20.0;
/// The stub of an edge routed around boxes.
const STUB: f64 = 14.0;

#[derive(Clone, Copy, Debug)]
struct Rect {
    a0: f64,
    a1: f64,
    c0: f64,
    c1: f64,
}

impl Rect {
    fn of(n: &PlacedNode, lr: bool) -> Rect {
        let (a, c, along, across) = if lr {
            (n.cx, n.cy, n.w, n.h)
        } else {
            (n.cy, n.cx, n.h, n.w)
        };
        Rect {
            a0: a - along / 2.0,
            a1: a + along / 2.0,
            c0: c - across / 2.0,
            c1: c + across / 2.0,
        }
    }

    /// Does the axis-parallel segment `p`–`q` run through the box? Touching
    /// its border (a port) does not count.
    fn hit(&self, p: Pt, q: Pt) -> bool {
        let e = 0.6;
        p.0.min(q.0) < self.a1 - e
            && p.0.max(q.0) > self.a0 + e
            && p.1.min(q.1) < self.c1 - e
            && p.1.max(q.1) > self.c0 + e
    }
}

/// A side of a box, in flow coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    ALow,
    AHigh,
    CLow,
    CHigh,
}

/// One edge to route. `from` / `to` are the ends it is walked between: for a
/// layered edge `from` is the one in the lower layer, `flip` if that is the
/// edge's target (a loop running back).
struct Job {
    edge: usize,
    from: usize,
    to: usize,
    flip: bool,
    /// The layout's cross position in each layer between (its dummies).
    slots: Vec<f64>,
    /// The layout's gap after each layer it leaves.
    gaps: Vec<(f64, f64)>,
    layered: bool,
    sides: (Side, Side),
}

/// A cross run in the gap after a layer.
#[derive(Clone, Copy, Debug)]
struct Jog {
    job: usize,
    hop: usize,
    c_in: f64,
    c_out: f64,
}

impl Jog {
    fn span(&self) -> (f64, f64) {
        (self.c_in.min(self.c_out), self.c_in.max(self.c_out))
    }
}

/// What it costs for `i` to turn before `j` (nearer the source): crossings,
/// and — much worse — two runs along the same line.
fn cost(i: &Jog, j: &Jog) -> u32 {
    let within = |v: f64, (lo, hi): (f64, f64)| v > lo && v < hi;
    u32::from(within(j.c_in, i.span()))
        + u32::from(within(i.c_out, j.span()))
        + 100 * u32::from((i.c_out - j.c_in).abs() < 4.0)
}

/// Each jog's track in its gap: 0 turns first (nearest the source).
fn tracks(jogs: &[Jog]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..jogs.len()).collect();
    // edges moving down turn lowest-first, edges moving up highest-first
    order.sort_by(|&x, &y| {
        let key = |j: &Jog| {
            if j.c_out > j.c_in {
                (0, -j.c_in)
            } else {
                (1, j.c_in)
            }
        };
        let (a, b) = (key(&jogs[x]), key(&jogs[y]));
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    for _ in 0..order.len() {
        let mut swapped = false;
        for k in 1..order.len() {
            let (i, j) = (&jogs[order[k - 1]], &jogs[order[k]]);
            if cost(j, i) < cost(i, j) {
                order.swap(k - 1, k);
                swapped = true;
            }
        }
        if !swapped {
            break;
        }
    }
    // jogs that don't meet share a track
    let mut track = vec![0usize; jogs.len()];
    for k in 0..order.len() {
        let (lo_k, hi_k) = jogs[order[k]].span();
        track[order[k]] = order[..k]
            .iter()
            .filter(|&&p| {
                let (lo_p, hi_p) = jogs[p].span();
                lo_p < hi_k + 4.0 && lo_k < hi_p + 4.0
            })
            .map(|&p| track[p] + 1)
            .max()
            .unwrap_or(0);
    }
    track
}

/// One gap between two layers: what runs through it.
struct Gap {
    lo: f64,
    hi: f64,
    jogs: Vec<Jog>,
    track: Vec<usize>,
    /// The widest label wanted before the first turn, and after the last
    /// (left to right; top to bottom only says there is one).
    before: f64,
    after: f64,
}

impl Gap {
    fn count(&self) -> usize {
        self.track.iter().max().map_or(0, |m| m + 1)
    }

    /// The room kept before the first track and after the last.
    fn sides(&self, lr: bool) -> (f64, f64) {
        let room = |min: f64, label: f64| {
            if lr && label > 0.0 {
                min.max(label + 14.0)
            } else {
                min
            }
        };
        (room(OUT_STUB, self.before), room(IN_STUB, self.after))
    }

    /// The gap its tracks need (nothing without a turn).
    fn need(&self, lr: bool) -> f64 {
        if self.jogs.is_empty() {
            return 0.0;
        }
        let spacing = if !lr && self.before.max(self.after) > 0.0 {
            LABEL_TRACK
        } else {
            TRACK
        };
        let (near, far) = self.sides(lr);
        near + far + spacing * (self.count() + 1) as f64
    }

    /// The `a` of a track, the gap starting at `lo` and ending at `hi`.
    fn at(&self, track: usize, (lo, hi): (f64, f64), lr: bool) -> f64 {
        let (near, far) = self.sides(lr);
        let (x0, x1) = (lo + near, hi - far);
        half(x0 + (x1 - x0) * (track as f64 + 1.0) / (self.count() + 1) as f64)
    }
}

/// Widens gaps: every `a` past a gap's middle moves by what the gap gained.
struct Stretch(Vec<(f64, f64)>);

impl Stretch {
    fn a(&self, a: f64) -> f64 {
        a + self
            .0
            .iter()
            .filter(|(mid, _)| a > *mid)
            .map(|(_, by)| by)
            .sum::<f64>()
    }

    fn apply(&self, g: &mut GraphLayout, lr: bool) {
        let by = |x: f64, y: f64| if lr { (self.a(x), y) } else { (x, self.a(y)) };
        for n in &mut g.nodes {
            (n.cx, n.cy) = by(n.cx, n.cy);
        }
        for p in g.edges.iter_mut().flatten() {
            *p = by(p.0, p.1);
        }
        for b in &mut g.bands {
            (b.1, b.2) = by(b.1, b.2);
            (b.3, b.4) = by(b.3, b.4);
        }
        let total: f64 = self.0.iter().map(|x| x.1).sum();
        if lr {
            g.w += total;
        } else {
            g.h += total;
        }
    }
}

fn half(v: f64) -> f64 {
    (v * 2.0).round() / 2.0
}

/// `pts` without repeated points and points in the middle of a straight run.
fn simplify(pts: Vec<Pt>) -> Vec<Pt> {
    let mut out: Vec<Pt> = Vec::with_capacity(pts.len());
    for p in pts {
        if out.last() == Some(&p) {
            continue;
        }
        if out.len() >= 2 {
            let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
            if (a.0 == b.0 && b.0 == p.0) || (a.1 == b.1 && b.1 == p.1) {
                out.pop();
            }
        }
        out.push(p);
    }
    out
}

fn clear(pts: &[Pt], boxes: &[Rect]) -> bool {
    pts.windows(2)
        .all(|s| boxes.iter().all(|b| !b.hit(s[0], s[1])))
}

/// The port at offset `c` (or `a`) on a side of `r`.
fn port(r: &Rect, side: Side, at: f64) -> Pt {
    match side {
        Side::ALow => (r.a0, at),
        Side::AHigh => (r.a1, at),
        Side::CLow => (at, r.c0),
        Side::CHigh => (at, r.c1),
    }
}

fn mid(r: &Rect, side: Side) -> f64 {
    match side {
        Side::ALow | Side::AHigh => (r.c0 + r.c1) / 2.0,
        Side::CLow | Side::CHigh => (r.a0 + r.a1) / 2.0,
    }
}

fn outward(p: Pt, side: Side, by: f64) -> Pt {
    match side {
        Side::ALow => (p.0 - by, p.1),
        Side::AHigh => (p.0 + by, p.1),
        Side::CLow => (p.0, p.1 - by),
        Side::CHigh => (p.0, p.1 + by),
    }
}

/// The shortest right-angled way from `p` to `q` (stubs included) through no
/// box, with few bends and little running along edges already routed.
fn around(p: Pt, sp: Side, q: Pt, sq: Side, boxes: &[Rect], done: &[Vec<Pt>]) -> Option<Vec<Pt>> {
    let (s, t) = (outward(p, sp, STUB), outward(q, sq, STUB));
    let mut aa = vec![s.0, t.0, half((s.0 + t.0) / 2.0)];
    let mut cc = vec![s.1, t.1, half((s.1 + t.1) / 2.0)];
    for b in boxes {
        aa.extend([b.a0 - STUB, b.a1 + STUB]);
        cc.extend([b.c0 - STUB, b.c1 + STUB]);
    }
    let lo_a = boxes.iter().map(|b| b.a0).fold(f64::MAX, f64::min) - STUB;
    let lo_c = boxes.iter().map(|b| b.c0).fold(f64::MAX, f64::min) - STUB;
    for v in [&mut aa, &mut cc] {
        v.sort_by(f64::total_cmp);
        v.dedup();
    }
    aa.retain(|&a| a >= lo_a);
    cc.retain(|&c| c >= lo_c);
    let along = |x: f64, y: f64, lo: f64, hi: f64| (hi.min(x.max(y)) - lo.max(x.min(y))).max(0.0);
    let base = |path: &[Pt]| -> f64 {
        path.windows(2)
            .map(|w| (w[1].0 - w[0].0).abs() + (w[1].1 - w[0].1).abs())
            .sum::<f64>()
            + 30.0 * path.len() as f64
    };
    // on top of `base`: running along edges already routed
    let shared = |path: &[Pt]| -> f64 {
        let mut v = 0.0;
        for w in path.windows(2) {
            for d in done.iter().flat_map(|d| d.windows(2)) {
                let (x, y) = (w[0], w[1]);
                if x.1 == y.1 && d[0].1 == d[1].1 && (x.1 - d[0].1).abs() < 4.0 {
                    v += 4.0 * along(x.0, y.0, d[0].0.min(d[1].0), d[0].0.max(d[1].0));
                }
                if x.0 == y.0 && d[0].0 == d[1].0 && (x.0 - d[0].0).abs() < 4.0 {
                    v += 4.0 * along(x.1, y.1, d[0].1.min(d[1].1), d[0].1.max(d[1].1));
                }
            }
        }
        v
    };
    let mut best: Option<(f64, Vec<Pt>)> = None;
    let mut try_path = |middle: &[Pt]| {
        let mut path = vec![p, s];
        path.extend_from_slice(middle);
        path.extend([t, q]);
        // a stub doubled back over is not a way round
        let turns_back = path.windows(3).any(|w| {
            (w[1].0 - w[0].0) * (w[2].0 - w[1].0) < 0.0
                || (w[1].1 - w[0].1) * (w[2].1 - w[1].1) < 0.0
        });
        let path = simplify(path);
        // the cheap bound first: most ways are already longer than the best
        let least = base(&path);
        if !turns_back && best.as_ref().is_none_or(|b| least < b.0) && clear(&path, boxes) {
            let v = least + shared(&path);
            if best.as_ref().is_none_or(|b| v < b.0) {
                best = Some((v, path));
            }
        }
    };
    try_path(&[(t.0, s.1)]);
    try_path(&[(s.0, t.1)]);
    for &a in &aa {
        try_path(&[(a, s.1), (a, t.1)]);
    }
    for &c in &cc {
        try_path(&[(s.0, c), (t.0, c)]);
    }
    best.map(|b| b.1)
}

/// Which end of each edge has more room for its label: `true` at the source,
/// `false` at the target (the end that fewer edges share).
pub(super) fn label_at_source(ends: &[(usize, usize)]) -> Vec<bool> {
    ends.iter()
        .map(|&(u, v)| {
            let out = ends.iter().filter(|e| e.0 == u).count();
            let into = ends.iter().filter(|e| e.1 == v).count();
            out < into
        })
        .collect()
}

/// Is `c` a free slot through a layer: clear of its boxes and of the slots of
/// other edges?
fn free(c: f64, boxes: &[Rect], layers: &[usize], layer: usize, taken: &[(usize, f64)]) -> bool {
    boxes
        .iter()
        .zip(layers)
        .all(|(b, &l)| l != layer || c <= b.c0 - SLOT_BOX || c >= b.c1 + SLOT_BOX)
        && taken
            .iter()
            .all(|&(l, o)| l != layer || (c - o).abs() >= SLOT_GAP - 0.1)
}

/// The layout may give a long edge a slot far off its way (its dummy vertex
/// stays in its source's swimlane): take the nearest free way through each
/// layer instead. Returns the jobs moved.
fn shorten(jobs: &mut [Job], boxes: &[Rect], layers: &[usize]) -> Vec<bool> {
    let centre = |v: usize| (boxes[v].c0 + boxes[v].c1) / 2.0;
    let way = |from: f64, slots: &[f64], to: f64| {
        let (mut at, mut v) = (from, 0.0);
        for &c in slots.iter().chain(std::iter::once(&to)) {
            v += (c - at).abs();
            at = c;
        }
        v
    };
    let mut moved = vec![false; jobs.len()];
    for j in 0..jobs.len() {
        let job = &jobs[j];
        if !job.layered || job.slots.is_empty() {
            continue;
        }
        let (from, to) = (centre(job.from), centre(job.to));
        let old = way(from, &job.slots, to);
        if old - (to - from).abs() < DETOUR {
            continue;
        }
        let taken: Vec<(usize, f64)> = jobs
            .iter()
            .enumerate()
            .filter(|&(k, _)| k != j)
            .flat_map(|(_, o)| {
                let first = layers[o.from] + 1;
                o.slots
                    .iter()
                    .enumerate()
                    .map(move |(i, &c)| (first + i, c))
            })
            .collect();
        let mut at = from;
        let mut slots = Vec::with_capacity(job.slots.len());
        for (i, &kept) in job.slots.iter().enumerate() {
            let layer = layers[job.from] + 1 + i;
            let mut near = vec![at, to, kept];
            near.extend(
                (0..boxes.len())
                    .filter(|&q| layers[q] == layer)
                    .flat_map(|q| [boxes[q].c0 - SLOT_BOX, boxes[q].c1 + SLOT_BOX]),
            );
            near.extend(
                taken
                    .iter()
                    .filter(|t| t.0 == layer)
                    .flat_map(|t| [t.1 - SLOT_GAP, t.1 + SLOT_GAP]),
            );
            let cost = |c: f64| ((c - at).abs() + (to - c).abs(), (c - at).abs());
            let c = near
                .into_iter()
                .map(half)
                .filter(|&c| free(c, boxes, layers, layer, &taken))
                .min_by(|&x, &y| {
                    let (a, b) = (cost(x), cost(y));
                    a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
                })
                .unwrap_or(kept);
            slots.push(c);
            at = c;
        }
        if way(from, &slots, to) < old - DETOUR / 2.0 {
            jobs[j].slots = slots;
            moved[j] = true;
        }
    }
    moved
}

/// Each edge's right-angled points, source → target, in the layout's pixels.
/// `ends` are the edges' `(from, to)`, `labels` their label widths, `lr` the
/// direction, `explicit` a hand-placed layout. A gap between two layers too
/// narrow for its turns is widened in `g`.
pub(super) fn route(
    g: &mut GraphLayout,
    ends: &[(usize, usize)],
    labels: &[Option<f64>],
    lr: bool,
    explicit: bool,
) -> Vec<Vec<Pt>> {
    let flow = |p: Pt| if lr { p } else { (p.1, p.0) };
    let near_source = label_at_source(ends);
    let boxes: Vec<Rect> = g.nodes.iter().map(|n| Rect::of(n, lr)).collect();
    let layers: Vec<usize> = g.nodes.iter().map(|n| n.layer).collect();
    let layer = |v: usize| layers[v];

    let mut jobs: Vec<Job> = Vec::new();
    for (k, &(u, v)) in ends.iter().enumerate() {
        if u == v {
            continue; // a self-loop is right-angled already
        }
        let flip = layer(u) > layer(v);
        let (low, high) = if flip { (v, u) } else { (u, v) };
        let n = layer(high) - layer(low);
        let mut pts: Vec<Pt> = g.edges[k].iter().map(|&p| flow(p)).collect();
        if flip {
            pts.reverse();
        }
        let layered = !explicit && n >= 1 && pts.len() == 2 * n && boxes[low].a1 < boxes[high].a0;
        let job = if layered {
            let slots = (0..n - 1).map(|i| pts[1 + 2 * i].1).collect();
            let gaps = (0..n)
                .map(|i| {
                    let at = layer(low) + i;
                    let lo = (0..boxes.len())
                        .filter(|&q| layer(q) == at)
                        .map(|q| boxes[q].a1)
                        .fold(pts[2 * i].0, f64::max);
                    let hi = (0..boxes.len())
                        .filter(|&q| layer(q) == at + 1)
                        .map(|q| boxes[q].a0)
                        .fold(pts[2 * i + 1].0, f64::min);
                    (lo, hi)
                })
                .collect();
            Job {
                edge: k,
                from: low,
                to: high,
                flip,
                slots,
                gaps,
                layered,
                sides: (Side::AHigh, Side::ALow),
            }
        } else {
            let (a, b) = (&boxes[u], &boxes[v]);
            let sides = if b.a0 >= a.a1 + 2.0 * STUB {
                (Side::AHigh, Side::ALow)
            } else if a.a0 >= b.a1 + 2.0 * STUB {
                (Side::ALow, Side::AHigh)
            } else if b.c0 + b.c1 > a.c0 + a.c1 {
                (Side::CHigh, Side::CLow)
            } else {
                (Side::CLow, Side::CHigh)
            };
            Job {
                edge: k,
                from: u,
                to: v,
                flip: false,
                slots: Vec::new(),
                gaps: Vec::new(),
                layered,
                sides,
            }
        };
        jobs.push(job);
    }
    let moved = shorten(&mut jobs, &boxes, &layers);

    // ports: the ends that share a side spread along it, in the order of
    // where they go, so they neither overlap nor cross at the box
    type Ends = Vec<(f64, usize, bool)>;
    let mut groups: std::collections::BTreeMap<(usize, Side), Ends> = Default::default();
    for (j, job) in jobs.iter().enumerate() {
        let towards = |slot: Option<&f64>, other: usize, side: Side| {
            slot.copied().unwrap_or_else(|| mid(&boxes[other], side))
        };
        groups.entry((job.from, job.sides.0)).or_default().push((
            towards(job.slots.first(), job.to, job.sides.0),
            j,
            true,
        ));
        groups.entry((job.to, job.sides.1)).or_default().push((
            towards(job.slots.last(), job.from, job.sides.1),
            j,
            false,
        ));
    }
    let mut at: Vec<(f64, f64)> = vec![(0.0, 0.0); jobs.len()];
    let mut alone: Vec<(bool, bool)> = vec![(false, false); jobs.len()];
    for ((node, side), mut list) in groups {
        list.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let r = &boxes[node];
        let len = match side {
            Side::ALow | Side::AHigh => r.c1 - r.c0,
            _ => r.a1 - r.a0,
        };
        let m = list.len();
        let span = (len * 0.7).min(16.0 * (m - 1) as f64);
        for (i, &(_, j, first)) in list.iter().enumerate() {
            let off = if m > 1 {
                -span / 2.0 + span * i as f64 / (m - 1) as f64
            } else {
                0.0
            };
            let v = half(mid(r, side) + off);
            if first {
                at[j].0 = v;
                alone[j].0 = m == 1;
            } else {
                at[j].1 = v;
                alone[j].1 = m == 1;
            }
        }
    }
    // a port with a side to itself lines up with where the edge comes from,
    // if the box reaches there: one straight run instead of a small step
    for (j, job) in jobs.iter().enumerate() {
        if !job.layered {
            continue;
        }
        let reaches = |v: usize, c: f64| c >= boxes[v].c0 + 8.0 && c <= boxes[v].c1 - 8.0;
        let next = job.slots.first().copied().unwrap_or(at[j].1);
        if alone[j].0 && reaches(job.from, next) {
            at[j].0 = next;
        }
        let prev = job.slots.last().copied().unwrap_or(at[j].0);
        if alone[j].1 && reaches(job.to, prev) {
            at[j].1 = prev;
        }
    }

    // a moved edge runs straight out of (into) its port where that is free
    for j in 0..jobs.len() {
        if !moved[j] {
            continue;
        }
        let taken: Vec<(usize, f64)> = jobs
            .iter()
            .enumerate()
            .filter(|&(k, _)| k != j)
            .flat_map(|(_, o)| {
                let first = layer(o.from) + 1;
                o.slots
                    .iter()
                    .enumerate()
                    .map(move |(i, &c)| (first + i, c))
            })
            .collect();
        let first = layer(jobs[j].from) + 1;
        let n = jobs[j].slots.len();
        for (port, order) in [
            (at[j].0, (0..n).collect::<Vec<_>>()),
            (at[j].1, (0..n).rev().collect()),
        ] {
            let start = jobs[j].slots[order[0]];
            if (start - port).abs() >= DETOUR {
                continue;
            }
            for i in order {
                if jobs[j].slots[i] != start || !free(port, &boxes, &layers, first + i, &taken) {
                    break;
                }
                jobs[j].slots[i] = port;
            }
        }
    }

    // the turns, gap by gap
    let waypoints = |j: usize| -> Vec<f64> {
        let mut w = vec![at[j].0];
        w.extend(&jobs[j].slots);
        w.push(at[j].1);
        w
    };
    let mut gaps: std::collections::BTreeMap<usize, Gap> = Default::default();
    for (j, job) in jobs.iter().enumerate() {
        if !job.layered {
            continue;
        }
        let w = waypoints(j);
        for (hop, &(lo, hi)) in job.gaps.iter().enumerate() {
            let gap = gaps.entry(layer(job.from) + hop).or_insert(Gap {
                lo,
                hi,
                jogs: Vec::new(),
                track: Vec::new(),
                before: 0.0,
                after: 0.0,
            });
            gap.lo = gap.lo.max(lo);
            gap.hi = gap.hi.min(hi);
            if w[hop] != w[hop + 1] {
                // a longer edge's label finds room on a longer run of its own
                if job.gaps.len() == 1 {
                    let label = labels[job.edge].unwrap_or(0.0);
                    // `flip` walks the edge from its target
                    if near_source[job.edge] != job.flip {
                        gap.before = gap.before.max(label);
                    } else {
                        gap.after = gap.after.max(label);
                    }
                }
                gap.jogs.push(Jog {
                    job: j,
                    hop,
                    c_in: w[hop],
                    c_out: w[hop + 1],
                });
            }
        }
    }
    let mut widen = Vec::new();
    for gap in gaps.values_mut() {
        gap.track = tracks(&gap.jogs);
        let by = (gap.need(lr) - (gap.hi - gap.lo)).ceil();
        if by > 0.0 {
            widen.push(((gap.lo + gap.hi) / 2.0, by));
        }
    }
    let stretch = Stretch(widen);
    let mut turn: std::collections::HashMap<(usize, usize), f64> = Default::default();
    for gap in gaps.values() {
        let bounds = (stretch.a(gap.lo), stretch.a(gap.hi));
        for (jog, &t) in gap.jogs.iter().zip(&gap.track) {
            turn.insert((jog.job, jog.hop), gap.at(t, bounds, lr));
        }
    }
    stretch.apply(g, lr);
    let boxes: Vec<Rect> = g.nodes.iter().map(|n| Rect::of(n, lr)).collect();

    let mut out: Vec<Vec<Pt>> = g
        .edges
        .iter()
        .map(|e| e.iter().map(|&p| flow(p)).collect())
        .collect();
    let mut done: Vec<Vec<Pt>> = Vec::new();
    let mut rest: Vec<usize> = Vec::new();
    for (j, job) in jobs.iter().enumerate() {
        if !job.layered {
            rest.push(j);
            continue;
        }
        let w = waypoints(j);
        let mut pts = vec![port(&boxes[job.from], Side::AHigh, w[0])];
        for hop in 0..job.gaps.len() {
            if let Some(&a) = turn.get(&(j, hop)) {
                pts.extend([(a, w[hop]), (a, w[hop + 1])]);
            }
        }
        pts.push(port(&boxes[job.to], Side::ALow, w[w.len() - 1]));
        let mut pts = simplify(pts);
        if !clear(&pts, &boxes) {
            rest.push(j);
            continue;
        }
        done.push(pts.clone());
        if job.flip {
            pts.reverse();
        }
        out[job.edge] = pts;
    }
    for j in rest {
        let job = &jobs[j];
        let p = port(&boxes[job.from], job.sides.0, at[j].0);
        let q = port(&boxes[job.to], job.sides.1, at[j].1);
        let mut pts = around(p, job.sides.0, q, job.sides.1, &boxes, &done)
            // boxes placed on top of each other: no way round, one corner
            .unwrap_or_else(|| simplify(vec![p, (q.0, p.1), q]));
        done.push(pts.clone());
        if job.flip {
            pts.reverse();
        }
        out[job.edge] = pts;
    }
    for pts in &mut out {
        for p in pts.iter_mut() {
            *p = flow(*p);
        }
    }
    out
}

/// The corners of a right-angled line rounded (a quadratic curve, as points).
pub(super) fn rounded(pts: &[Pt], radius: f64) -> Vec<Pt> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let len = |a: Pt, b: Pt| (b.0 - a.0).hypot(b.1 - a.1);
    let mut out = vec![pts[0]];
    for w in pts.windows(3) {
        let (a, p, b) = (w[0], w[1], w[2]);
        let (la, lb) = (len(a, p), len(p, b));
        let r = radius.min(la / 2.0).min(lb / 2.0);
        if r < 1.0 {
            out.push(p);
            continue;
        }
        let from = (p.0 + (a.0 - p.0) / la * r, p.1 + (a.1 - p.1) / la * r);
        let to = (p.0 + (b.0 - p.0) / lb * r, p.1 + (b.1 - p.1) / lb * r);
        for i in 0..=5 {
            let t = i as f64 / 5.0;
            let q = |s: f64, m: f64, e: f64| {
                (1.0 - t) * (1.0 - t) * s + 2.0 * (1.0 - t) * t * m + t * t * e
            };
            out.push((q(from.0, p.0, to.0), q(from.1, p.1, to.1)));
        }
    }
    out.push(pts[pts.len() - 1]);
    out.dedup_by(|a, b| len(*a, *b) < 0.05);
    out
}

/// A label spot's rank, best first: boxes, arrowheads and labels it covers;
/// other edges it covers; set beside its line; short of room on its run; not
/// on the run at the roomier end; -length; off centre.
type Score = (u32, usize, u32, u32, u32, f64, f64);

/// Where each label goes: on a run of its edge, clear of the boxes, of the
/// labels before it and of other edges wherever a run allows; `sizes` is each
/// edge's label box `(w, h)`, `at_source` the end to prefer (`None`: the
/// longest run). Short edges, with the fewest places to go, choose first.
pub(super) fn place_labels(
    routes: &[Vec<Pt>],
    sizes: &[Option<(f64, f64)>],
    at_source: &[Option<bool>],
    nodes: &[PlacedNode],
) -> Vec<Option<Pt>> {
    let card = |c: Pt, w: f64, h: f64| Rect {
        a0: c.0 - w / 2.0,
        a1: c.0 + w / 2.0,
        c0: c.1 - h / 2.0,
        c1: c.1 + h / 2.0,
    };
    // the boxes and arrowheads, then each label as it is placed
    let mut taken: Vec<Rect> = nodes.iter().map(|n| Rect::of(n, true)).collect();
    taken.extend(
        routes
            .iter()
            .filter_map(|r| r.last())
            .map(|&p| card(p, 16.0, 12.0)),
    );
    let length = |r: &[Pt]| -> f64 {
        r.windows(2)
            .map(|s| (s[1].0 - s[0].0).abs() + (s[1].1 - s[0].1).abs())
            .sum()
    };
    let mut order: Vec<usize> = (0..routes.len()).collect();
    order.sort_by(|&a, &b| {
        length(&routes[a])
            .total_cmp(&length(&routes[b]))
            .then(a.cmp(&b))
    });
    let mut out: Vec<Option<Pt>> = vec![None; routes.len()];
    for k in order {
        let Some((w, h)) = sizes.get(k).copied().flatten() else {
            continue;
        };
        let pts = &routes[k];
        let mut best: Option<(Score, Pt)> = None;
        for (i, s) in pts.windows(2).enumerate() {
            let (p, q) = (s[0], s[1]);
            let flat = p.1 == q.1;
            let len = (q.0 - p.0).abs() + (q.1 - p.1).abs();
            let short = u32::from(len < if flat { w + 8.0 } else { h + 8.0 });
            let away = u32::from(match at_source.get(k).copied().flatten() {
                Some(true) => i != 0,
                Some(false) => i + 2 != pts.len(),
                None => false,
            });
            for t in [0.5, 0.4, 0.6, 0.3, 0.7, 0.2, 0.8, 0.1, 0.9] {
                let on = (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
                // on the line; else just above / below or left / right of it
                let off = if flat { h / 2.0 + 2.0 } else { w / 2.0 + 4.0 };
                for (beside, by) in [(0, 0.0), (1, -off), (1, off)] {
                    let c = if flat {
                        (on.0, on.1 + by)
                    } else {
                        (on.0 + by, on.1)
                    };
                    let b = card(c, w, h);
                    // cards keep a little air between them
                    let air = card(c, w + 6.0, h + 2.0);
                    let over =
                        |o: &Rect| air.a0 < o.a1 && air.a1 > o.a0 && air.c0 < o.c1 && air.c1 > o.c0;
                    let overlaps = taken.iter().filter(|o| over(o)).count() as u32;
                    let crossed = routes
                        .iter()
                        .enumerate()
                        .filter(|&(j, r)| j != k && r.windows(2).any(|s| b.hit(s[0], s[1])))
                        .count();
                    let key = (
                        overlaps,
                        crossed,
                        beside,
                        short,
                        away,
                        -len,
                        (t - 0.5f64).abs(),
                    );
                    if best.as_ref().is_none_or(|x| key < x.0) {
                        best = Some((key, c));
                    }
                }
            }
        }
        out[k] = best.map(|b| b.1);
        if let Some(c) = out[k] {
            taken.push(card(c, w, h));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ggplot_rs::graph_layout::{layered, Direction, GraphEdge, GraphNode, LayeredParams};

    /// An erpl-adt lineage: a source, two loads, two stores (one edge skips
    /// the loads), a provider and two queries, plus a loop back.
    const EDGES: [(usize, usize); 11] = [
        (0, 1),
        (0, 2),
        (0, 3),
        (1, 3),
        (2, 3),
        (3, 5),
        (4, 5),
        (5, 6),
        (5, 7),
        (0, 5),
        (6, 1),
    ];
    const LANES: [usize; 8] = [0, 1, 1, 2, 2, 3, 4, 4];

    fn graph(dir: Direction, lanes: usize) -> GraphLayout {
        let nodes: Vec<GraphNode> = LANES
            .iter()
            .enumerate()
            .map(|(i, &l)| GraphNode {
                w: if i % 2 == 0 { 120.0 } else { 90.0 },
                h: 52.0,
                lane: (lanes > 0).then_some(l),
                pin: (None, None),
            })
            .collect();
        let edges: Vec<GraphEdge> = EDGES
            .iter()
            .map(|&(from, to)| GraphEdge {
                from,
                to,
                label_w: None,
            })
            .collect();
        layered(
            &nodes,
            &edges,
            &LayeredParams {
                direction: dir,
                lanes,
                ..Default::default()
            },
        )
    }

    fn routed(dir: Direction, lanes: usize) -> (GraphLayout, Vec<Vec<Pt>>) {
        let mut g = graph(dir, lanes);
        let r = route(
            &mut g,
            &EDGES,
            &[None; EDGES.len()],
            dir == Direction::LeftRight,
            false,
        );
        (g, r)
    }

    const CASES: [(Direction, usize); 4] = [
        (Direction::LeftRight, 0),
        (Direction::LeftRight, 5),
        (Direction::TopBottom, 0),
        (Direction::TopBottom, 5),
    ];

    fn on_border(n: &PlacedNode, p: Pt) -> bool {
        let (dx, dy) = ((p.0 - n.cx).abs(), (p.1 - n.cy).abs());
        let (w, h) = (n.w / 2.0, n.h / 2.0);
        ((dx - w).abs() < 0.6 && dy <= h) || ((dy - h).abs() < 0.6 && dx <= w)
    }

    #[test]
    fn every_segment_is_axis_parallel_and_ends_on_its_boxes() {
        for (dir, lanes) in CASES {
            let (g, r) = routed(dir, lanes);
            for (k, pts) in r.iter().enumerate() {
                let (u, v) = EDGES[k];
                for s in pts.windows(2) {
                    assert!(
                        s[0].0 == s[1].0 || s[0].1 == s[1].1,
                        "{dir:?}/{lanes} edge {k}: {pts:?}"
                    );
                }
                assert!(on_border(&g.nodes[u], pts[0]), "edge {k} start {pts:?}");
                assert!(
                    on_border(&g.nodes[v], pts[pts.len() - 1]),
                    "edge {k} end {pts:?}"
                );
            }
        }
    }

    #[test]
    fn no_segment_runs_through_a_box_and_the_canvas_holds_all() {
        for (dir, lanes) in CASES {
            let (g, r) = routed(dir, lanes);
            let boxes: Vec<Rect> = g.nodes.iter().map(|n| Rect::of(n, true)).collect();
            for (k, pts) in r.iter().enumerate() {
                assert!(clear(pts, &boxes), "{dir:?}/{lanes} edge {k}: {pts:?}");
                for &(x, y) in pts {
                    assert!((0.0..=g.w).contains(&x) && (0.0..=g.h).contains(&y));
                }
            }
        }
    }

    #[test]
    fn no_two_edges_run_along_the_same_line_or_closer_than_a_track() {
        for (dir, lanes) in CASES {
            let (_, r) = routed(dir, lanes);
            for (i, a) in r.iter().enumerate() {
                for (j, b) in r.iter().enumerate().skip(i + 1) {
                    for s in a.windows(2) {
                        for t in b.windows(2) {
                            for flat in [true, false] {
                                let f = |p: Pt| if flat { p } else { (p.1, p.0) };
                                let (s0, s1, t0, t1) = (f(s[0]), f(s[1]), f(t[0]), f(t[1]));
                                if s0.1 != s1.1 || t0.1 != t1.1 || (s0.1 - t0.1).abs() >= 7.5 {
                                    continue;
                                }
                                let shared = s0.0.max(s1.0).min(t0.0.max(t1.0))
                                    - s0.0.min(s1.0).max(t0.0.min(t1.0));
                                assert!(
                                    shared <= 0.5,
                                    "{dir:?}/{lanes} edges {i} and {j} share {shared}px: {a:?} {b:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn edges_at_one_side_get_ports_of_their_own() {
        for (dir, lanes) in CASES {
            let (_, r) = routed(dir, lanes);
            let starts: Vec<Pt> = [0, 1, 2, 9].iter().map(|&k| r[k][0]).collect();
            for i in 0..starts.len() {
                for j in i + 1..starts.len() {
                    let d = (starts[i].0 - starts[j].0).hypot(starts[i].1 - starts[j].1);
                    assert!(d >= 4.0, "{dir:?}/{lanes}: {starts:?}");
                }
            }
        }
    }

    #[test]
    fn the_last_run_is_long_enough_for_the_arrowhead() {
        for (dir, lanes) in CASES {
            let (_, r) = routed(dir, lanes);
            for (k, pts) in r.iter().enumerate() {
                let round = rounded(pts, RADIUS);
                let (a, b) = (round[round.len() - 2], round[round.len() - 1]);
                let last = (b.0 - a.0).hypot(b.1 - a.1);
                assert!(last >= 7.0, "{dir:?}/{lanes} edge {k}: {last}");
                assert!(a.0 == b.0 || a.1 == b.1, "square into the box: {pts:?}");
            }
        }
    }

    #[test]
    fn unlayered_edges_go_round_the_box_between() {
        // three boxes in one row, hand-placed: a → c must pass b
        let node = |cx: f64| PlacedNode {
            cx,
            cy: 100.0,
            w: 60.0,
            h: 40.0,
            layer: 0,
            order: 0,
        };
        let mut g = GraphLayout {
            w: 500.0,
            h: 200.0,
            nodes: vec![node(50.0), node(200.0), node(350.0)],
            edges: vec![vec![(80.0, 100.0), (320.0, 100.0)]],
            back: vec![false],
            routed: vec![false],
            layers: 1,
            bands: Vec::new(),
        };
        let r = route(&mut g, &[(0, 2)], &[None], true, true);
        let boxes: Vec<Rect> = g.nodes.iter().map(|n| Rect::of(n, true)).collect();
        assert!(clear(&r[0], &boxes), "{:?}", r[0]);
        assert!(r[0].len() > 2);
        assert!(r[0]
            .windows(2)
            .all(|s| s[0].0 == s[1].0 || s[0].1 == s[1].1));
    }

    #[test]
    fn corners_round_and_shrink_with_short_segments() {
        let r = rounded(&[(0.0, 0.0), (20.0, 0.0), (20.0, 4.0), (40.0, 4.0)], 6.0);
        assert_eq!((r[0], r[r.len() - 1]), ((0.0, 0.0), (40.0, 4.0)));
        assert!(!r.contains(&(20.0, 0.0)), "the corner is cut: {r:?}");
        // the short run is shared by both corners: radius 2
        assert!(
            r.contains(&(18.0, 0.0)) && r.contains(&(20.0, 2.0)),
            "{r:?}"
        );
    }

    #[test]
    fn labels_sit_on_the_longest_run_clear_of_each_other() {
        // two edges on the same spot get spots of their own
        let same = vec![vec![(0.0, 0.0), (200.0, 0.0)]; 2];
        let at = place_labels(&same, &[Some((40.0, 16.0)); 2], &[None; 2], &[]);
        let (a, b) = (at[0].unwrap(), at[1].unwrap());
        assert!(
            (a.0 - b.0).abs() >= 40.0 || (a.1 - b.1).abs() >= 16.0,
            "{at:?}"
        );
        let routes = vec![
            vec![(0.0, 0.0), (30.0, 0.0), (30.0, 20.0), (200.0, 20.0)],
            vec![(0.0, 60.0), (30.0, 60.0), (30.0, 40.0), (200.0, 40.0)],
        ];
        let at = place_labels(&routes, &[Some((40.0, 16.0)); 2], &[None; 2], &[]);
        let (a, b) = (at[0].unwrap(), at[1].unwrap());
        assert_eq!(a, (115.0, 20.0));
        assert_eq!(b, (115.0, 40.0));
    }

    #[test]
    fn a_label_leaves_the_crowded_end_and_covers_no_other_edge() {
        // two edges into one port side, 14px apart on their last turns
        let routes = vec![
            vec![(0.0, 0.0), (90.0, 0.0), (90.0, 100.0), (120.0, 100.0)],
            vec![(0.0, 50.0), (104.0, 50.0), (104.0, 116.0), (120.0, 116.0)],
        ];
        let size = Some((60.0, 16.0));
        let at = place_labels(&routes, &[size; 2], &[Some(true); 2], &[]);
        // both right after their source, on the line
        assert_eq!((at[0].unwrap().1, at[1].unwrap().1), (0.0, 50.0), "{at:?}");
        for (k, c) in at.iter().enumerate() {
            let c = c.unwrap();
            let card = Rect {
                a0: c.0 - 30.0,
                a1: c.0 + 30.0,
                c0: c.1 - 8.0,
                c1: c.1 + 8.0,
            };
            assert!(
                !routes[1 - k].windows(2).any(|s| card.hit(s[0], s[1])),
                "{at:?}"
            );
        }
        assert_eq!(label_at_source(&[(0, 2), (1, 2)]), [true, true]);
        assert_eq!(label_at_source(&[(0, 1), (0, 2)]), [false, false]);
    }

    #[test]
    fn a_long_edge_takes_the_free_way_not_a_far_slot() {
        // a → c past b, the layout's slot far below them
        let node = |cx: f64, cy: f64, layer: usize| PlacedNode {
            cx,
            cy,
            w: 60.0,
            h: 40.0,
            layer,
            order: 0,
        };
        let mut g = GraphLayout {
            w: 500.0,
            h: 500.0,
            nodes: vec![
                node(40.0, 100.0, 0),
                node(160.0, 200.0, 1),
                node(280.0, 100.0, 2),
            ],
            edges: vec![vec![
                (70.0, 100.0),
                (130.0, 400.0),
                (190.0, 400.0),
                (250.0, 100.0),
            ]],
            back: vec![false],
            routed: vec![false],
            layers: 3,
            bands: Vec::new(),
        };
        let r = route(&mut g, &[(0, 2)], &[None], true, false);
        assert_eq!(r[0], [(70.0, 100.0), (250.0, 100.0)]);
    }
}
