//! A story as a paginated PDF (#1468 R3): `dashboard report.md out.pdf`.
//!
//! The CLI runs the story as for its static page and collects a [`Doc`]:
//! the title block, parts and sections, prose (the Markdown's HTML as a node
//! tree), charts as SVG and tables as text. [`Doc::json`] hands it to a
//! Typst template (`report.typ`) as data — text stays text, so nothing in a
//! report is ever read as Typst markup — and [`pdf`] (feature `pdf`)
//! typesets it in-process with its own fonts only (`duckext/fonts/`).

use crate::dashboard::TableText;
use serde_json::{json, Value};

/// The width the CLI draws a PDF's charts at, in px: the A4 text column
/// (16 cm) at a size where their 11–12 px text reads as about 8.5 pt.
pub const PDF_PX: u32 = 600;

/// A KPI tile's drawing in a PDF, in px: three to a row (its height grows
/// with its label).
pub const KPI_PX: (u32, u32) = (190, 96);

/// One block of a report, in reading order.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// A `::TAB`: a numbered part.
    Part(String),
    /// A `::SUBTAB`: a section of the part.
    Section(String),
    /// A `::MARKDOWN` text: its `::TITLE` and its HTML as nodes.
    Prose(Option<String>, Vec<Value>),
    /// A chart: its SVG, the caption under it (nodes) and its `-- @name`;
    /// a KPI tile (`kpi`) sits in a row with the tiles next to it.
    Figure {
        svg: String,
        caption: Vec<Value>,
        name: Option<String>,
        kpi: bool,
    },
    /// A `::TABLE`: its text and its `-- @name`.
    Table {
        text: TableText,
        name: Option<String>,
    },
    /// An input's note: the choice the document shows.
    Note(String),
    /// An appendix part (#1468 R5, `-- @appendix`): a part without a number,
    /// as are its sections.
    Appendix(String),
    /// A `::CALLOUT` box (#1468 R5): its kind (`note`, `success`,
    /// `warning`), title and text.
    Callout {
        kind: String,
        title: Option<String>,
        nodes: Vec<Value>,
    },
    /// Speaker notes (#1506 P3, `::: notes`): the current slide's, in
    /// PowerPoint; no page shows them.
    SpeakerNotes(String),
    /// The next heading's slide (#1521, `# Intro {layout="Section Header"
    /// subtitle="…"}`): its template layout (by name) and subtitle, in
    /// PowerPoint; no page shows it.
    Slide {
        layout: Option<String>,
        subtitle: Option<String>,
        /// #1522: `picture=` (its layout's picture placeholder) and
        /// `background-image=` (behind the slide), as `data:` URIs read
        /// from the report's `assets/`
        picture: Option<String>,
        background: Option<String>,
        /// #1522: which part of a cropped picture stays (`picture-position=`
        /// left, right, top, bottom, center)
        position: Option<String>,
    },
}

/// A report to typeset: the header's title block and its blocks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Doc {
    pub title: String,
    pub description: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
    pub r#abstract: Option<String>,
    /// The page's language (`de`, `en`, …), for hyphenation.
    pub lang: String,
    /// Typst's paper name (`a4`, `us-letter`, …); empty is `a4`.
    pub paper: String,
    /// Slides (#1479 P4): 16:9 pages, a title slide, a slide per part and
    /// section.
    pub slides: bool,
    pub blocks: Vec<Block>,
    /// The panels it leaves out: their query failed (#1583).
    pub dropped: Vec<crate::dashboard::DroppedPanel>,
    /// The theme's colours and font (#1506: PowerPoint's built-in look).
    pub look: Look,
    /// `-- @reference-doc` (#1506 P2): the PowerPoint template's file
    /// name, read by the host from the report's folder; empty for none.
    pub reference_doc: String,
    /// The figures asked to be editable in PowerPoint (#1604), by their
    /// place in `blocks`: the chart, or why it stays a picture.
    #[cfg(feature = "pdf")]
    pub native: Vec<(usize, crate::native_chart::Native)>,
    /// The template's bytes (#1525), set by a host that read the
    /// `reference-doc`: the PDF slides and the Reports page take its look.
    pub template: Option<Vec<u8>>,
    /// Fonts from the report's `fonts/` folder, read by the host
    /// ([`report_fonts`]): a template's fonts for the PDF and the preview.
    pub fonts: Vec<Vec<u8>>,
}

/// The fonts in `dir/fonts/` (`.ttf`, `.otf`; at most 24, 8 MB each; links
/// out of the folder skipped): a template's own fonts, which the PDF and the
/// Reports page's pages set its text in.
#[cfg(not(target_arch = "wasm32"))]
pub fn report_fonts(dir: &std::path::Path) -> Vec<Vec<u8>> {
    let Ok(base) = dir.canonicalize() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(base.join("fonts")) else {
        return Vec::new();
    };
    let mut paths: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok()?.path().canonicalize().ok())
        .filter(|p| p.starts_with(&base))
        .filter(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf"))
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() <= 8 << 20))
        .take(24)
        .filter_map(|p| std::fs::read(p).ok())
        .collect()
}

/// A theme's colours as `RRGGBB` and its font family (#1506).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub bg: String,
    pub ink: String,
    pub muted: String,
    pub line: String,
    pub heading: String,
    pub accent: String,
    pub card: String,
    pub font: String,
}

impl Doc {
    /// The data the template reads (`/doc.json`); figure `n` (from 1) is
    /// the file `/fig-n.svg` ([`Doc::figures`]).
    pub fn json(&self) -> Value {
        let mut fig = 0;
        let mut blocks: Vec<Value> = Vec::new();
        // without parts (a dashboard with no ::TAB) its headings are the
        // top level, numbered 1, 2, … — not 0.1, 0.2
        let parts = self
            .blocks
            .iter()
            .any(|b| matches!(b, Block::Part(_) | Block::Appendix(_)));
        // #1521/#1525: a heading's slide attributes, for the slides
        let mut slide: Option<Value> = None;
        let with_slide = |mut v: Value, slide: &mut Option<Value>| {
            if let Some(sl) = slide.take() {
                v["slide"] = sl;
            }
            v
        };
        for b in &self.blocks {
            let v = match b {
                // for the slides in PowerPoint only
                Block::SpeakerNotes(_) => continue,
                Block::Slide {
                    layout,
                    subtitle,
                    picture,
                    background,
                    position,
                } => {
                    slide = Some(json!({
                        "layout": layout.as_deref().map(|l| l.trim().to_lowercase()),
                        "subtitle": subtitle, "picture": picture, "background": background,
                        "position": position,
                    }));
                    continue;
                }
                Block::Part(t) => with_slide(json!({"t": "part", "text": t}), &mut slide),
                Block::Section(t) if !parts => {
                    with_slide(json!({"t": "part", "text": t}), &mut slide)
                }
                Block::Section(t) => with_slide(json!({"t": "section", "text": t}), &mut slide),
                Block::Prose(title, nodes) => {
                    json!({"t": "prose", "title": title, "c": shape_nodes(nodes)})
                }
                Block::Figure {
                    caption, name, kpi, ..
                } => {
                    fig += 1;
                    let f = json!({"t": "figure", "src": format!("/fig-{fig}.svg"), "caption": caption, "name": name});
                    if !kpi {
                        f
                    } else {
                        // consecutive tiles share a row
                        if let Some(Value::Object(last)) = blocks.last_mut() {
                            if last["t"] == "kpis" {
                                last["items"].as_array_mut().unwrap().push(f);
                                continue;
                            }
                        }
                        json!({"t": "kpis", "items": [f]})
                    }
                }
                Block::Table { text, name } => json!({
                    "t": "table", "heads": text.heads, "numeric": text.numeric,
                    "rows": text.rows, "totals": text.totals, "name": name,
                }),
                Block::Note(t) => json!({"t": "note", "text": t}),
                Block::Appendix(t) => with_slide(
                    json!({"t": "part", "text": t, "appendix": true}),
                    &mut slide,
                ),
                Block::Callout { kind, title, nodes } => {
                    json!({"t": "callout", "kind": kind, "title": title, "c": nodes})
                }
            };
            blocks.push(v);
        }
        let paras: Vec<&str> = self
            .r#abstract
            .as_deref()
            .map(|a| a.trim().split("\n\n").map(str::trim).collect())
            .unwrap_or_default();
        json!({
            "title": self.title, "description": self.description, "author": self.author,
            "date": self.date, "abstract": paras, "lang": self.lang,
            "paper": if self.paper.is_empty() { "a4" } else { &self.paper },
            "slides": self.slides,
            // #1516: the theme's colours, for boxes named by them
            "look": {
                "accent": self.look.accent, "ink": self.look.ink, "muted": self.look.muted,
                "card": self.look.card, "bg": self.look.bg, "line": self.look.line,
                "heading": self.look.heading,
            },
            "parts": blocks.iter().filter(|b| b["t"] == "part").count(),
            "blocks": blocks,
        })
    }

    /// The charts' SVGs in order, each one SVG document ([`one_svg`]),
    /// their text set in the PDF's sans font.
    pub fn figures(&self) -> Vec<String> {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Figure { svg, .. } => Some(pdf_fonts(&one_svg(svg))),
                _ => None,
            })
            .collect()
    }
}

