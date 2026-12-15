//! A report's ```` ```{diagram} ```` block (#1516 S5): a flowchart written
//! as Mermaid writes one, laid out in layers by ggplot-rs
//! (`graph_layout::layered`, as `::DIAGRAM`) into the slide's boxes and
//! arrows — so PowerPoint (native shapes and connectors), the PDF slides,
//! the Reports page and the HTML deck all draw it.
//!
//! ~~~text
//! ```{diagram}
//! flowchart LR
//! call[Customer calls] --> triage{Known issue?}
//! triage -->|yes| fix(Fix it)
//! triage -.->|no| expert((Expert))
//! ```
//! ~~~
//!
//! `flowchart` / `graph` with `LR` (default) or `TD` / `TB`; nodes `id`,
//! `id[text]`, `id(text)` / `id([text])` (round), `id((text))` (ellipse),
//! `id{text}` (diamond), text optionally in quotes; edges `-->`, `---`,
//! `==>`, `-.->` (dashed), a label as `-->|label|` or `-- label -->`;
//! chains (`a --> b --> c`), `&` (`a & b --> c`), `;` between statements,
//! `%%` comments. The fence's attributes: `left=` `top=` `width=`
//! `height=` the area it fills (default: the slide's content area), and
//! `fill=` `line=` `color=` `size=` for every box.

use super::{length, Arrow, Attrs, Shape, Shapes};
use ggplot_rs::graph_layout::{layered, Direction, GraphEdge, GraphNode, LayeredParams};

/// The default area (fractions of the slide): the content area under a
/// slide's title.
const AREA: (f64, f64, f64, f64) = (0.054, 0.24, 0.892, 0.68);

#[derive(Debug, Default, Clone)]
struct Node {
    id: String,
    text: Option<String>,
    kind: Option<&'static str>,
}

#[derive(Debug, Default, Clone)]
struct Edge {
    from: String,
    to: String,
    label: Option<String>,
    dashed: bool,
}

/// One node reference at the start of `s` (`id`, `id[text]`, …), and the
/// rest of `s`.
fn node(s: &str) -> Option<(Node, &str)> {
    let s = s.trim_start();
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    let (id, rest) = s.split_at(end);
    let mut n = Node {
        id: id.to_string(),
        ..Default::default()
    };
    // the longest opener first
    for (open, close, kind) in [
        ("((", "))", "ellipse"),
        ("([", "])", "round"),
        ("[", "]", "rect"),
        ("(", ")", "round"),
        ("{", "}", "diamond"),
    ] {
        if let Some(r) = rest.strip_prefix(open) {
            let k = r.find(close)?;
            let t = r[..k].trim();
            let t = t
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .unwrap_or(t);
            n.text = Some(t.to_string());
            n.kind = Some(kind);
            return Some((n, &r[k + close.len()..]));
        }
    }
    Some((n, rest))
}

/// An edge operator at the start of `s`: (dashed, label) and the rest.
fn edge_op(s: &str) -> Option<((bool, Option<String>), &str)> {
    let s = s.trim_start();
    // `-- label -->` / `-. label .->`
    for (open, close, dashed) in [("-- ", "-->", false), ("-. ", ".->", true)] {
        if let Some(r) = s.strip_prefix(open) {
            if let Some(k) = r.find(close) {
                let label = r[..k].trim().to_string();
                return Some((
                    (dashed, Some(label).filter(|l| !l.is_empty())),
                    &r[k + close.len()..],
                ));
            }
        }
    }
    let ops = [
        ("-.->", true),
        ("-->", false),
        ("==>", false),
        ("---", false),
    ];
    let (op, dashed) = ops.iter().find(|(o, _)| s.starts_with(o))?;
    let mut rest = &s[op.len()..];
    let mut label = None;
    if let Some(r) = rest.strip_prefix('|') {
        if let Some(k) = r.find('|') {
            label = Some(r[..k].trim().to_string()).filter(|l| !l.is_empty());
            rest = &r[k + 1..];
        }
    }
    Some(((*dashed, label), rest))
}

/// Nodes joined by `&` at the start of `s`.
fn group(s: &str) -> Option<(Vec<Node>, &str)> {
    let (n, mut rest) = node(s)?;
    let mut out = vec![n];
    while let Some(r) = rest.trim_start().strip_prefix('&') {
        let (n, r) = node(r)?;
        out.push(n);
        rest = r;
    }
    Some((out, rest))
}

