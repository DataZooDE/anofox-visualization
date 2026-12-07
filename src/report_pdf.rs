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
    /// The theme's colours and font (#1506: PowerPoint's built-in look).
    pub look: Look,
    /// `-- @reference-doc` (#1506 P2): the PowerPoint template's file
    /// name, read by the host from the report's folder; empty for none.
    pub reference_doc: String,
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
        for b in &self.blocks {
            let v = match b {
                // for the slides in PowerPoint only
                Block::SpeakerNotes(_) => continue,
                Block::Part(t) => json!({"t": "part", "text": t}),
                Block::Section(t) if !parts => json!({"t": "part", "text": t}),
                Block::Section(t) => json!({"t": "section", "text": t}),
                Block::Prose(title, nodes) => json!({"t": "prose", "title": title, "c": nodes}),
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
                Block::Appendix(t) => json!({"t": "part", "text": t, "appendix": true}),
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
        _ => return c,
    };
    let mut m = serde_json::Map::new();
    m.insert("t".into(), Value::String(t.into()));
    m.insert("c".into(), Value::Array(c));
    for (k, v) in attrs {
        m.insert(k, v);
    }
    vec![Value::Object(m)]
}

/// The attributes the template reads: `href`, `alt`, and a cell's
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

/// Typeset `doc` as a PDF, in-process; the error lists Typst's messages.
#[cfg(feature = "pdf")]
pub fn pdf(doc: &Doc) -> Result<Vec<u8>, String> {
    pdf_json(&doc.json(), &doc.figures())
}

/// [`pdf`] from a document already as data: [`Doc::json`] and
/// [`Doc::figures`] (#1468: the builder builds them, and a separately
/// loaded wasm module typesets them).
#[cfg(feature = "pdf")]
pub fn pdf_json(doc: &Value, figures: &[String]) -> Result<Vec<u8>, String> {
    let out = typeset(doc, figures)?;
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
    let out = typeset(&doc.json(), &doc.figures())?;
    let opts = typst_svg::SvgOptions::default();
    let svgs = out
        .pages()
        .iter()
        .map(|p| typst_svg::svg(p, &opts))
        .collect();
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
    forget_old();
    Ok(Pages { svgs, marks })
}

/// A typeset document's pages ([`svg_pages`]).
#[derive(Debug, Clone, Default)]
pub struct Pages {
    /// Each page as an SVG document.
    pub svgs: Vec<String>,
    /// The parts' and sections' headings in order.
    pub marks: Vec<Mark>,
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
        json!({"pages": self.svgs, "marks": marks})
    }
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
fn typeset(doc: &Value, figures: &[String]) -> Result<typst_layout::PagedDocument, String> {
    typeset_once(doc, figures).map_err(|e| {
        let mut raws = Vec::new();
        raw_blocks(&doc["blocks"], &mut raws);
        for (k, node) in raws.into_iter().enumerate() {
            let mut alone = doc.clone();
            alone["blocks"] = json!([{"t": "prose", "title": null, "c": [node]}]);
            alone["parts"] = json!(0);
            if let Err(m) = typeset_once(&alone, &[]) {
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
fn typeset_once(doc: &Value, figures: &[String]) -> Result<typst_layout::PagedDocument, String> {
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
    }
    impl World for W {
        fn library(&self) -> &LazyHash<Library> {
            &self.shared.library
        }
        fn book(&self) -> &LazyHash<FontBook> {
            &self.shared.book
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
            self.shared.fonts.get(index).cloned()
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
    let world = W {
        shared: shared(),
        main: Source::new(id("/report.typ"), TEMPLATE.to_string()),
        files,
    };
    typst::compile::<typst_layout::PagedDocument>(&world)
        .output
        .map_err(|e| format!("typesetting: {}", messages(&e)))
}

/// The PDF's fonts (`duckext/fonts/`, with their licences there): Libertinus
/// Serif for the text (OFL), Hanken Grotesk for headings and chart text
/// (OFL), DejaVu Sans Mono for code and DejaVu Sans Symbols for the signs
/// the others lack.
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
];

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A whole report typesets: parts, prose with a link to a figure and
    /// one to a figure it lacks, a titled chart, KPI tiles and a table long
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