/// Prose nodes for the template (#1516): a ```` ```{=shapes} ```` block
/// becomes `{"t": "shapes", "shapes": […], "arrows": […]}`, each box's
/// Markdown text as nodes (`c`), as prose has them.
fn shape_nodes(nodes: &[Value]) -> Vec<Value> {
    nodes
        .iter()
        .map(|n| {
            // #1516 S4: columns, each its HTML as nodes
            if n.get("raw").and_then(Value::as_str) == Some("columns") {
                let code: String = n["c"]
                    .as_array()
                    .map(|a| a.iter().map(|x| x.get("c").map_or_else(|| x.as_str().unwrap_or("").to_string(), |c| c.as_array().map(|c| c.iter().filter_map(Value::as_str).collect()).unwrap_or_default())).collect())
                    .unwrap_or_default();
                let v: Value = serde_json::from_str(&code).unwrap_or(Value::Null);
                let cols: Vec<Value> = v["columns"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|c| json!({"w": c["width"], "c": html_nodes(c["html"].as_str().unwrap_or(""))}))
                            .collect()
                    })
                    .unwrap_or_default();
                return json!({"t": "columns", "cols": cols});
            }
            if n.get("raw").and_then(Value::as_str) != Some("shapes") {
                return n.clone();
            }
            fn text(v: &Value) -> String {
                match v {
                    Value::String(s) => s.clone(),
                    Value::Array(a) => a.iter().map(text).collect(),
                    Value::Object(m) => m.get("c").map(text).unwrap_or_default(),
                    _ => String::new(),
                }
            }
            let code = text(&n["c"]);
            let Ok(v) = serde_json::from_str::<Value>(&code) else {
                return json!({"t": "hr"});
            };
            let sh = crate::shapes::Shapes::from_json(&v);
            let mut image = |_: &str| None;
            let mut nodes_of = |md: &str| {
                let mut o = crate::markdown_html::Opts {
                    breaks: true,
                    tex_text: true,
                    image: &mut image,
                };
                html_nodes(&crate::markdown_html::render(md, &mut o))
            };
            let mut j = sh.json();
            if let Some(a) = j["shapes"].as_array_mut() {
                for (x, s) in a.iter_mut().zip(&sh.shapes) {
                    x["c"] = Value::Array(nodes_of(&s.text));
                    // #1523: the icon as path steps for Typst's `curve` (none
                    // in the browser build: the template draws a placeholder)
                    if let Some(segs) = s
                        .icon
                        .as_deref()
                        .and_then(crate::icons::path)
                        .and_then(crate::icons::segments)
                    {
                        x["icon_segs"] = Value::Array(segs.iter().map(seg_json).collect());
                    }
                }
            }
            j["t"] = json!("shapes");
            j
        })
        .collect()
}

/// One icon step as Typst reads it: `["M", x, y]`, `["L", x, y]`,
/// `["Q", cx, cy, x, y]`, `["Z"]` (whole units of the 960 grid).
fn seg_json(s: &crate::icons::Seg) -> Value {
    use crate::icons::Seg;
    let r = |v: f64| v.round() as i64;
    match *s {
        Seg::Move(x, y) => json!(["M", r(x), r(y)]),
        Seg::Line(x, y) => json!(["L", r(x), r(y)]),
        Seg::Quad(a, b, x, y) => json!(["Q", r(a), r(b), r(x), r(y)]),
        Seg::Close => json!(["Z"]),
    }
}