/// Parse the block: its direction, nodes (first mention order, a later
/// text or shape wins) and edges; what it can't read becomes a warning.
fn parse(src: &str, warnings: &mut Vec<String>) -> (Direction, Vec<Node>, Vec<Edge>) {
    let mut dir = Direction::LeftRight;
    let mut nodes: Vec<Node> = Vec::new();
    let mut edges = Vec::new();
    let add = |n: &Node, nodes: &mut Vec<Node>| match nodes.iter_mut().find(|m| m.id == n.id) {
        Some(m) => {
            if n.text.is_some() {
                m.text = n.text.clone();
                m.kind = n.kind;
            }
        }
        None => nodes.push(n.clone()),
    };
    for stmt in src.lines().flat_map(|l| l.split(';')) {
        let s = stmt.split("%%").next().unwrap_or("").trim();
        if s.is_empty() {
            continue;
        }
        let head = s.split_whitespace().next().unwrap_or("");
        if head == "flowchart" || head == "graph" {
            dir = match s.split_whitespace().nth(1).unwrap_or("LR") {
                "TD" | "TB" => Direction::TopBottom,
                "LR" => Direction::LeftRight,
                other => {
                    warnings.push(format!(
                        "report/diagram: direction {other} (LR, TD or TB) — drawn LR"
                    ));
                    Direction::LeftRight
                }
            };
            continue;
        }
        if [
            "classDef",
            "class",
            "style",
            "linkStyle",
            "subgraph",
            "end",
            "click",
        ]
        .contains(&head)
        {
            warnings.push(format!(
                "report/diagram: `{head}` lines are not supported — `{s}` left out"
            ));
            continue;
        }
        let Some((mut from, mut rest)) = group(s) else {
            warnings.push(format!("report/diagram: can't read `{s}`"));
            continue;
        };
        for n in &from {
            add(n, &mut nodes);
        }
        let mut ok = true;
        while !rest.trim().is_empty() {
            let Some(((dashed, label), r)) = edge_op(rest) else {
                ok = false;
                break;
            };
            let Some((to, r)) = group(r) else {
                ok = false;
                break;
            };
            for n in &to {
                add(n, &mut nodes);
            }
            for a in &from {
                for b in &to {
                    edges.push(Edge {
                        from: a.id.clone(),
                        to: b.id.clone(),
                        label: label.clone(),
                        dashed,
                    });
                }
            }
            from = to;
            rest = r;
        }
        if !ok {
            warnings.push(format!(
                "report/diagram: can't read `{s}` (from `{}`)",
                rest.trim()
            ));
        }
    }
    (dir, nodes, edges)
}

/// A box's size (px on the 1280 × 720 reference slide) for its text at
/// `pt` points: one line up to ~22 characters, then wrapped.
fn size_of(text: &str, kind: &str, pt: f64) -> (f64, f64) {
    let px = pt * 96.0 / 72.0;
    let char_w = px * 0.55;
    let chars = text.chars().count().max(1) as f64;
    let w = (chars * char_w + 36.0).clamp(130.0, 280.0);
    let lines = (chars * char_w / (w - 36.0)).ceil().max(1.0);
    let h = lines * px * 1.3 + 30.0;
    match kind {
        "diamond" => (w * 1.35, h * 1.6),
        "ellipse" => (w * 1.4, h * 1.35),
        _ => (w, h),
    }
}