/// A panel's drawing as one SVG document: a title bar and its chart (two
/// `<svg>`s one after the other) stacked in an outer `<svg>`; text that
/// isn't an `<svg>` at all (an error) as a line of text.
pub fn one_svg(html: &str) -> String {
    // the top-level <svg …>…</svg> elements, as (width, height, text)
    let mut parts: Vec<(f64, f64, &str)> = Vec::new();
    let (mut depth, mut start, mut i) = (0usize, 0usize, 0usize);
    while i < html.len() {
        let rest = &html[i..];
        if rest.starts_with("<svg") && rest[4..].starts_with([' ', '>']) {
            if depth == 0 {
                start = i;
            }
            depth += 1;
            i += 4;
        } else if rest.starts_with("</svg>") {
            depth = depth.saturating_sub(1);
            i += 6;
            if depth == 0 {
                let el = &html[start..i];
                let open = &el[..el.find('>').unwrap_or(0)];
                let num = |k: &str| {
                    let a = open.find(&format!(" {k}=\""))? + k.len() + 3;
                    open[a..]
                        .split('"')
                        .next()?
                        .trim_end_matches("px")
                        .parse::<f64>()
                        .ok()
                };
                parts.push((
                    num("width").unwrap_or(0.0),
                    num("height").unwrap_or(0.0),
                    el,
                ));
            }
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    match parts.len() {
        0 => {
            fn text(n: &Value, out: &mut String) {
                match n {
                    Value::String(t) => out.push_str(t),
                    n => n["c"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .for_each(|c| text(c, out)),
                }
            }
            let mut t = String::new();
            html_nodes(html).iter().for_each(|n| text(n, &mut t));
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"24\"><text x=\"0\" y=\"16\" font-size=\"12\">{}</text></svg>",
                crate::format::escape_xml(t.trim())
            )
        }
        1 => parts[0].2.to_string(),
        _ => {
            let w = parts.iter().map(|p| p.0).fold(0.0, f64::max);
            let mut y = 0.0;
            let mut body = String::new();
            for (_, h, el) in &parts {
                body.push_str(&format!("<svg y=\"{y}\"{}", &el[4..]));
                y += h;
            }
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{y}\" viewBox=\"0 0 {w} {y}\">{body}</svg>"
            )
        }
    }
}

/// The sans font the PDF bundles (Hanken Grotesk) in place of every
/// `font-family` of a chart's SVG — the page fonts aren't there.
fn pdf_fonts(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(i) = rest.find("font-family=\"") {
        let after = &rest[i + "font-family=\"".len()..];
        let Some(end) = after.find('"') else { break };
        out.push_str(&rest[..i]);
        out.push_str("font-family=\"Hanken Grotesk\"");
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The HTML of `crate::markdown_html` (its few tags: `p`, `h1`–`h6`, lists,
/// `blockquote`, `pre`/`code`, `strong`/`b`, `em`, `del`, `a`, `br`, `hr`,
/// tables, `img`, `span`) as nodes: text is a string, an element
/// `{"t": tag, "c": [children]}` plus `href` / `alt` / `align` where it has
/// one. Entities are decoded; an unknown tag keeps only its children.
pub fn html_nodes(html: &str) -> Vec<Value> {
    // (tag, attributes, children) of each open element
    let mut stack: Vec<(String, serde_json::Map<String, Value>, Vec<Value>)> =
        vec![(String::new(), Default::default(), Vec::new())];
    let mut rest = html;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            push_text(&mut stack, rest);
            break;
        };
        if lt > 0 {
            push_text(&mut stack, &rest[..lt]);
        }
        let Some(gt) = rest[lt..].find('>') else {
            push_text(&mut stack, &rest[lt..]);
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim().to_ascii_lowercase();
            // close up to the matching element (our HTML nests correctly)
            if stack.iter().skip(1).any(|(t, ..)| *t == name) {
                while let Some((t, attrs, c)) = stack.pop() {
                    let node = element(&t, attrs, c);
                    stack.last_mut().unwrap().2.extend(node);
                    if t == name {
                        break;
                    }
                }
            }
            continue;
        }
        let (name, attr_text) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let name = name.trim_end_matches('/').to_ascii_lowercase();
        let attrs = attributes(attr_text);
        if matches!(name.as_str(), "br" | "hr" | "img") {
            let node = element(&name, attrs, Vec::new());
            stack.last_mut().unwrap().2.extend(node);
        } else {
            stack.push((name, attrs, Vec::new()));
        }
    }
    while stack.len() > 1 {
        let (t, attrs, c) = stack.pop().unwrap();
        let node = element(&t, attrs, c);
        stack.last_mut().unwrap().2.extend(node);
    }
    stack.pop().map(|(.., c)| c).unwrap_or_default()
}

fn push_text(stack: &mut [(String, serde_json::Map<String, Value>, Vec<Value>)], t: &str) {
    let t = unescape(t);
    let c = &mut stack.last_mut().unwrap().2;
    match c.last_mut() {
        Some(Value::String(s)) => s.push_str(&t),
        _ => c.push(Value::String(t)),
    }
}

/// An element as nodes: a known tag as `{"t", "c", …}`, else its children.
fn element(tag: &str, attrs: serde_json::Map<String, Value>, c: Vec<Value>) -> Vec<Value> {
    let t = match tag {
        "strong" | "b" => "b",
        "em" | "i" => "i",
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "h",
        "p" | "ul" | "ol" | "li" | "blockquote" | "pre" | "code" | "del" | "a" | "br" | "hr"
        | "table" | "tr" | "th" | "td" | "img" | "sup" | "sub" => tag,
        // #1551: a formula (its text rendering kept as the content)
        "span" if attrs.contains_key("tex") => "math",
        _ => return c,
    };
    let mut m = serde_json::Map::new();
    m.insert("t".into(), Value::String(t.into()));
    m.insert("c".into(), Value::Array(c));
    // a heading's level (slides set ### and #### as a block heading and a label)
    if t == "h" {
        m.insert(
            "level".into(),
            Value::from(tag[1..].parse::<u64>().unwrap_or(2)),
        );
    }
    for (k, v) in attrs {
        m.insert(k, v);
    }
    vec![Value::Object(m)]
}

/// The attributes the template reads: `href`, `alt`, an image's `data:`
/// `src`, and a cell's
/// `text-align` as `align`.
fn attributes(s: &str) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    let mut rest = s;
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq]
            .trim()
            .rsplit(char::is_whitespace)
            .next()
            .unwrap_or("");
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        let val = unescape(&after[..end]);
        match key {
            "href" | "alt" => {
                m.insert(key.into(), Value::String(val));
            }
            // #1522: a picture inlined from the report's assets/ (slides)
            "src" if val.starts_with("data:image/") => {
                m.insert(key.into(), Value::String(val));
            }
            // #1551: a formula's LaTeX, and whether it is set apart
            "data-tex" => {
                m.insert("tex".into(), Value::String(val));
            }
            "class" if val.split_whitespace().any(|c| c == "md-math-display") => {
                m.insert("display".into(), Value::Bool(true));
            }
            // #1479 P3: a ```{=typst} block, raw Typst for the template
            "data-raw" => {
                m.insert("raw".into(), Value::String(val));
            }
            "style" => {
                if let Some(a) = val.strip_prefix("text-align:") {
                    m.insert("align".into(), Value::String(a.trim().into()));
                }
            }
            _ => {}
        }
        rest = &after[end + 1..];
    }
    m
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let ent = end.map(|e| &rest[1..e]);
        let ch = match ent {
            Some("amp") => Some('&'),
            Some("lt") => Some('<'),
            Some("gt") => Some('>'),
            Some("quot") => Some('"'),
            Some("apos") => Some('\''),
            Some("nbsp") => Some('\u{a0}'),
            Some(e) if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16)
                .ok()
                .and_then(char::from_u32),
            Some(e) if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match (ch, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The template the document is typeset with.
#[cfg(feature = "pdf")]
const TEMPLATE: &str = include_str!("report.typ");

/// What Typst reads for `doc`: `/doc.json` (with the template's design on
/// slides, #1525), the charts, and the files the design and the pictures
/// need — each `data:` picture as `/img-N.ext`.
#[cfg(feature = "pdf")]
type TypstInput = (Value, Vec<String>, Vec<(String, Vec<u8>)>);

#[cfg(feature = "pdf")]
fn typst_input(doc: &Doc) -> TypstInput {
    let mut json = doc.json();
    let mut files = Vec::new();
    if doc.slides {
        if let Some(d) = doc
            .template
            .as_deref()
            .and_then(|t| crate::report_pptx::slide_design(t).ok())
        {
            json["design"] = d.json;
            files = d.files;
        }
    }
    data_images(&mut json, &mut files);
    // (the browser's typesetter has no math font: formulas keep their text)
    if !MATH_FONTS.is_empty() {
        math_typst(&mut json);
    }
    for (k, f) in doc.fonts.iter().enumerate() {
        files.push((format!("/font-{}", k + 1), f.clone()));
    }
    (json, doc.figures(), files)
}

/// Each formula under `v` with its Typst math (`typ`, #1551) when it converts
/// and sets; else it keeps its text rendering.
#[cfg(feature = "pdf")]
fn math_typst(v: &mut Value) {
    match v {
        Value::Object(m) if m.get("t").and_then(Value::as_str) == Some("math") => {
            if let Some(typ) = m.get("tex").and_then(Value::as_str).and_then(math_check) {
                m.insert("typ".into(), Value::String(typ));
            }
        }
        Value::Object(m) => m.values_mut().for_each(math_typst),
        Value::Array(a) => a.iter_mut().for_each(math_typst),
        _ => {}
    }
}

/// A formula set by Typst as a PNG (#1551, PowerPoint's display math): its
/// bytes and size in points, at `pt` points; `None` when it doesn't convert.
#[cfg(feature = "pdf")]
pub(crate) fn math_png(tex: &str, pt: f64, color: &str) -> Option<(Vec<u8>, f64, f64)> {
    if MATH_FONTS.is_empty() {
        return None;
    }
    let typ = math_check(tex)?;
    let src = format!(
        "#set page(width: auto, height: auto, margin: (x: 2pt, y: 0.7em), fill: none)\n#set text(size: {pt}pt, fill: rgb(\"#{color}\"))\n$ {typ} $"
    );
    let out = typeset_main(&src, &json!({}), &[], &[]).ok()?;
    let page = out.pages().first()?;
    let svg = typst_svg::svg(page, &typst_svg::SvgOptions::default());
    crate::report_docx::rasterize(&svg).ok()
}

/// `tex` as Typst math that sets without an error (cached), else `None`.
#[cfg(feature = "pdf")]
pub(crate) fn math_check(tex: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(hit) = cache.lock().ok()?.get(tex) {
        return hit.clone();
    }
    let typ = crate::math_typst::to_typst(tex).ok().filter(|typ| {
        let src = format!("#set page(width: auto, height: auto, margin: 1pt)\n$ {typ} $");
        typeset_main(&src, &json!({}), &[], &[]).is_ok()
    });
    if let Ok(mut c) = cache.lock() {
        if c.len() < 4096 {
            c.insert(tex.to_string(), typ.clone());
        }
    }
    typ
}

/// Each `data:image/…` string under `v` as a file `/img-N.ext` (#1522):
/// Typst reads pictures from files.
#[cfg(feature = "pdf")]
fn data_images(v: &mut Value, files: &mut Vec<(String, Vec<u8>)>) {
    match v {
        Value::String(s) if s.starts_with("data:image/") => {
            if let Some((mime, bytes)) = crate::image::decode_data_uri(s) {
                let ext = match mime.as_str() {
                    "image/jpeg" | "image/jpg" => "jpg",
                    "image/gif" => "gif",
                    "image/svg+xml" => "svg",
                    "image/webp" => "webp",
                    _ => "png",
                };
                let name = format!("/img-{}.{ext}", files.len() + 1);
                files.push((name.clone(), bytes));
                *s = name;
            }
        }
        Value::Object(m) => m.values_mut().for_each(|x| data_images(x, files)),
        Value::Array(a) => a.iter_mut().for_each(|x| data_images(x, files)),
        _ => {}
    }
}

/// Typeset `doc` as a PDF, in-process; the error lists Typst's messages.
#[cfg(feature = "pdf")]
pub fn pdf(doc: &Doc) -> Result<Vec<u8>, String> {
    let (json, figures, files) = typst_input(doc);
    pdf_with(&json, &figures, &files)
}

/// [`pdf`] from a document already as data: [`Doc::json`] and
/// [`Doc::figures`] (#1468: the builder builds them, and a separately
/// loaded wasm module typesets them).
#[cfg(feature = "pdf")]
pub fn pdf_json(doc: &Value, figures: &[String]) -> Result<Vec<u8>, String> {
    pdf_with(doc, figures, &[])
}

#[cfg(feature = "pdf")]
fn pdf_with(
    doc: &Value,
    figures: &[String],
    files: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, String> {
    let out = typeset(doc, figures, files)?;
    let pdf = typst_pdf::pdf(&out, &typst_pdf::PdfOptions::default())
        .map_err(|e| format!("PDF: {}", messages(&e)))?;
    forget_old();
    Ok(pdf)
}

/// The document's pages as SVG, one per page as the PDF lays them out, and
/// where its headings landed (#1479: the Reports page's live preview).
#[cfg(feature = "pdf")]
pub fn svg_pages(doc: &Doc) -> Result<Pages, String> {
    use typst::foundations::{Label, Selector};
    use typst::introspection::{Introspector, MetadataElem};
    let (json, figures, files) = typst_input(doc);
    let out = typeset(&json, &figures, &files)?;
    let opts = typst_svg::SvgOptions::default();
    let svgs = out
        .pages()
        .iter()
        .map(|p| typst_svg::svg(p, &opts))
        .collect();
    let layout = layout_of(&json, &out);
    let intro = out.introspector();
    let marks = Label::new(typst::utils::PicoStr::intern("rp-mark"))
        .map(|l| intro.query(&Selector::Label(l)))
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let pos = intro.position(c.location()?)?;
            let page = pos.page.get();
            let h = out.pages().get(page - 1)?.frame.height().to_pt();
            let text = match &c.to_packed::<MetadataElem>()?.value {
                typst::foundations::Value::Str(s) => s.to_string(),
                _ => String::new(),
            };
            Some(Mark {
                page,
                y: if h > 0.0 {
                    pos.point.y.to_pt() / h
                } else {
                    0.0
                },
                text,
            })
        })
        .collect();
    // #1516: where each box landed, for dragging on the Reports page
    let boxes = Label::new(typst::utils::PicoStr::intern("rp-shape"))
        .map(|l| intro.query(&Selector::Label(l)))
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let pos = intro.position(c.location()?)?;
            let typst::foundations::Value::Dict(d) = &c.to_packed::<MetadataElem>()?.value else {
                return None;
            };
            let f = |k: &str| d.get(k).ok().and_then(|v| v.clone().cast::<f64>().ok());
            Some(BoxMark {
                page: pos.page.get(),
                id: d
                    .get("id")
                    .ok()?
                    .clone()
                    .cast::<typst::foundations::Str>()
                    .ok()?
                    .to_string(),
                x: f("x")?,
                y: f("y")?,
                w: f("w")?,
                h: f("h")?,
                placed: d
                    .get("placed")
                    .ok()
                    .and_then(|v| v.clone().cast::<bool>().ok())
                    .unwrap_or(false),
            })
        })
        .collect();
    forget_old();
    Ok(Pages {
        svgs,
        marks,
        layout,
        boxes,
    })
}

/// A typeset document's pages ([`svg_pages`]).
#[derive(Debug, Clone, Default)]
pub struct Pages {
    /// Each page as an SVG document.
    pub svgs: Vec<String>,
    /// The parts' and sections' headings in order.
    pub marks: Vec<Mark>,
    /// Where everything landed (#1507): the warnings the Reports page lists.
    pub layout: Layout,
    /// The boxes (#1516), for dragging them on the Reports page.
    pub boxes: Vec<BoxMark>,
}

/// Where a box landed (#1516): its page (from 1), id, place and size as
/// fractions of the page, and whether the report placed it (`left`/`top`)
/// or it sits in a row.
#[derive(Debug, Clone, PartialEq)]
pub struct BoxMark {
    pub page: usize,
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub placed: bool,
}

/// Where a heading landed: its page (from 1), how far down it (0 the top,
/// 1 the bottom) and its text.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub page: usize,
    pub y: f64,
    pub text: String,
}

impl Pages {
    /// `{"pages": ["<svg…>", …], "marks": [{"page", "y", "text"}, …]}`
    pub fn json(&self) -> Value {
        let marks: Vec<Value> = self
            .marks
            .iter()
            .map(|m| json!({"page": m.page, "y": m.y, "text": m.text}))
            .collect();
        let boxes: Vec<Value> = self
            .boxes
            .iter()
            .map(|b| json!({"page": b.page, "id": b.id, "x": b.x, "y": b.y, "w": b.w, "h": b.h, "placed": b.placed}))
            .collect();
        json!({"pages": self.svgs, "marks": marks, "layout": self.layout.json(), "boxes": boxes})
    }
}

/// Where things landed in a typeset document (#1507): each page or slide —
/// what is on it and how full it is — and the warnings an author acts on
/// (a figure pushed on and a page left half empty, a table split, an
/// overfull slide). Text for a person or an AI ([`Layout::text`]), JSON
/// for a program ([`Layout::json`]); no image needed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// `pages`, `slides` (the PDF's) or `pptx` (PowerPoint's)
    pub format: String,
    /// the paper (pages only)
    pub paper: String,
    pub pages: Vec<LayoutPage>,
    pub warnings: Vec<LayoutWarning>,
}

/// A page or slide: its number (from 1), how full its content area is
/// (0–1) and what is on it, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayoutPage {
    pub n: usize,
    pub fill: f64,
    pub items: Vec<String>,
}

/// A layout warning: its code (`page/widow-figure`, `table/split`,
/// `page/near-empty`, `slide/overfull`; PowerPoint's `slide/continued`
/// and `slide/shrunk`; boxes (#1516): `box/off-slide`, `box/overlap`,
/// `box/covers-text`), the page or slide and what to do about it. (No
/// heading lands alone at the foot of a page: Typst keeps a heading with
/// what follows it.)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayoutWarning {
    pub code: String,
    pub page: usize,
    pub message: String,
}

impl Layout {
    #[cfg(feature = "pdf")]
    fn warn(&mut self, code: &str, page: usize, message: String) {
        self.warnings.push(LayoutWarning {
            code: code.into(),
            page,
            message,
        });
    }

    /// The report as text: a line per page or slide, then the warnings.
    pub fn text(&self) -> String {
        let (what, unit) = match self.format.as_str() {
            "pages" => (format!("PDF, {}", self.paper), "page"),
            "slides" => ("PDF slides, 16:9".to_string(), "slide"),
            _ => ("PowerPoint".to_string(), "slide"),
        };
        let mut out = format!(
            "{what}: {} {unit}{}\n",
            self.pages.len(),
            if self.pages.len() == 1 { "" } else { "s" }
        );
        for p in &self.pages {
            // a title slide holds the title only: no fill to tell
            let fill = if p.items == ["title"] {
                "     —".to_string()
            } else {
                format!("{:>3} % full", (p.fill * 100.0).round())
            };
            out.push_str(&format!(
                "{unit} {:<3} {fill}  {}\n",
                p.n,
                p.items.join(" · ")
            ));
        }
        if self.warnings.is_empty() {
            out.push_str("no layout warnings\n");
        } else {
            out.push_str(&format!("{} warning(s):\n", self.warnings.len()));
            for w in &self.warnings {
                out.push_str(&format!(
                    "  {}: {} {}: {}\n",
                    w.code, unit, w.page, w.message
                ));
            }
        }
        out
    }

    /// `{"format", "paper", "pages": [{"n", "fill", "items"}], "warnings": [{"code", "page", "message"}]}`
    pub fn json(&self) -> Value {
        json!({
            "format": self.format,
            "paper": self.paper,
            "pages": self.pages.iter().map(|p| json!({"n": p.n, "fill": (p.fill * 100.0).round() / 100.0, "items": p.items})).collect::<Vec<_>>(),
            "warnings": self.warnings.iter().map(|w| json!({"code": w.code, "page": w.page, "message": w.message})).collect::<Vec<_>>(),
        })
    }
}

#[cfg(feature = "pdf")]
/// The text of inline nodes.
fn plain_text(nodes: &Value) -> String {
    match nodes {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(plain_text).collect(),
        Value::Object(m) => m.get("c").map(plain_text).unwrap_or_default(),
        _ => String::new(),
    }
}

#[cfg(feature = "pdf")]
/// The first words of a text, for a layout line.
fn first_words(t: &str, n: usize) -> String {
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.len() <= n {
        words.join(" ")
    } else {
        format!("{}…", words[..n].join(" "))
    }
}

#[cfg(feature = "pdf")]
/// A block of [`Doc::json`] as a layout item: `# Part`, `Figure 2
/// (fig-x)`, `table (tbl-y, 12 rows)`, `“Revenue grew…”`.
fn json_item(b: &Value) -> String {
    let text = |k: &str| b[k].as_str().unwrap_or("").to_string();
    let name = |v: &Value| {
        v["name"]
            .as_str()
            .map(|n| format!(" ({n})"))
            .unwrap_or_default()
    };
    let figure = |v: &Value| {
        let cap = plain_text(&v["caption"]);
        let num = cap
            .split('.')
            .next()
            .filter(|h| h.starts_with("Figure ") && h.len() < 14)
            .map(str::to_string);
        match num {
            Some(n) => format!("{n}{}", name(v)),
            None if !cap.trim().is_empty() => {
                format!("figure “{}”{}", first_words(&cap, 5), name(v))
            }
            None => format!("figure{}", name(v)),
        }
    };
    match b["t"].as_str().unwrap_or("") {
        "part" => format!("# {}", text("text")),
        "section" => format!("## {}", text("text")),
        "figure" => figure(b),
        "kpis" => format!("KPI ×{}", b["items"].as_array().map_or(0, Vec::len)),
        "table" => {
            format!(
                "table{} {} rows",
                b["name"]
                    .as_str()
                    .map(|n| format!(" ({n},"))
                    .unwrap_or_else(|| " (".into()),
                b["rows"].as_array().map_or(0, Vec::len)
            ) + ")"
        }
        "callout" => match b["title"].as_str() {
            Some(t) => format!("callout “{t}”"),
            None => "callout".into(),
        },
        "note" => "note".into(),
        // #1516: a block of boxes and arrows
        _ if b["c"]
            .as_array()
            .is_some_and(|c| c.iter().any(|n| n["t"] == "shapes")) =>
        {
            let (mut boxes, mut arrows) = (0, 0);
            for n in b["c"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|n| n["t"] == "shapes")
            {
                boxes += n["shapes"].as_array().map_or(0, Vec::len);
                arrows += n["arrows"].as_array().map_or(0, Vec::len);
            }
            format!(
                "{boxes} box{}{}",
                if boxes == 1 { "" } else { "es" },
                match arrows {
                    0 => String::new(),
                    1 => ", 1 arrow".into(),
                    n => format!(", {n} arrows"),
                }
            )
        }
        _ => {
            let t = plain_text(&b["c"]);
            if t.trim().is_empty() {
                "prose".into()
            } else {
                format!("“{}”", first_words(&t, 6))
            }
        }
    }
}