/// The block's boxes and arrows (`attrs`: the fence's attributes), ids
/// prefixed with `prefix` so two diagrams on one slide don't share boxes.
pub fn diagram(attrs: &Attrs, src: &str, prefix: &str, warnings: &mut Vec<String>) -> Shapes {
    let (dir, nodes, edges) = parse(src, warnings);
    if nodes.is_empty() {
        warnings.push("report/diagram: no nodes".into());
        return Shapes::default();
    }
    let pt = attrs
        .get("size")
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(16.0);
    let len = |k: &str, h: bool, d: f64| attrs.get(k).and_then(|v| length(v, h)).unwrap_or(d);
    let area = (
        len("left", true, AREA.0),
        len("top", false, AREA.1),
        len("width", true, AREA.2),
        len("height", false, AREA.3),
    );
    let kinds: Vec<&str> = nodes.iter().map(|n| n.kind.unwrap_or("rect")).collect();
    let texts: Vec<String> = nodes
        .iter()
        .map(|n| n.text.clone().unwrap_or_else(|| n.id.clone()))
        .collect();
    let gnodes: Vec<GraphNode> = texts
        .iter()
        .zip(&kinds)
        .map(|(t, k)| {
            let (w, h) = size_of(t, k, pt);
            GraphNode {
                w,
                h,
                ..Default::default()
            }
        })
        .collect();
    let index = |id: &str| nodes.iter().position(|n| n.id == id);
    let gedges: Vec<GraphEdge> = edges
        .iter()
        .filter_map(|e| {
            Some(GraphEdge {
                from: index(&e.from)?,
                to: index(&e.to)?,
                // room between the layers, more for a label
                label_w: Some(
                    e.label
                        .as_ref()
                        .map_or(48.0, |l| l.chars().count() as f64 * pt * 0.75 + 24.0),
                ),
            })
        })
        .collect();
    let g = layered(
        &gnodes,
        &gedges,
        &LayeredParams {
            direction: dir,
            margin: 0.0,
            ..Default::default()
        },
    );
    // into the area, never larger than drawn (a small chart stays its size)
    // and centred in it
    let (aw, ah) = (area.2 * 1280.0, area.3 * 720.0);
    let k = (aw / g.w.max(1.0)).min(ah / g.h.max(1.0)).min(1.25);
    let (ox, oy) = (
        area.0 * 1280.0 + (aw - g.w * k) / 2.0,
        area.1 * 720.0 + (ah - g.h * k) / 2.0,
    );
    if k < 0.6 {
        warnings.push(format!(
            "report/diagram: shrunk to {:.0} % to fit its area — split it or give it more room",
            k * 100.0
        ));
    }
    let col = |key: &str| attrs.get(key).and_then(super::colour);
    let shapes = nodes
        .iter()
        .zip(&g.nodes)
        .zip(texts)
        .zip(&kinds)
        .map(|(((n, p), text), kind)| Shape {
            id: format!("{prefix}{}", n.id),
            x: Some((ox + (p.cx - p.w / 2.0) * k) / 1280.0),
            y: Some((oy + (p.cy - p.h / 2.0) * k) / 720.0),
            w: Some(p.w * k / 1280.0),
            h: Some(p.h * k / 720.0),
            text,
            kind: kind.to_string(),
            fill: col("fill"),
            line: col("line"),
            color: col("color"),
            size: Some((pt * k.min(1.0)).max(10.0)),
            ..Default::default()
        })
        .collect();
    Shapes {
        shapes,
        arrows: edges
            .into_iter()
            .filter(|e| index(&e.from).is_some() && index(&e.to).is_some())
            .map(|e| Arrow {
                from: format!("{prefix}{}", e.from),
                to: format!("{prefix}{}", e.to),
                label: e.label,
                color: None,
                dashed: e.dashed,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mermaid_flowcharts() {
        let mut w = Vec::new();
        let (dir, nodes, edges) = parse(
            "flowchart TD\n  call[Customer calls] --> triage{Known issue?}\n  triage -->|yes| fix(Fix it)\n  triage -.->|no| expert((Expert)) %% the rare case\n  fix & expert --> done; done[\"Closed\"]\n  style done fill:#f00",
            &mut w,
        );
        assert_eq!(dir, Direction::TopBottom);
        let ids: Vec<(&str, Option<&str>, Option<&str>)> = nodes
            .iter()
            .map(|n| (n.id.as_str(), n.text.as_deref(), n.kind))
            .collect();
        assert_eq!(
            ids,
            [
                ("call", Some("Customer calls"), Some("rect")),
                ("triage", Some("Known issue?"), Some("diamond")),
                ("fix", Some("Fix it"), Some("round")),
                ("expert", Some("Expert"), Some("ellipse")),
                ("done", Some("Closed"), Some("rect")),
            ]
        );
        let es: Vec<(&str, &str, Option<&str>, bool)> = edges
            .iter()
            .map(|e| (e.from.as_str(), e.to.as_str(), e.label.as_deref(), e.dashed))
            .collect();
        assert_eq!(
            es,
            [
                ("call", "triage", None, false),
                ("triage", "fix", Some("yes"), false),
                ("triage", "expert", Some("no"), true),
                ("fix", "done", None, false),
                ("expert", "done", None, false),
            ]
        );
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("`style`"), "{w:?}");
        // `-- label -->` and chains
        let (_, _, edges) = parse("a -- ok --> b --> c", &mut w);
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].label.as_deref(), Some("ok"));
    }

    #[test]
    fn lays_out_inside_its_area() {
        let mut w = Vec::new();
        let sh = diagram(
            &super::super::attrs("{fill=accent}"),
            "flowchart LR\na[Start] --> b{Check} -->|ok| c(Done)\nb -->|no| a",
            "d1-",
            &mut w,
        );
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(sh.shapes.len(), 3);
        assert_eq!(sh.arrows.len(), 3);
        assert_eq!(sh.arrows[1].from, "d1-b");
        for s in &sh.shapes {
            let (x, y, ww, hh) = (s.x.unwrap(), s.y.unwrap(), s.w.unwrap(), s.h.unwrap());
            assert!(
                x >= AREA.0 - 1e-9 && x + ww <= AREA.0 + AREA.2 + 1e-9,
                "{s:?}"
            );
            assert!(
                y >= AREA.1 - 1e-9 && y + hh <= AREA.1 + AREA.3 + 1e-9,
                "{s:?}"
            );
            assert_eq!(s.fill.as_deref(), Some("accent"));
        }
        // left to right: the layers go along x
        let x = |id: &str| sh.shapes.iter().find(|s| s.id == id).unwrap().x.unwrap();
        assert!(x("d1-a") < x("d1-b") && x("d1-b") < x("d1-c"));
        assert_eq!(sh.shapes[1].kind, "diamond");
    }
}