/// The layout of a typeset document ([`Doc::json`] as typeset): where each
/// block's `<rp-box>` marks landed.
#[cfg(feature = "pdf")]
fn layout_of(doc: &Value, out: &typst_layout::PagedDocument) -> Layout {
    use typst::foundations::{Label, Selector};
    use typst::introspection::Introspector;
    use typst::introspection::MetadataElem;
    let slides = doc["slides"].as_bool().unwrap_or(false);
    const CM: f64 = 28.3465;
    // the content area's margins in report.typ
    let (top, bottom) = if slides {
        (1.3 * CM, 1.4 * CM)
    } else {
        (2.6 * CM, 2.4 * CM)
    };
    let blocks = doc["blocks"].as_array().cloned().unwrap_or_default();
    let intro = out.introspector();
    // (block, "start"/"end") → (page, y in pt)
    let mut ends: Vec<Option<(usize, f64)>> = vec![None; blocks.len()];
    let mut starts: Vec<Option<(usize, f64)>> = vec![None; blocks.len()];
    for c in Label::new(typst::utils::PicoStr::intern("rp-box"))
        .map(|l| intro.query(&Selector::Label(l)))
        .unwrap_or_default()
        .iter()
    {
        let (Some(loc), Some(m)) = (c.location(), c.to_packed::<MetadataElem>()) else {
            continue;
        };
        let Some(pos) = intro.position(loc) else {
            continue;
        };
        let typst::foundations::Value::Dict(d) = &m.value else {
            continue;
        };
        let i = d
            .get("i")
            .ok()
            .and_then(|v| v.clone().cast::<i64>().ok())
            .unwrap_or(-1);
        let at = d
            .get("at")
            .ok()
            .and_then(|v| v.clone().cast::<typst::foundations::Str>().ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let Some(slot) = usize::try_from(i).ok().filter(|i| *i < blocks.len()) else {
            continue;
        };
        let p = (pos.page.get(), pos.point.y.to_pt());
        if at == "start" {
            starts[slot] = Some(p);
        } else {
            ends[slot] = Some(p);
        }
    }
    let n_pages = out.pages().len();
    let height = |page: usize| {
        out.pages()
            .get(page - 1)
            .map_or(1.0, |p| p.frame.height().to_pt())
    };
    let frac =
        |page: usize, y: f64| ((y - top) / (height(page) - top - bottom).max(1.0)).clamp(0.0, 1.0);
    let mut lay = Layout {
        format: if slides { "slides" } else { "pages" }.into(),
        paper: if slides {
            String::new()
        } else {
            doc["paper"].as_str().unwrap_or("a4").to_string()
        },
        pages: (1..=n_pages)
            .map(|n| LayoutPage {
                n,
                fill: 0.0,
                items: Vec::new(),
            })
            .collect(),
        warnings: Vec::new(),
    };
    if let Some(p) = lay.pages.first_mut() {
        p.items.push("title".into());
    }
    let kind = |i: usize| blocks[i]["t"].as_str().unwrap_or("").to_string();
    // each block from the page it starts on to the page it ends on
    let mut prev_end = (1usize, top);
    let mut span: Vec<Option<(usize, usize)>> = vec![None; blocks.len()];
    for (i, b) in blocks.iter().enumerate() {
        let Some((pe, ye)) = ends[i] else { continue };
        let k = kind(i);
        let ps = match (k.as_str(), starts[i]) {
            ("table", Some((p, _))) => p,
            ("figure" | "kpis" | "part" | "section", _) => pe,
            _ => prev_end.0.min(pe),
        };
        span[i] = Some((ps, pe));
        let item = json_item(b);
        for p in ps..=pe {
            let page = &mut lay.pages[p - 1];
            page.items.push(if p < pe {
                format!("{item} (continues)")
            } else {
                item.clone()
            });
            page.fill = if p < pe {
                1.0
            } else {
                page.fill.max(frac(p, ye))
            };
        }
        prev_end = (pe, ye);
    }
    // the warnings
    let mut fig_prev: Option<(usize, f64)> = None;
    for i in 0..blocks.len() {
        let Some((ps, pe)) = span[i] else { continue };
        let item = json_item(&blocks[i]);
        match kind(i).as_str() {
            "figure" | "kpis" if !slides => {
                if let Some((q, y)) = fig_prev.filter(|(q, _)| *q + 1 == pe) {
                    let empty = 1.0 - frac(q, y);
                    if empty > 0.4 {
                        lay.warn("page/widow-figure", q, format!(
                            "{item} moved to page {pe} and left {} % of page {q} empty — make it smaller, or move text after it before it",
                            (empty * 100.0).round()
                        ));
                    }
                }
            }
            "table" if ps != pe => {
                let what = if slides { "slides" } else { "pages" };
                lay.warn(
                    "table/split",
                    ps,
                    format!(
                        "{item} breaks across {what} {ps}–{pe} — fewer rows (a top N), or {}",
                        if slides {
                            "a ## section of its own"
                        } else {
                            "a page break before it"
                        }
                    ),
                );
            }
            _ => {}
        }
        fig_prev = ends[i];
    }
    // #1516: boxes — off the slide, on top of each other, over the text
    let boxes: Vec<(usize, String, f64, f64, f64, f64)> =
        Label::new(typst::utils::PicoStr::intern("rp-shape"))
            .map(|l| intro.query(&Selector::Label(l)))
            .unwrap_or_default()
            .iter()
            .filter_map(|c| {
                let pos = intro.position(c.location()?)?;
                let typst::foundations::Value::Dict(d) = &c.to_packed::<MetadataElem>()?.value
                else {
                    return None;
                };
                let f = |k: &str| d.get(k).ok().and_then(|v| v.clone().cast::<f64>().ok());
                let id = d
                    .get("id")
                    .ok()?
                    .clone()
                    .cast::<typst::foundations::Str>()
                    .ok()?;
                Some((
                    pos.page.get(),
                    id.to_string(),
                    f("x")?,
                    f("y")?,
                    f("w")?,
                    f("h")?,
                ))
            })
            .collect();
    let unit = if slides { "slide" } else { "page" };
    for (k, b) in boxes.iter().enumerate() {
        if b.2 < -0.001 || b.3 < -0.001 || b.2 + b.4 > 1.001 || b.3 + b.5 > 1.001 {
            lay.warn(
                "box/off-slide",
                b.0,
                format!(
                "box #{} reaches past the edge of the {unit} — a smaller left/top or width/height",
                b.1
            ),
            );
        }
        for o in &boxes[k + 1..] {
            let ix = (b.2 + b.4).min(o.2 + o.4) - b.2.max(o.2);
            let iy = (b.3 + b.5).min(o.3 + o.5) - b.3.max(o.3);
            let small = (b.4 * b.5).min(o.4 * o.5).max(1e-9);
            if o.0 == b.0 && ix > 0.0 && iy > 0.0 && ix * iy / small > 0.1 {
                lay.warn(
                    "box/overlap",
                    b.0,
                    format!(
                        "boxes #{} and #{} lie on top of each other — move one",
                        b.1, o.1
                    ),
                );
            }
        }
    }
    // text under a box: a block of prose ending inside a box's height (the
    // text runs the full width of the content area)
    for (i, e) in ends.iter().enumerate() {
        let Some((p, y)) = e else { continue };
        if !matches!(kind(i).as_str(), "prose" | "callout" | "note") {
            continue;
        }
        let fy = *y / height(*p);
        if let Some(b) = boxes
            .iter()
            .find(|b| b.0 == *p && fy > b.3 + 0.005 && fy < b.3 + b.5 - 0.005)
        {
            lay.warn("box/covers-text", *p, format!(
                "box #{} lies over {} — a box with left/top takes no room in the text; move it, or the text below it",
                b.1,
                json_item(&blocks[i])
            ));
        }
    }
    if slides {
        // every part and section starts a slide: a slide without one is
        // the one before it running over
        let mut title = String::new();
        let mut run: Option<(usize, usize)> = None;
        let flush = |lay: &mut Layout, run: Option<(usize, usize)>, title: &str| {
            if let Some((from, to)) = run {
                lay.warn("slide/overfull", from, format!(
                    "“{title}” doesn't fit on one slide: it runs over slides {from}–{to} — less on it, or ## sections to split it"
                ));
            }
        };
        for p in 1..=n_pages {
            let heading = (0..blocks.len()).find(|&i| {
                matches!(kind(i).as_str(), "part" | "section") && ends[i].is_some_and(|e| e.0 == p)
            });
            match heading {
                Some(i) => {
                    flush(&mut lay, run.take(), &title);
                    title = blocks[i]["text"].as_str().unwrap_or("").to_string();
                }
                None if p > 1 => run = Some((run.map_or(p - 1, |r| r.0), p)),
                None => {}
            }
        }
        flush(&mut lay, run, &title);
    } else if n_pages > 1 {
        let last = &lay.pages[n_pages - 1];
        if last.fill < 0.15 {
            lay.warn(
                "page/near-empty",
                n_pages,
                format!(
                    "the last page is only {} % full — trim a little so it fits on page {}",
                    (last.fill * 100.0).round(),
                    n_pages - 1
                ),
            );
        }
    }
    // #1529: text made smaller to fit (or cut even at its smallest)
    let mut seen = std::collections::HashSet::new();
    for c in Label::new(typst::utils::PicoStr::intern("rp-fit"))
        .map(|l| intro.query(&Selector::Label(l)))
        .unwrap_or_default()
        .iter()
    {
        let (Some(loc), Some(m)) = (c.location(), c.to_packed::<MetadataElem>()) else {
            continue;
        };
        let (Some(pos), typst::foundations::Value::Dict(d)) = (intro.position(loc), &m.value)
        else {
            continue;
        };
        let get = |k: &str| d.get(k).ok().cloned();
        let what = get("what")
            .and_then(|v| v.cast::<typst::foundations::Str>().ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let share = get("share")
            .and_then(|v| v.cast::<f64>().ok())
            .unwrap_or(1.0);
        let cut = get("cut")
            .and_then(|v| v.cast::<bool>().ok())
            .unwrap_or(false);
        let page = pos.page.get();
        if !seen.insert((page, what.clone())) {
            continue;
        }
        if cut {
            lay.warn("text/cut", page, format!(
                "{what} doesn't fit even at 60 % of its size: it is cut — shorten it, or give it more room"
            ));
        } else if share < 0.8 {
            lay.warn(
                "text/shrunk",
                page,
                format!(
                    "{what} is set at {} % of its size to fit — shorten it",
                    (share * 100.0).round()
                ),
            );
        }
    }
    lay
}

/// The layout of the typeset document (#1507): `dashboard report.md
/// --layout`.
#[cfg(feature = "pdf")]
pub fn layout(doc: &Doc) -> Result<Layout, String> {
    let (json, figures, files) = typst_input(doc);
    let out = typeset(&json, &figures, &files)?;
    let lay = layout_of(&json, &out);
    forget_old();
    Ok(lay)
}

/// The compiler's memo cache: what the last few documents needed stays
/// (an edit re-lays out only what changed), older entries go.
#[cfg(feature = "pdf")]
fn forget_old() {
    typst::comemo::evict(30);
}

#[cfg(feature = "pdf")]
fn messages(d: &typst::ecow::EcoVec<typst::diag::SourceDiagnostic>) -> String {
    d.iter()
        .map(|d| d.message.to_string())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The parts of the Typst world every document shares, made once: the
/// standard library and the fonts.
#[cfg(feature = "pdf")]
struct Shared {
    library: typst::utils::LazyHash<typst::Library>,
    book: typst::utils::LazyHash<typst::text::FontBook>,
    fonts: Vec<typst::text::Font>,
}

#[cfg(feature = "pdf")]
fn shared() -> &'static Shared {
    use typst::LibraryExt;
    static S: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let fonts: Vec<typst::text::Font> = FONTS
            .iter()
            .chain(MATH_FONTS)
            .copied()
            .flat_map(|data| typst::text::Font::iter(typst::foundations::Bytes::new(data)))
            .collect();
        Shared {
            library: typst::utils::LazyHash::new(typst::Library::default()),
            book: typst::utils::LazyHash::new(typst::text::FontBook::from_fonts(&fonts)),
            fonts,
        }
    })
}

/// Lay the document out ([`typeset_once`]); when that fails and the report
/// has raw Typst blocks, each is laid out alone and the first that fails
/// is named — `typesetting: raw Typst block 2: …` — as Typst's own
/// position is in `eval`'s text, not the report's (#1479 P5).
#[cfg(feature = "pdf")]
fn typeset(
    doc: &Value,
    figures: &[String],
    files: &[(String, Vec<u8>)],
) -> Result<typst_layout::PagedDocument, String> {
    typeset_once(doc, figures, files).map_err(|e| {
        let mut raws = Vec::new();
        raw_blocks(&doc["blocks"], &mut raws);
        for (k, node) in raws.into_iter().enumerate() {
            let mut alone = doc.clone();
            alone["blocks"] = json!([{"t": "prose", "title": null, "c": [node]}]);
            alone["parts"] = json!(0);
            if let Err(m) = typeset_once(&alone, &[], &[]) {
                let m = m.trim_start_matches("typesetting: ");
                return format!("typesetting: raw Typst block {}: {m}", k + 1);
            }
        }
        e
    })
}

/// The ```` ```{=typst} ```` nodes under `v`, in order.
#[cfg(feature = "pdf")]
fn raw_blocks(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Object(m) if m.get("raw").and_then(Value::as_str) == Some("typst") => {
            out.push(v.clone())
        }
        Value::Object(m) => m.values().for_each(|x| raw_blocks(x, out)),
        Value::Array(a) => a.iter().for_each(|x| raw_blocks(x, out)),
        _ => {}
    }
}

/// Lay the document out: the template, `/doc.json` and `/fig-N.svg`, nothing
/// else (no file system, no network, no system fonts).
#[cfg(feature = "pdf")]
fn typeset_once(
    doc: &Value,
    figures: &[String],
    extra: &[(String, Vec<u8>)],
) -> Result<typst_layout::PagedDocument, String> {
    typeset_main(TEMPLATE, doc, figures, extra)
}

/// [`typeset_once`] with `main` as the Typst source (a formula's check).
#[cfg(feature = "pdf")]
fn typeset_main(
    main_src: &str,
    doc: &Value,
    figures: &[String],
    extra: &[(String, Vec<u8>)],
) -> Result<typst_layout::PagedDocument, String> {
    use typst::diag::{FileError, FileResult};
    use typst::foundations::{Bytes, Datetime, Duration};
    use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
    use typst::text::{Font, FontBook};
    use typst::utils::LazyHash;
    use typst::{Library, World};

    struct W {
        shared: &'static Shared,
        main: Source,
        files: Vec<(FileId, Bytes)>,
        /// the shared fonts and the report's own, when it brings some
        own: Option<(LazyHash<FontBook>, Vec<Font>)>,
    }
    impl World for W {
        fn library(&self) -> &LazyHash<Library> {
            &self.shared.library
        }
        fn book(&self) -> &LazyHash<FontBook> {
            self.own.as_ref().map_or(&self.shared.book, |o| &o.0)
        }
        fn main(&self) -> FileId {
            self.main.id()
        }
        fn source(&self, id: FileId) -> FileResult<Source> {
            if id == self.main.id() {
                Ok(self.main.clone())
            } else {
                Err(FileError::NotSource)
            }
        }
        fn file(&self, id: FileId) -> FileResult<Bytes> {
            self.files
                .iter()
                .find(|(f, _)| *f == id)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| FileError::NotFound(id.get().vpath().get_without_slash().into()))
        }
        fn font(&self, index: usize) -> Option<Font> {
            self.own
                .as_ref()
                .map_or(&self.shared.fonts, |o| &o.1)
                .get(index)
                .cloned()
        }
        fn today(&self, _: Option<Duration>) -> Option<Datetime> {
            None
        }
    }

    let id = |p: &str| {
        RootedPath::new(
            VirtualRoot::Project,
            VirtualPath::new(p).expect("a valid path"),
        )
        .intern()
    };
    let mut files = vec![(id("/doc.json"), Bytes::from_string(doc.to_string()))];
    for (k, svg) in figures.iter().enumerate() {
        files.push((
            id(&format!("/fig-{}.svg", k + 1)),
            Bytes::from_string(svg.clone()),
        ));
    }
    let mut own: Vec<Font> = Vec::new();
    for (name, b) in extra {
        if name.starts_with("/font-") {
            own.extend(Font::iter(Bytes::new(b.clone())));
            continue;
        }
        files.push((id(name), Bytes::new(b.clone())));
    }
    let own = (!own.is_empty()).then(|| {
        let mut fonts = shared().fonts.clone();
        fonts.extend(own);
        (LazyHash::new(FontBook::from_fonts(&fonts)), fonts)
    });
    let world = W {
        own,
        shared: shared(),
        main: Source::new(id("/report.typ"), main_src.to_string()),
        files,
    };
    typst::compile::<typst_layout::PagedDocument>(&world)
        .output
        .map_err(|e| format!("typesetting: {}", messages(&e)))
}

/// The PDF's fonts (`duckext/fonts/`, with their licences there): Libertinus
/// Serif for the text (OFL), Hanken Grotesk for headings and chart text
/// (OFL), DejaVu Sans Mono for code and DejaVu Sans Symbols for the signs
/// the others lack; Liberation Sans (OFL, Arial's metrics) for slides on a
/// template set in Arial or Helvetica (#1525).
#[cfg(feature = "pdf")]
pub(crate) const FONTS: &[&[u8]] = &[
    include_bytes!("../duckext/fonts/LibertinusSerif-Regular.otf"),
    include_bytes!("../duckext/fonts/LibertinusSerif-Bold.otf"),
    include_bytes!("../duckext/fonts/LibertinusSerif-Italic.otf"),
    include_bytes!("../duckext/fonts/LibertinusSerif-BoldItalic.otf"),
    include_bytes!("../duckext/fonts/HankenGrotesk-Regular.ttf"),
    include_bytes!("../duckext/fonts/HankenGrotesk-SemiBold.ttf"),
    include_bytes!("../duckext/fonts/DejaVuSansMono.ttf"),
    include_bytes!("../duckext/fonts/DejaVuSans-Symbols.ttf"),
    include_bytes!("../duckext/fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../duckext/fonts/LiberationSans-Bold.ttf"),
];

/// The math font (#1551, Libertinus Math, OFL): formulas typeset natively
/// (not in the browser's typesetter, whose formulas keep their text form).
#[cfg(all(feature = "pdf", not(target_arch = "wasm32")))]
const MATH_FONTS: &[&[u8]] = &[include_bytes!(
    "../duckext/fonts/LibertinusMath-Regular.ttf"
)];
#[cfg(all(feature = "pdf", target_arch = "wasm32"))]
const MATH_FONTS: &[&[u8]] = &[];

#[cfg(test)]
mod tests {
    use super::*;

    /// The report's fonts/ folder: its .ttf/.otf files are read (others
    /// not), and a slide deck on a template set in such a font uses it.
    #[cfg(feature = "pdf")]
    #[test]
    fn a_report_brings_its_fonts() {
        let dir = std::env::temp_dir().join(format!("rp-fonts-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("fonts")).unwrap();
        std::fs::write(
            dir.join("fonts/Liberation.ttf"),
            include_bytes!("../duckext/fonts/LiberationSans-Regular.ttf"),
        )
        .unwrap();
        std::fs::write(dir.join("fonts/notes.txt"), "x").unwrap();
        let fonts = report_fonts(&dir);
        assert_eq!(fonts.len(), 1);
        assert!(report_fonts(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        // the document typesets with them (passed to Typst as /font-N)
        let doc = Doc {
            title: "T".into(),
            lang: "en".into(),
            paper: "a4".into(),
            fonts,
            ..Default::default()
        };
        let (_, _, files) = typst_input(&doc);
        assert!(files.iter().any(|(n, _)| n == "/font-1"));
        if let Err(e) = pdf(&doc) {
            panic!("{e}");
        }
    }

    #[test]
    fn html_becomes_nodes() {
        let n = html_nodes(
            "<p>Revenue <strong>grew</strong> &amp; <a href=\"#fig-x\">Figure&nbsp;1</a>.<br></p><ul><li>a</li><li><em>b</em></li></ul><span class=\"md-tex\">x</span>",
        );
        assert_eq!(
            Value::Array(n),
            json!([
                {"t": "p", "c": ["Revenue ", {"t": "b", "c": ["grew"]}, " & ",
                    {"t": "a", "c": ["Figure\u{a0}1"], "href": "#fig-x"}, ".", {"t": "br", "c": []}]},
                {"t": "ul", "c": [{"t": "li", "c": ["a"]}, {"t": "li", "c": [{"t": "i", "c": ["b"]}]}]},
                "x"
            ])
        );
        // a raw Typst block keeps its marker
        let r = html_nodes(
            "<pre class=\"md-raw\" data-raw=\"typst\" hidden><code>#lorem(3)\n</code></pre>",
        );
        assert_eq!(
            Value::Array(r),
            json!([{"t": "pre", "c": [{"t": "code", "c": ["#lorem(3)\n"]}], "raw": "typst"}])
        );
        // a table cell keeps its alignment; a stray < stays text
        let t = html_nodes("<td style=\"text-align:right\">1 &lt; 2</td>a < b");
        assert_eq!(
            Value::Array(t),
            json!([{"t": "td", "c": ["1 < 2"], "align": "right"}, "a < b"])
        );
    }

    #[test]
    fn a_title_bar_and_its_chart_are_one_svg() {
        let two = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"26\"><text>T</text></svg><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"274\"><svg width=\"5\" height=\"5\"></svg></svg>";
        let one = one_svg(two);
        assert!(one.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"300\" viewBox=\"0 0 600 300\"><svg y=\"0\" xmlns="), "{one}");
        assert!(
            one.contains("<svg y=\"26\" xmlns=") && one.ends_with("</svg></svg></svg>"),
            "{one}"
        );
        assert_eq!(
            one_svg("<svg width=\"1\"></svg>"),
            "<svg width=\"1\"></svg>"
        );
        assert!(one_svg("<pre>error: x &lt; y</pre>").contains(">error: x &lt; y</text>"));
    }

    /// Without a part, a dashboard's headings are the top level.
    #[test]
    fn sections_without_parts_are_parts() {
        let doc = |blocks| {
            Doc {
                blocks,
                ..Default::default()
            }
            .json()
        };
        let j = doc(vec![Block::Section("A".into()), Block::Section("B".into())]);
        assert_eq!(
            (j["blocks"][0]["t"].as_str(), j["parts"].as_u64()),
            (Some("part"), Some(2))
        );
        let j = doc(vec![Block::Part("P".into()), Block::Section("A".into())]);
        assert_eq!(
            (j["blocks"][1]["t"].as_str(), j["parts"].as_u64()),
            (Some("section"), Some(1))
        );
    }

    #[test]
    fn doc_json_numbers_figures() {
        let doc = Doc {
            title: "T".into(),
            r#abstract: Some("One.\n\nTwo.".into()),
            lang: "en".into(),
            blocks: vec![
                Block::Part("A".into()),
                Block::Figure {
                    svg: "<svg><text font-family=\"Inter, sans-serif\">x</text></svg>".into(),
                    caption: vec![],
                    name: Some("fig-a".into()),
                    kpi: false,
                },
                Block::Figure {
                    svg: "<svg/>".into(),
                    caption: vec![],
                    name: None,
                    kpi: true,
                },
                Block::Figure {
                    svg: "<svg/>".into(),
                    caption: vec![],
                    name: None,
                    kpi: true,
                },
                Block::Part("B".into()),
                Block::Figure {
                    svg: "<svg/>".into(),
                    caption: vec![],
                    name: None,
                    kpi: false,
                },
            ],
            ..Default::default()
        };
        let j = doc.json();
        assert_eq!(j["parts"], 2);
        assert_eq!(j["abstract"], json!(["One.", "Two."]));
        assert_eq!(j["blocks"][1]["src"], "/fig-1.svg");
        // two tiles in a row, then the next part
        assert_eq!(j["blocks"][2]["t"], "kpis");
        assert_eq!(j["blocks"][2]["items"][1]["src"], "/fig-3.svg");
        assert_eq!(j["blocks"][4]["src"], "/fig-4.svg");
        assert_eq!(
            doc.figures()[0],
            "<svg><text font-family=\"Hanken Grotesk\">x</text></svg>"
        );
    }

    /// #1507: where the blocks landed, and the warnings.
    #[cfg(feature = "pdf")]
    #[test]
    fn layout_report() {
        let tall = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"520\"><rect width=\"100\" height=\"50\" fill=\"#123456\"/></svg>";
        let para =
            "<p>".to_string() + &"Revenue grew in every region this year. ".repeat(48) + "</p>";
        let rows: Vec<Vec<String>> = (0..90)
            .map(|i| vec![format!("r{i}"), format!("{i}")])
            .collect();
        let doc = Doc {
            title: "Layout".into(),
            lang: "en".into(),
            blocks: vec![
                Block::Part("Results".into()),
                Block::Prose(None, html_nodes(&para)),
                Block::Figure {
                    svg: tall.into(),
                    caption: html_nodes("<p><strong>Figure 1.</strong> Tall</p>"),
                    name: Some("fig-tall".into()),
                    kpi: false,
                },
                Block::Part("Numbers".into()),
                Block::Table {
                    text: TableText {
                        heads: vec!["Row".into(), "N".into()],
                        numeric: vec![false, true],
                        rows,
                        totals: None,
                    },
                    name: Some("tbl-n".into()),
                },
            ],
            ..Default::default()
        };
        let lay = layout(&doc).expect("a layout");
        let text = lay.text();
        eprintln!("{text}");
        assert_eq!(lay.format, "pages");
        assert!(text.starts_with("PDF, a4: "), "{text}");
        assert_eq!(
            lay.pages[0].items[..2],
            ["title".to_string(), "# Results".into()]
        );
        assert!(lay.pages.iter().all(|p| (0.0..=1.0).contains(&p.fill)));
        let codes: Vec<&str> = lay.warnings.iter().map(|w| w.code.as_str()).collect();
        assert!(codes.contains(&"page/widow-figure"), "{text}");
        assert!(codes.contains(&"table/split"), "{text}");
        let w = lay
            .warnings
            .iter()
            .find(|w| w.code == "page/widow-figure")
            .unwrap();
        assert!(
            w.message.starts_with("Figure 1 (fig-tall) moved to page "),
            "{}",
            w.message
        );
        assert!(
            text.contains("table (tbl-n, 90 rows) (continues)"),
            "{text}"
        );
        assert_eq!(
            lay.json()["warnings"].as_array().unwrap().len(),
            lay.warnings.len()
        );
        // as slides: the prose overfills its slide
        let slides = layout(&Doc {
            slides: true,
            ..doc
        })
        .expect("slides");
        let text = slides.text();
        eprintln!("{text}");
        assert!(text.starts_with("PDF slides, 16:9: "), "{text}");
        let over: Vec<&str> = slides
            .warnings
            .iter()
            .filter(|w| w.code == "slide/overfull")
            .map(|w| w.message.as_str())
            .collect();
        assert!(
            over[0].starts_with("“Results” doesn't fit on one slide: it runs over slides 2–4"),
            "{text}"
        );
        assert!(text.contains("slide 1        —  title"), "{text}");
    }

    /// #1523: a box's icon goes to the template as path steps (Typst's
    /// `curve`), and the typeset slide draws it
    #[cfg(feature = "pdf")]
    #[test]
    fn icons_in_the_slides() {
        let md = "::: {.card number=1 icon=show_chart}\n### T\nx\n:::\n";
        let c = crate::report::md_to_dashboard(md);
        let at = c.sql.find("```{=shapes}").unwrap();
        let fence = c.sql[at..c.sql[at..].find("'::MARKDOWN").unwrap() + at].replace("''", "'");
        let mut image = |_: &str| None;
        let mut o = crate::markdown_html::Opts {
            breaks: false,
            tex_text: true,
            image: &mut image,
        };
        let nodes = html_nodes(&crate::markdown_html::render(&fence, &mut o));
        let prepared = shape_nodes(&nodes);
        let segs = &prepared[0]["shapes"][0]["icon_segs"];
        assert_eq!(segs[0], json!(["M", 126, 740]), "{segs}");
        assert_eq!(segs.as_array().unwrap().last(), Some(&json!(["Z"])));
        let doc = Doc {
            title: "T".into(),
            lang: "en".into(),
            slides: true,
            blocks: vec![Block::Part("Icons".into()), Block::Prose(None, nodes)],
            ..Default::default()
        };
        // the icon's curve is one more path on the slide
        let with = svg_pages(&doc).expect("slides").svgs[1]
            .matches("<path")
            .count();
        let md = md.replace(" icon=show_chart", "");
        let c = crate::report::md_to_dashboard(&md);
        let at = c.sql.find("```{=shapes}").unwrap();
        let fence = c.sql[at..c.sql[at..].find("'::MARKDOWN").unwrap() + at].replace("''", "'");
        let doc = Doc {
            title: "T".into(),
            lang: "en".into(),
            slides: true,
            blocks: vec![
                Block::Part("Icons".into()),
                Block::Prose(
                    None,
                    html_nodes(&crate::markdown_html::render(&fence, &mut o)),
                ),
            ],
            ..Default::default()
        };
        let without = svg_pages(&doc).expect("slides").svgs[1]
            .matches("<path")
            .count();
        assert!(with > without, "{with} vs {without}");
    }

    /// #1516: boxes in the typeset slides — where they landed (for
    /// dragging) and the layout warnings about them.
    #[cfg(feature = "pdf")]
    #[test]
    fn boxes_in_the_slides() {
        let md = "::: {#a .box .absolute left=1in top=1in width=4in height=3in}\nA\n:::\n::: {#b .box .absolute left=3in top=2in width=4in height=2in}\nB\n:::\n::: {#c .box .absolute left=12in top=6in width=3in height=1in}\nC\n:::\n[]{.arrow from=a to=c}\n";
        let c = crate::report::md_to_dashboard(md);
        let at = c.sql.find("```{=shapes}").unwrap();
        let fence = c.sql[at..c.sql[at..].find("'::MARKDOWN").unwrap() + at].replace("''", "'");
        let mut image = |_: &str| None;
        let mut o = crate::markdown_html::Opts {
            breaks: false,
            tex_text: true,
            image: &mut image,
        };
        let doc = Doc {
            title: "T".into(),
            lang: "en".into(),
            slides: true,
            blocks: vec![
                Block::Part("Boxes".into()),
                Block::Prose(
                    None,
                    html_nodes(&crate::markdown_html::render(&fence, &mut o)),
                ),
                Block::Prose(None, html_nodes("<p>Text that box a lies over.</p>")),
            ],
            ..Default::default()
        };
        let pages = svg_pages(&doc).expect("slides");
        let ids: Vec<(&str, usize)> = pages
            .boxes
            .iter()
            .map(|b| (b.id.as_str(), b.page))
            .collect();
        assert_eq!(ids, [("a", 2), ("b", 2), ("c", 2)]);
        let a = &pages.boxes[0];
        assert!(
            (a.x - 1.0 / 13.333).abs() < 1e-3 && (a.y - 1.0 / 7.5).abs() < 1e-3 && a.placed,
            "{a:?}"
        );
        let codes: Vec<&str> = pages
            .layout
            .warnings
            .iter()
            .map(|w| w.code.as_str())
            .collect();
        for want in ["box/off-slide", "box/overlap", "box/covers-text"] {
            assert!(codes.contains(&want), "{want}: {}", pages.layout.text());
        }
        assert!(pages.json()["boxes"].as_array().unwrap().len() == 3);
    }

    /// A whole report typesets: parts, prose with a link to a figure and
    /// one to a figure it lacks, a titled chart, KPI tiles and a table long
    /// #1525: slides with a template take its size and layouts — a page per
    /// slide, the heading's slide attributes on its mark, pictures as files.
    #[cfg(feature = "pdf")]
    #[test]
    fn slides_in_a_templates_look() {
        let png = crate::host::app_brand::data_uri(
            "image/png",
            &resvg::tiny_skia::Pixmap::new(4, 2)
                .unwrap()
                .encode_png()
                .unwrap(),
        );
        let doc = Doc {
            title: "Deck".into(),
            date: Some("2026-12-10".into()),
            slides: true,
            lang: "en".into(),
            template: Some(include_bytes!("../tests/fixtures/report/brand.potx").to_vec()),
            blocks: vec![
                Block::Slide {
                    layout: Some("Section Header".into()),
                    subtitle: Some("Why".into()),
                    picture: None,
                    background: Some(png.clone()),
                    position: None,
                },
                Block::Part("Intro".into()),
                Block::Part("Findings".into()),
                Block::Prose(None, html_nodes("<p>Calls help.</p>")),
            ],
            ..Default::default()
        };
        let (json, _, files) = typst_input(&doc);
        assert_eq!(json["design"]["w"], 10.0, "the template's 4:3 size");
        assert_eq!(json["design"]["title"], "title slide");
        assert!(json["design"]["layouts"]["section header"]["ph"]["title"].is_object());
        assert_eq!(json["blocks"][0]["slide"]["layout"], "section header");
        assert_eq!(json["blocks"][0]["slide"]["background"], "/img-1.png");
        assert!(json["blocks"][1].get("slide").is_none());
        assert!(files.iter().any(|(n, _)| n == "/img-1.png"));
        let pages = svg_pages(&doc).expect("pages");
        assert_eq!(pages.svgs.len(), 3, "the title slide and a slide per part");
        assert!(
            pages.svgs[0].contains("width=\"720pt\""),
            "{}",
            &pages.svgs[0][..200]
        );
        // #1523: a card row and an agenda typeset (no error)
        let mut cards = doc.clone();
        cards.blocks.push(Block::Prose(
            None,
            html_nodes("<ol><li><strong>Intro</strong> What</li></ol><pre data-raw=\"shapes\"><code>{\"shapes\":[{\"id\":\"a\",\"text\":\"### T\\nx\",\"kind\":\"round\",\"card\":true,\"number\":\"01\"}],\"arrows\":[]}</code></pre>"),
        ));
        assert!(svg_pages(&cards).is_ok());
        // without a template: the built-in 16:9 slides
        let plain = Doc {
            template: None,
            ..doc
        };
        assert!(typst_input(&plain).0.get("design").is_none());
        assert!(!svg_pages(&plain).unwrap().svgs[0].contains("width=\"720pt\""));
    }

    /// #1529: a title too long for its placeholder shrinks — reported
    /// below 80 % — and is reported cut when even 60 % doesn't fit.
    #[cfg(feature = "pdf")]
    #[test]
    fn text_shrinks_to_fit() {
        let doc = |title: &str| Doc {
            title: "Deck".into(),
            slides: true,
            lang: "en".into(),
            template: Some(include_bytes!("../tests/fixtures/report/brand.potx").to_vec()),
            blocks: vec![Block::Part("Short".into()), Block::Part(title.into())],
            ..Default::default()
        };
        let codes = |d: &Doc| -> Vec<(String, usize)> {
            layout(d)
                .unwrap()
                .warnings
                .into_iter()
                .map(|w| (w.code, w.page))
                .collect()
        };
        assert!(codes(&doc("A fitting title")).is_empty());
        let long =
            "A title that goes on and on about everything the slide holds and then some more words";
        assert_eq!(codes(&doc(long)), [("text/shrunk".to_string(), 3)]);
        let huge = long.repeat(6);
        assert_eq!(codes(&doc(&huge)), [("text/cut".to_string(), 3)]);
    }

    /// enough to break across pages.
    #[cfg(feature = "pdf")]
    #[test]
    fn typesets_a_report() {
        let chart = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"26\"><text x=\"4\" y=\"18\" font-family=\"Inter\">Title</text></svg><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"200\"><rect width=\"100\" height=\"50\" fill=\"#123456\"/></svg>";
        let rows: Vec<Vec<String>> = (0..120)
            .map(|i| vec![format!("r{i}"), format!("{i}")])
            .collect();
        let doc = Doc {
            title: "Churn <review> #1 $x".into(),
            author: Some("Ana".into()),
            date: Some("2026-12-05".into()),
            r#abstract: Some("Short.".into()),
            lang: "de".into(),
            paper: "us-letter".into(),
            blocks: vec![
                Block::Part("Results".into()),
                Block::Prose(
                    None,
                    html_nodes("<p>See <a href=\"#fig-a\">Figure 1</a> and <a href=\"#fig-gone\">Figure 2</a>, *not* markup = #x.</p><blockquote>Quote</blockquote><pre data-raw=\"typst\" hidden><code>#columns(2)[A #colbreak() B]\n#pagebreak()\n</code></pre>"),
                ),
                Block::Figure { svg: chart.into(), caption: html_nodes("<p><strong>Figure 1.</strong> Cap</p>"), name: Some("fig-a".into()), kpi: false },
                Block::Figure { svg: chart.into(), caption: vec![], name: None, kpi: true },
                Block::Figure { svg: chart.into(), caption: vec![], name: None, kpi: true },
                Block::Part("Detail".into()),
                Block::Section("Numbers".into()),
                Block::Table {
                    text: TableText { heads: vec!["Row".into(), "N".into()], numeric: vec![false, true], rows, totals: Some(vec!["".into(), "7,140".into()]) },
                    name: Some("tbl-n".into()),
                },
                Block::Note("Region: this document shows EU, the default".into()),
                // #1468 R5: a callout box and an unnumbered appendix
                Block::Callout {
                    kind: "warning".into(),
                    title: Some("Mind".into()),
                    nodes: html_nodes("<p>Careful.</p>"),
                },
                Block::Appendix("Appendix A: Data".into()),
                Block::Section("Sources".into()),
            ],
            ..Default::default()
        };
        let pdf = pdf(&doc).expect("typesets");
        assert!(pdf.starts_with(b"%PDF-"), "not a PDF");
        assert!(pdf.len() > 10_000, "{} bytes", pdf.len());
        // #1479 P4: the same document as slides — 16:9 pages, more of them
        let slides = Doc {
            slides: true,
            ..doc.clone()
        };
        let sp = svg_pages(&slides).expect("slides").svgs;
        assert!(
            sp.len() > 2 && sp[0].contains("viewBox=\"0 0 841.88"),
            "{}",
            &sp[0][..120]
        );
        assert!(super::pdf(&slides)
            .expect("slide PDF")
            .starts_with(b"%PDF-"));
        // the same layout as pages of SVG (#1479): the long table breaks
        // #1479 P5: a raw Typst block that fails is named by its number
        let mut bad = doc.clone();
        bad.blocks.push(Block::Prose(
            None,
            html_nodes("<pre data-raw=\"typst\" hidden><code>#no-such-thing\n</code></pre>"),
        ));
        let err = svg_pages(&bad).expect_err("an unknown variable");
        assert!(err.starts_with("typesetting: raw Typst block 2: "), "{err}");
        let out = svg_pages(&doc).expect("pages");
        let pages = &out.svgs;
        assert!(
            pages.len() >= 2 && pages.iter().all(|p| p.starts_with("<svg")),
            "{} pages",
            pages.len()
        );
        // #1479 P5: each part's and section's heading, where it landed
        let marks: Vec<(&str, usize)> = out
            .marks
            .iter()
            .map(|m| (m.text.as_str(), m.page))
            .collect();
        assert_eq!(marks.len(), 5, "{marks:?}");
        assert_eq!(marks[3].0, "Appendix A: Data");
        assert_eq!(marks[0].0, "Results");
        // the raw Typst page break puts "Detail" on a later page
        assert!(
            marks[1] == ("Detail", marks[2].1) && marks[1].1 > marks[0].1,
            "{marks:?}"
        );
        assert!(
            out.marks.iter().all(|m| (0.0..1.0).contains(&m.y)),
            "{:?}",
            out.marks
        );
    }
}
