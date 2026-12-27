//! PowerPoint (#1506): a report as a `.pptx`, from the same document the
//! PDF and Word come from ([`Doc`]). A title slide, then a slide at each
//! part and section (a section right under its part's heading shares its
//! slide), its blocks stacked down the slide and continued on a next slide
//! (*title (cont.)*) when they don't fit: prose as text with its bullets,
//! charts as pictures (PNG at 2×), KPI tiles in a row, tables as PowerPoint
//! tables (split across slides with the header repeated), callouts as tinted
//! boxes, notes in small type. Without a template the master is built in,
//! its colours and font from the report's theme ([`Doc::look`]); with a
//! company template (`reference-doc: brand.potx`, P2, [`pptx_with`]) the
//! deck is that file: its masters, layouts, theme and media, its sample
//! slides dropped, the titles in its layouts' title placeholders (*Title
//! Slide*, then *Title Only* or *Title and Content*, matched by name, else
//! by type) and the blocks in its content area, coloured from its theme.
//! The charts are pictures in the report's theme either way.
//!
//! PresentationML written by hand into the Word writer's zip; no new crate.

use crate::native_chart::Native;
use crate::report_docx::{esc, rasterize, zip};
use crate::report_pdf::{Block, Doc, Layout as LayoutReport, Look};
use serde_json::Value;

const EMU: f64 = 914_400.0; // a point is 12 700, an inch 914 400
const W: f64 = 13.333; // the slide, inches (16:9)
const H: f64 = 7.5;
const MX: f64 = 0.6; // side margin
const BODY_TOP: f64 = 1.45;
const BODY_BOTTOM: f64 = 7.0;

fn e(inches: f64) -> i64 {
    (inches * EMU).round() as i64
}

/// The document as a `.pptx` file, in the built-in look.
pub fn pptx(doc: &Doc) -> Result<Vec<u8>, String> {
    pptx_with(doc, None)
}

/// The document as a `.pptx` file; with `template` (the bytes of a `.potx`
/// or `.pptx`) in that file's look (#1506 P2).
pub fn pptx_with(doc: &Doc, template: Option<&[u8]>) -> Result<Vec<u8>, String> {
    build(doc, template)?.finish(doc)
}

/// The document as a `.pptx` file, and for each slide the heading it starts
/// at (1 the first; 0 the title slide), for `--embed-source` (#1597).
pub fn pptx_with_heads(
    doc: &Doc,
    template: Option<&[u8]>,
) -> Result<(Vec<u8>, Vec<usize>), String> {
    let d = build(doc, template)?;
    let heads = d.slides.iter().map(|s| s.head).collect();
    Ok((d.finish(doc)?, heads))
}

/// Where the blocks landed on the slides (#1507: `dashboard report.md
/// deck.pptx --layout`): each slide's items and fill, a slide continued
/// on a *(cont.)* slide, a chart shrunk to fit.
pub fn pptx_layout(doc: &Doc, template: Option<&[u8]>) -> Result<LayoutReport, String> {
    Ok(build(doc, template)?.layout())
}

/// A block as a layout item (`# Part`, `Figure 2`, `table (tbl-x, 12 rows)`).
fn item_of(b: &Block) -> String {
    let words = |t: &str| {
        let w: Vec<&str> = t.split_whitespace().collect();
        if w.len() > 6 {
            format!("“{}…”", w[..6].join(" "))
        } else {
            format!("“{}”", w.join(" "))
        }
    };
    let name = |n: &Option<String>| n.as_ref().map(|n| format!(" ({n})")).unwrap_or_default();
    match b {
        Block::Part(t) | Block::Appendix(t) => format!("# {t}"),
        Block::Section(t) => format!("## {t}"),
        Block::Prose(_, nodes) => {
            // columns: their count, not their JSON
            if let Some(n) = nodes
                .iter()
                .find(|n| n.get("raw").and_then(Value::as_str) == Some("columns"))
            {
                let k = serde_json::from_str::<Value>(&text_of(n))
                    .ok()
                    .and_then(|v| v["columns"].as_array().map(Vec::len))
                    .unwrap_or(0);
                return format!("{k} columns");
            }
            let t: String = nodes.iter().map(text_of).collect::<Vec<_>>().join(" ");
            if t.trim().is_empty() {
                "prose".into()
            } else {
                words(&t)
            }
        }
        Block::Figure { kpi: true, .. } => "KPI".into(),
        Block::Figure {
            caption, name: n, ..
        } => {
            let cap: String = caption.iter().map(text_of).collect::<Vec<_>>().join(" ");
            match cap
                .split('.')
                .next()
                .filter(|h| h.starts_with("Figure ") && h.len() < 14)
            {
                Some(h) => format!("{h}{}", name(n)),
                None => format!("figure{}", name(n)),
            }
        }
        Block::Table { text, name: n } => format!(
            "table{} {} rows)",
            n.as_ref()
                .map(|n| format!(" ({n},"))
                .unwrap_or_else(|| " (".into()),
            text.rows.len()
        ),
        Block::Note(_) => "note".into(),
        Block::Callout { title: Some(t), .. } => format!("callout “{t}”"),
        Block::Callout { .. } => "callout".into(),
        Block::SpeakerNotes(_) | Block::Slide { .. } => String::new(),
    }
}

/// A callout's paragraphs: its title (a label on a template) and its text.
fn callout_paras(title: &Option<String>, nodes: &[Value], tpl: bool) -> Vec<Para> {
    let mut paras = Vec::new();
    if let Some(t) = title {
        let lvl = if tpl { LABEL } else { 0 };
        paras.push(para(vec![run(t, true, false, false)], lvl));
    }
    paras.extend(paras_of(nodes));
    paras
}

/// The LaTeX of a paragraph that is one formula set apart (#1551).
fn display_math(n: &Value) -> Option<String> {
    let c = n.get("c").and_then(Value::as_array)?;
    let mut real = c
        .iter()
        .filter(|x| !x.as_str().is_some_and(|s| s.trim().is_empty()));
    let m = real.next()?;
    if real.next().is_some()
        || m.get("t").and_then(Value::as_str) != Some("math")
        || m.get("display").and_then(Value::as_bool) != Some(true)
    {
        return None;
    }
    m.get("tex").and_then(Value::as_str).map(str::to_string)
}

/// Whether the block after `blocks[i]` starts another slide (or there is none).
fn ends_slide(blocks: &[Block], i: usize) -> bool {
    matches!(
        blocks.get(i + 1),
        None | Some(Block::Part(_) | Block::Section(_) | Block::Appendix(_) | Block::Slide { .. })
    )
}

/// The deck, built; [`Deck::finish`] writes it.
fn build(doc: &Doc, template: Option<&[u8]>) -> Result<Deck, String> {
    let ours = template.and_then(our_look);
    let mut d = match template {
        // a deck in the built-in look: that look again, not a template's
        _ if ours.is_some() => Deck::new(with_defaults(&ours.unwrap_or_default()), None),
        Some(b) => Deck::new(template_look(), Some(Template::read(b)?)),
        None => Deck::new(with_defaults(&doc.look), None),
    };
    d.title_slide(doc);
    let figures = doc.figures();
    let mut fig = 0;
    let mut kpis: Vec<(Vec<u8>, f64, f64)> = Vec::new();
    for (bi, b) in doc.blocks.iter().enumerate() {
        // on a template, a callout that ends its slide sits at the foot: the
        // blocks before it keep its room free
        d.reserve = 0.0;
        if d.tpl.is_some() && ends_slide(&doc.blocks, bi + 1) {
            if let Some(Block::Callout { title, nodes, .. }) = doc.blocks.get(bi + 1) {
                let paras = callout_paras(title, nodes, true);
                d.reserve = d.text_h(&paras, d.text_pt(), d.f.bw) + 0.15;
            }
        }
        if !matches!(b, Block::Figure { kpi: true, .. }) && !kpis.is_empty() {
            d.kpi_row(std::mem::take(&mut kpis));
        }
        let item = item_of(b);
        if !item.is_empty() && !(item == "KPI" && d.item == "KPI") {
            d.item = item;
        }
        match b {
            Block::Part(t) | Block::Appendix(t) => {
                d.heads += 1;
                d.heading(t, true)
            }
            Block::Section(t) => {
                d.heads += 1;
                d.heading(t, false)
            }
            Block::Prose(title, nodes) => {
                if let Some(t) = title {
                    let pt = d.text_pt();
                    d.text_block(&[para(vec![run(t, true, false, false)], 0)], pt, None);
                }
                // #1516: a ```{=shapes} block draws its boxes and arrows where
                // it stands; the text around it flows as before
                let mut text: Vec<Value> = Vec::new();
                for n in nodes.iter().chain(std::iter::once(&Value::Null)) {
                    let shapes = (n.get("raw").and_then(Value::as_str) == Some("shapes"))
                        .then(|| serde_json::from_str::<Value>(&text_of(n)).ok())
                        .flatten();
                    // #1522: a paragraph of pictures only (`![alt](assets/x.jpg)`)
                    let pics = image_paragraph(n);
                    // #1523: a list whose items start in bold (an agenda)
                    let numbered = numbered_items(n);
                    // #1516 S4: columns
                    if n.get("raw").and_then(Value::as_str) == Some("columns") {
                        let paras = paras_of(&std::mem::take(&mut text));
                        if !paras.is_empty() {
                            let pt = d.text_pt();
                            d.text_block(&paras, pt, None);
                        }
                        d.columns(n);
                        continue;
                    }
                    // #1551: a formula set apart: a picture of it, centred
                    if let Some(tex) = display_math(n) {
                        let paras = paras_of(&std::mem::take(&mut text));
                        if !paras.is_empty() {
                            let pt = d.text_pt();
                            d.text_block(&paras, pt, None);
                        }
                        if !d.math_picture(&tex) {
                            text.push(n.clone());
                        }
                        continue;
                    }
                    // a Markdown table: a native table
                    if n.get("t").and_then(Value::as_str) == Some("table") {
                        let paras = paras_of(&std::mem::take(&mut text));
                        if !paras.is_empty() {
                            let pt = d.text_pt();
                            d.text_block(&paras, pt, None);
                        }
                        d.md_table(n);
                        continue;
                    }
                    if shapes.is_some() || pics.is_some() || numbered.is_some() || n.is_null() {
                        let paras = paras_of(&std::mem::take(&mut text));
                        if !paras.is_empty() {
                            let pt = d.text_pt();
                            d.text_block(&paras, pt, None);
                        }
                        if let Some(v) = shapes {
                            d.shapes(&crate::shapes::Shapes::from_json(&v));
                        }
                        if let Some(items) = numbered {
                            d.numbered(&items);
                        }
                        let pics = pics.unwrap_or_default();
                        // several pictures: side by side (#1522)
                        if pics.len() > 1 && pics.iter().all(|(s, _)| pic_of(s).is_some()) {
                            d.picture_row(
                                pics.iter()
                                    .filter_map(|(s, a)| Some((pic_of(s)?, a.clone())))
                                    .collect(),
                            );
                            continue;
                        }
                        for (src, alt) in pics {
                            match pic_of(&src) {
                                Some(p) => d.slide_picture(p, &alt),
                                None => d.text_block(
                                    &[para(vec![run(&alt, false, true, false)], 0)],
                                    16.0,
                                    None,
                                ),
                            }
                        }
                    } else {
                        text.push(n.clone());
                    }
                }
            }
            Block::Figure { caption, kpi, .. } => {
                let svg = figures.get(fig).cloned().unwrap_or_default();
                fig += 1;
                // #1604: a native chart, when it was asked for and can be
                match doc.native.iter().find(|n| n.0 == bi).map(|n| &n.1) {
                    Some(Native::Chart(c)) => {
                        let cap: String = caption.iter().map(text_of).collect::<Vec<_>>().join(" ");
                        d.chart(c, cap.trim())?;
                        continue;
                    }
                    Some(Native::Picture(why)) => {
                        // (its slide is known once it is drawn)
                        d.not_editable.push((0, d.item.clone(), why.clone()));
                    }
                    None => {}
                }
                let (png, w, h) = rasterize(&svg)?;
                if *kpi {
                    kpis.push((png, w, h));
                } else {
                    let cap: String = caption.iter().map(text_of).collect::<Vec<_>>().join(" ");
                    d.picture(
                        Pic {
                            bytes: png,
                            ext: "png",
                            w,
                            h,
                        },
                        cap.trim(),
                    );
                }
            }
            Block::Table { text, .. } => d.table(text),
            Block::Note(t) => {
                d.text_block(&[para(vec![run(t, false, true, false)], 0)], 11.0, None)
            }
            Block::SpeakerNotes(t) => d.speaker_notes(t),
            Block::Slide {
                layout,
                subtitle,
                picture,
                background,
                position,
            } => {
                d.next_slide = Some(NextSlide {
                    layout: layout.clone(),
                    subtitle: subtitle.clone(),
                    picture: picture.clone(),
                    background: background.clone(),
                    position: position.clone(),
                })
            }
            Block::Callout { kind, title, nodes } => {
                let paras = callout_paras(title, nodes, d.tpl.is_some());
                // a note takes the accent colour; on a template, its text size
                let accent = d.look.accent.clone();
                let bar = match kind.as_str() {
                    "warning" => "B45309",
                    "success" => "15803D",
                    _ => accent.as_str(),
                };
                let pt = if d.tpl.is_some() { d.text_pt() } else { 15.0 };
                d.text_block(&paras, pt, Some(bar));
            }
        }
    }
    if !kpis.is_empty() {
        d.kpi_row(kpis);
    }
    Ok(d)
}

/// A theme without colours (a document made by hand): the default look.
fn with_defaults(l: &Look) -> Look {
    let or = |v: &str, d: &str| {
        if v.is_empty() {
            d.to_string()
        } else {
            v.to_string()
        }
    };
    Look {
        bg: or(&l.bg, "FFFFFF"),
        ink: or(&l.ink, "1F2937"),
        muted: or(&l.muted, "6B7280"),
        line: or(&l.line, "D1D5DB"),
        heading: or(&l.heading, "111827"),
        accent: or(&l.accent, "2563EB"),
        card: or(&l.card, "F3F4F6"),
        font: or(&l.font, "Calibri"),
    }
}

/// The look of a deck this program wrote without a template (as `import`
/// sets one up as the `reference-doc`, #1597): its theme's colours and font.
/// `None` for any other file, and for one of ours whose master or layouts
/// were changed (a logo, moved placeholders): that is a template.
fn our_look(b: &[u8]) -> Option<Look> {
    let parts = unzip(b).ok()?;
    let text = |name: &str| {
        parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
    };
    let of = |dir: &str| -> Vec<String> {
        parts
            .iter()
            .filter(|(n, _)| n.starts_with(dir) && n.ends_with(".xml"))
            .map(|(n, _)| n.clone())
            .collect()
    };
    let (masters, layouts) = (of("ppt/slideMasters/"), of("ppt/slideLayouts/"));
    let ([master], 2) = (&masters[..], layouts.len()) else {
        return None;
    };
    // only placeholders, the master's where they were put
    let plain = |xml: &str| {
        !["<p:pic>", "<p:grpSp>", "<p:cxnSp>", "<p:graphicFrame"]
            .iter()
            .any(|t| xml.contains(t))
            && elements(xml, "p:sp").all(|sp| start_tag(sp, "p:ph").is_some())
    };
    let places = |xml: &str| -> Vec<[Option<String>; 4]> {
        elements(xml, "p:sp")
            .map(|sp| {
                let at = |t: &str, k: &str| {
                    start_tag(sp, t)
                        .and_then(|t| attr(t, k))
                        .map(str::to_string)
                };
                [
                    at("a:off", "x"),
                    at("a:off", "y"),
                    at("a:ext", "cx"),
                    at("a:ext", "cy"),
                ]
            })
            .collect()
    };
    let m = text(master)?;
    if !plain(&m)
        || places(&m) != places(&content_phs())
        || !layouts.iter().all(|l| text(l).is_some_and(|x| plain(&x)))
    {
        return None;
    }
    let pres = text("ppt/presentation.xml")?;
    let size = start_tag(&pres, "p:sldSz")?;
    if attr(size, "cx") != Some(e(W).to_string().as_str())
        || attr(size, "cy") != Some(e(H).to_string().as_str())
    {
        return None;
    }
    let rels = text(&(master.replace("slideMasters/", "slideMasters/_rels/") + ".rels"))?;
    let theme = elements(&rels, "Relationship")
        .filter_map(|r| attr(r, "Target"))
        .map(|t| resolve_part("ppt/slideMasters", t))
        .find(|t| t.starts_with("ppt/theme/"))
        .and_then(|t| text(&t))?;
    let named = |t: &str| start_tag(&theme, t).and_then(|t| attr(t, "name")) == Some("Report");
    if !named("a:clrScheme") || !named("a:fontScheme") {
        return None;
    }
    let colour = |t: &str| {
        let (a, b) = element_at(&theme, t, 0)?;
        let el = &theme[a..b];
        start_tag(el, "a:srgbClr")
            .and_then(|t| attr(t, "val"))
            .or_else(|| start_tag(el, "a:sysClr").and_then(|t| attr(t, "lastClr")))
            .map(str::to_string)
    };
    let (a, b) = element_at(&theme, "a:minorFont", 0)?;
    Some(Look {
        bg: colour("a:lt1")?,
        ink: colour("a:dk1")?,
        muted: colour("a:accent2")?,
        // (the file doesn't say it: the default theme's)
        line: "E5E7EB".into(),
        heading: colour("a:dk2")?,
        accent: colour("a:accent1")?,
        card: colour("a:lt2")?,
        font: start_tag(&theme[a..b], "a:latin")
            .and_then(|t| attr(t, "typeface"))
            .map(crate::report_import::unescape)?,
    })
}

/// A template's look: its theme's colours by their scheme names (so a dark
/// master stays readable) and its body font.
fn template_look() -> Look {
    Look {
        bg: "@bg1".into(),
        ink: "@tx1".into(),
        muted: "@tx1/65/35".into(),
        line: "@tx1/25/75".into(),
        heading: "@tx2".into(),
        accent: "@accent1".into(),
        card: "@accent1/15/85".into(),
        font: "+mn-lt".into(),
    }
}

/// A colour: `RRGGBB`, or `@name` / `@name/mod/off` — a theme colour (its
/// luminance times mod plus off, in percent).
fn clr(v: &str) -> String {
    match v.strip_prefix('@') {
        Some(s) => {
            let mut it = s.split('/');
            let name = it.next().unwrap_or("tx1");
            let m: Vec<u32> = it.filter_map(|x| x.parse().ok()).collect();
            let mods = match m[..] {
                [a, b] => format!(
                    "<a:lumMod val=\"{}\"/><a:lumOff val=\"{}\"/>",
                    a * 1000,
                    b * 1000
                ),
                _ => String::new(),
            };
            format!("<a:schemeClr val=\"{}\">{mods}</a:schemeClr>", esc(name))
        }
        None => format!("<a:srgbClr val=\"{}\"/>", esc(v)),
    }
}

/// What else a run of text may be: struck through, a link (#1597).
#[derive(Clone, Debug, Default, PartialEq)]
struct Extra {
    strike: bool,
    link: Option<String>,
}

/// A run of text: (text, bold, italic, code, struck or a link).
type Run = (String, bool, bool, bool, Extra);
/// A paragraph: its runs and its list level (0 none, 1 a bullet).
type Para = (Vec<Run>, u8);

fn run(t: &str, b: bool, i: bool, code: bool) -> Run {
    (t.to_string(), b, i, code, Extra::default())
}
fn para(runs: Vec<Run>, level: u8) -> Para {
    (runs, level)
}

fn text_of(n: &Value) -> String {
    match n {
        Value::String(s) => s.clone(),
        Value::Object(m) => m
            .get("c")
            .and_then(Value::as_array)
            .map(|c| c.iter().map(text_of).collect())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// Inline nodes as runs (bold, italic, code, struck and links kept).
fn runs_of(nodes: &[Value], b: bool, i: bool, code: bool, out: &mut Vec<Run>) {
    runs_in(nodes, (b, i, code), &Extra::default(), out);
}

fn runs_in(nodes: &[Value], marks: (bool, bool, bool), x: &Extra, out: &mut Vec<Run>) {
    let (b, i, code) = marks;
    for n in nodes {
        match n {
            Value::String(s) => out.push((s.clone(), b, i, code, x.clone())),
            Value::Object(m) => {
                let c: &[Value] = m.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                match m.get("t").and_then(Value::as_str).unwrap_or("") {
                    "b" => runs_in(c, (true, i, code), x, out),
                    "i" => runs_in(c, (b, true, code), x, out),
                    "code" => runs_in(c, (b, i, true), x, out),
                    "del" => {
                        let x = Extra {
                            strike: true,
                            ..x.clone()
                        };
                        runs_in(c, marks, &x, out)
                    }
                    // a web or mail address; one inside the report is text
                    "a" => {
                        let link = m
                            .get("href")
                            .and_then(Value::as_str)
                            .filter(|h| {
                                ["http://", "https://", "mailto:"]
                                    .iter()
                                    .any(|s| h.starts_with(s))
                            })
                            .map(str::to_string);
                        runs_in(c, marks, &Extra { link, ..x.clone() }, out)
                    }
                    "br" => out.push(run("\n", b, i, code)),
                    "img" => out.push(run(
                        m.get("alt").and_then(Value::as_str).unwrap_or(""),
                        b,
                        true,
                        code,
                    )),
                    _ => runs_in(c, marks, x, out),
                }
            }
            _ => {}
        }
    }
}

/// A list's items as paragraphs at `depth` (1 the outermost), the lists in
/// an item one level deeper (#1597).
fn list_paras(items: &[Value], ordered: bool, depth: u8, out: &mut Vec<Para>) {
    let lvl = if ordered { NUMBERED + depth - 1 } else { depth };
    for li in items.iter().filter(|x| x.is_object()) {
        let lc: &[Value] = li.get("c").and_then(Value::as_array).map_or(&[], |a| a);
        let kind = |x: &Value| {
            x.get("t")
                .and_then(Value::as_str)
                .filter(|t| matches!(*t, "ul" | "ol"))
                .map(|t| t == "ol")
        };
        let text: Vec<Value> = lc.iter().filter(|x| kind(x).is_none()).cloned().collect();
        let mut r = Vec::new();
        runs_of(&text, false, false, false, &mut r);
        out.push(para(r, lvl));
        for x in lc {
            if let Some(ordered) = kind(x) {
                let c: &[Value] = x.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                list_paras(c, ordered, (depth + 1).min(9), out);
            }
        }
    }
}

/// A list paragraph's depth (1 the outermost) and whether it is numbered.
fn list_level(lvl: u8) -> Option<(u8, bool)> {
    match lvl {
        1..=9 => Some((lvl, false)),
        NUMBERED..=41 => Some((lvl - NUMBERED + 1, true)),
        _ => None,
    }
}

/// A box's Markdown text as paragraphs (#1516).
fn box_paras(md: &str) -> Vec<Para> {
    let mut image = |_: &str| None;
    let mut o = crate::markdown_html::Opts {
        breaks: true,
        tex_text: true,
        image: &mut image,
    };
    paras_of(&crate::report_pdf::html_nodes(
        &crate::markdown_html::render(md, &mut o),
    ))
}

/// Block nodes as paragraphs (lists as bullets, code as monospace lines);
/// raw Typst is for the PDF only.
fn paras_of(nodes: &[Value]) -> Vec<Para> {
    let mut out = Vec::new();
    for n in nodes {
        let Value::Object(m) = n else {
            if let Value::String(s) = n {
                if !s.trim().is_empty() {
                    out.push(para(vec![run(s.trim(), false, false, false)], 0));
                }
            }
            continue;
        };
        let c: &[Value] = m.get("c").and_then(Value::as_array).map_or(&[], |a| a);
        match m.get("t").and_then(Value::as_str).unwrap_or("") {
            t @ ("ul" | "ol") => list_paras(c, t == "ol", 1, &mut out),
            "pre" => {
                // raw Typst is the PDF's; shapes are drawn by Deck::shapes
                if m.get("raw").is_some() {
                    continue;
                }
                for line in text_of(n).trim_end_matches('\n').split('\n') {
                    out.push(para(vec![run(line, false, false, true)], 0));
                }
            }
            "h" => {
                let mut r = Vec::new();
                runs_of(c, true, false, false, &mut r);
                let lvl = match m.get("level").and_then(Value::as_u64) {
                    Some(3) => BLOCK_HEAD,
                    Some(4..) => LABEL,
                    _ => 0,
                };
                out.push(para(r, lvl));
            }
            "hr" => {}
            _ => {
                let mut r = Vec::new();
                runs_of(c, false, false, false, &mut r);
                if r.iter().any(|x| !x.0.trim().is_empty()) {
                    let italic = r.iter().all(|x| x.2 || x.0.trim().is_empty());
                    out.push(para(r, if italic { TAGLINE } else { 0 }));
                }
            }
        }
    }
    out
}

/// How tall `paras` set at `pt` points are in a box `width` inches wide
/// (an estimate: half an em a character, 1.25 lines).
fn text_height(paras: &[Para], pt: f64, width: f64) -> f64 {
    let per_line = ((width - 0.2) * 72.0 / (pt * 0.5)).max(10.0);
    let lines: f64 = paras
        .iter()
        .map(|(r, lvl)| {
            let n: usize = r.iter().map(|x| x.0.chars().count()).sum();
            match *lvl {
                // larger, and room above
                BLOCK_HEAD => (n as f64 * 1.4 / per_line).ceil().max(1.0) * 1.4 + 0.4,
                LABEL => (n as f64 * 0.8 / per_line).ceil().max(1.0) * 0.8 + 0.4,
                TAGLINE => (n as f64 / per_line).ceil().max(1.0),
                l => {
                    let depth = list_level(l).map_or(0, |x| x.0);
                    ((n as f64 + 4.0 * depth as f64) / per_line).ceil().max(1.0)
                }
            }
        })
        .sum();
    lines * pt * 1.25 / 72.0 + 0.25
}

/// [`text_height`] for a template that sets its line spacing (`pct`): its
/// lines at 1.2 em times that, plus the space after each paragraph.
fn text_height_spaced(paras: &[Para], pt: f64, width: f64, pct: f64) -> f64 {
    // (a proportional text font: under half an em a character)
    let per_line = ((width - 0.2) * 72.0 / (pt * 0.42)).max(10.0);
    // body lines at the template's spacing (measured: about 1.05 em times
    // it); headings and labels are set single-spaced
    let body = 1.05 * (pct / 100.0).max(1.0);
    let n_paras = paras.len();
    let points: f64 = paras
        .iter()
        .enumerate()
        .map(|(k, (r, lvl))| {
            let n = r.iter().map(|x| x.0.chars().count()).sum::<usize>() as f64;
            let (size, line, before, after) = match *lvl {
                BLOCK_HEAD => (1.4, 1.2, 6.0, 3.0),
                LABEL => (0.8, 1.2, 6.0, 3.0),
                0 | TAGLINE => (1.0, body, 0.0, 6.0),
                _ => (1.0, body, 0.0, 4.0),
            };
            let deeper = list_level(*lvl).map_or(0, |x| x.0.saturating_sub(1));
            let n = n + 4.0 * f64::from(deeper);
            let lines = (n * size / per_line).ceil().max(1.0);
            // no space before the first paragraph, none after the last
            let before = if k == 0 { 0.0 } else { before };
            let after = if k + 1 == n_paras { 0.0 } else { after };
            lines * pt * size * line + before + after
        })
        .sum();
    points / 72.0 + 0.12
}

/// Paragraph levels past the bullets: a block heading (`###` on a slide)
/// and a label (`####`).
const BLOCK_HEAD: u8 = 30;
const LABEL: u8 = 31;
/// A paragraph all in italics on a template's slide: a tagline, in grey.
const TAGLINE: u8 = 32;
/// An item of a numbered list (1., 2., …); one deeper, one more, to 41.
const NUMBERED: u8 = 33;

/// A box drawn on a slide (#1516): its id, the shape's id in the slide,
/// its place (inches: x, y, w, h) and kind.
type PlacedBox = (String, u32, (f64, f64, f64, f64), String);

struct Slide {
    /// the smallest body text set on it, in points (#1549)
    min_pt: f64,
    shapes: String,
    images: Vec<(String, Vec<u8>)>,
    /// its native charts (#1604): number, chart part, workbook
    charts: Vec<(u32, String, Vec<u8>)>,
    /// the headings so far when it was started (#1597)
    head: usize,
    title_slide: bool,
    /// its template layout (#1521, a file in `ppt/slideLayouts/`), if not
    /// the content layout
    layout: Option<String>,
    /// picture placeholders of its layout filled so far (#1522)
    pics_placed: usize,
    /// the length of its shapes' start that lies behind the rest: the
    /// background and placeholder pictures (#1522)
    back: usize,
    /// speaker notes (P3, `::: notes`), each a block of lines
    notes: Vec<String>,
    /// #1516: its boxes so far — id, the shape's id in the slide, place
    /// (inches: x, y, w, h) and kind — for the arrows that connect them
    boxes: Vec<PlacedBox>,
    /// for the layout report (#1507): its title, what is on it, how full
    title: String,
    items: Vec<String>,
    fill: f64,
}

/// The next heading's slide (#1521, #1522): its layout name, subtitle,
/// picture and background picture (`data:` URIs).
#[derive(Default)]
struct NextSlide {
    layout: Option<String>,
    subtitle: Option<String>,
    picture: Option<String>,
    background: Option<String>,
    position: Option<String>,
}

/// A picture for a slide: its bytes, file extension (`png`, `jpeg`,
/// `gif`) and size in pixels.
struct Pic {
    bytes: Vec<u8>,
    ext: &'static str,
    w: f64,
    h: f64,
}

/// A `data:` URI as a picture PowerPoint shows (#1522): PNG, JPEG and GIF
/// as they are, SVG drawn to PNG; `None` for anything else.
fn pic_of(src: &str) -> Option<Pic> {
    let (mime, bytes) = crate::image::decode_data_uri(src)?;
    let mime = mime.to_ascii_lowercase();
    if mime == "image/svg+xml" {
        let (png, w, h) = rasterize(std::str::from_utf8(&bytes).ok()?).ok()?;
        return Some(Pic {
            bytes: png,
            ext: "png",
            w,
            h,
        });
    }
    let ext = match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpeg",
        "image/gif" => "gif",
        _ => return None,
    };
    let (w, h) = crate::image::intrinsic_size(&bytes, &mime)?;
    Some(Pic { bytes, ext, w, h })
}

/// A paragraph holding only pictures (#1522): their `src` and alt text.
fn image_paragraph(n: &Value) -> Option<Vec<(String, String)>> {
    if n.get("t").and_then(Value::as_str) != Some("p") {
        return None;
    }
    let mut out = Vec::new();
    for c in n.get("c").and_then(Value::as_array)? {
        match c {
            Value::String(s) if s.trim().is_empty() => {}
            Value::Object(m) if m.get("t").and_then(Value::as_str) == Some("img") => {
                let get = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                out.push((get("src"), get("alt")));
            }
            _ => return None,
        }
    }
    (!out.is_empty()).then_some(out)
}

/// An ordered list whose items each start in bold (#1523): per item its
/// bold text and the rest; `None` for any other node.
/// A built-in card's text size, points (#1568: the slides' 14 pt floor).
const CARD_BODY_PT: f64 = 14.0;

/// Whether a box's icon draws here (#1523: a name the icons have).
fn has_icon(s: &crate::shapes::Shape) -> bool {
    s.icon.as_deref().and_then(crate::icons::path).is_some()
}

fn numbered_items(n: &Value) -> Option<Vec<(String, String)>> {
    if n.get("t").and_then(Value::as_str) != Some("ol") {
        return None;
    }
    let mut out = Vec::new();
    for li in n
        .get("c")
        .and_then(Value::as_array)?
        .iter()
        .filter(|x| x.is_object())
    {
        let c: Vec<&Value> = li
            .get("c")
            .and_then(Value::as_array)?
            .iter()
            .filter(|x| !x.as_str().is_some_and(|s| s.trim().is_empty()))
            .collect();
        let first = c.first()?;
        let nested = |x: &&Value| matches!(x.get("t").and_then(Value::as_str), Some("ul" | "ol"));
        if first.get("t").and_then(Value::as_str) != Some("b") || c.iter().any(nested) {
            return None;
        }
        let rest: String = c[1..]
            .iter()
            .map(|x| text_of(x))
            .collect::<String>()
            .trim()
            .to_string();
        out.push((text_of(first).trim().to_string(), rest));
    }
    (!out.is_empty()).then_some(out)
}

/// `<a:srcRect>` cropping a `pw` × `ph` picture to fill a `w` × `h` frame
/// (centred), empty when the shapes match.
#[cfg(test)]
fn cover_crop(pw: f64, ph: f64, w: f64, h: f64) -> String {
    cover_crop_at(pw, ph, w, h, (0.5, 0.5))
}

/// [`cover_crop`] keeping the part at `at` (0 left / top … 1 right /
/// bottom) — `picture-position=` (#1522).
fn cover_crop_at(pw: f64, ph: f64, w: f64, h: f64, at: (f64, f64)) -> String {
    let (ia, ta) = (pw / ph.max(1.0), w / h.max(1e-6));
    let split = |keep: f64, f: f64| {
        let cut = 1.0 - keep;
        let a = (cut * f * 100_000.0).round() as i64;
        (a, (cut * 100_000.0).round() as i64 - a)
    };
    if (ia - ta).abs() < 1e-3 {
        String::new()
    } else if ia > ta {
        let (l, r) = split(ta / ia, at.0);
        format!("<a:srcRect l=\"{l}\" r=\"{r}\"/>")
    } else {
        let (t, b) = split(ia / ta, at.1);
        format!("<a:srcRect t=\"{t}\" b=\"{b}\"/>")
    }
}

/// `picture-position=` as the fractions [`cover_crop_at`] keeps.
fn position_of(p: Option<&str>) -> (f64, f64) {
    let p = p.unwrap_or("").to_ascii_lowercase();
    let x = if p.contains("left") {
        0.0
    } else if p.contains("right") {
        1.0
    } else {
        0.5
    };
    let y = if p.contains("top") {
        0.0
    } else if p.contains("bottom") {
        1.0
    } else {
        0.5
    };
    (x, y)
}

/// Where a slide's blocks go (inches): the slide's size, the content
/// area's left edge, width, top and bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    w: f64,
    h: f64,
    x: f64,
    bw: f64,
    top: f64,
    bottom: f64,
}

const BUILT_IN: Frame = Frame {
    w: W,
    h: H,
    x: MX,
    bw: W - 2.0 * MX,
    top: BODY_TOP,
    bottom: BODY_BOTTOM,
};

struct Deck {
    look: Look,
    /// the company template (P2), else the built-in master
    tpl: Option<Template>,
    f: Frame,
    slides: Vec<Slide>,
    /// where the next block goes on the current slide (inches)
    y: f64,
    /// the current slide's title, for a continuation
    title: String,
    /// the slide holds only its title so far
    fresh: bool,
    ids: u32,
    pics: u32,
    /// headings so far (#1597)
    heads: usize,
    /// the block being placed, as a layout item (#1507)
    item: String,
    /// charts drawn smaller than their size to fit: (slide, item, share)
    shrunk: Vec<(usize, String, f64)>,
    /// the next heading's slide (#1521): its layout name and subtitle
    next_slide: Option<NextSlide>,
    /// where a cropped slide picture is kept (`picture-position=`, #1522)
    pic_at: (f64, f64),
    /// layouts asked for that the template lacks: (slide, name)
    missing_layouts: Vec<(usize, String)>,
    /// text set smaller to fit (#1529): (slide, what, share, cut)
    fitted: Vec<(usize, String, f64, bool)>,
    /// the text size of the columns being placed (one for all of them)
    col_pt: Option<f64>,
    /// room kept free at the slide's foot (for a closing callout)
    reserve: f64,
    /// the text size share of the row of template cards being drawn
    card_share: Option<f64>,
    /// where the texts of that row start, from a card's top
    card_text_y: Option<f64>,
    /// the number a list's next part starts at (#1597); 0: from one
    num_start: usize,
    /// arrows not drawn: (slide, from, to) (#1597)
    lost_arrows: Vec<(usize, String, String)>,
    /// native charts so far (their parts' numbers, #1604)
    charts: u32,
    /// charts that stay pictures: (slide, figure, why)
    not_editable: Vec<(usize, String, String)>,
}

impl Deck {
    fn new(look: Look, tpl: Option<Template>) -> Self {
        let f = tpl.as_ref().map_or(BUILT_IN, |t| t.frame);
        // a template that is a deck of ours has pictures named as ours: the
        // new ones count on from them, two files of one name break the
        // package (#1597)
        let last = |stem: &str| {
            tpl.iter()
                .flat_map(|t| &t.parts)
                .filter_map(|(n, _)| n.strip_prefix(stem)?.split('.').next()?.parse::<u32>().ok())
                .max()
                .unwrap_or(0)
        };
        let pics = last("ppt/media/anofox-image");
        let charts = last("ppt/charts/anofox-chart").max(last("ppt/embeddings/anofox-data"));
        Deck {
            look,
            tpl,
            f,
            slides: Vec::new(),
            y: f.top,
            title: String::new(),
            fresh: true,
            ids: 1,
            pics,
            item: String::new(),
            shrunk: Vec::new(),
            next_slide: None,
            pic_at: (0.5, 0.5),
            missing_layouts: Vec::new(),
            fitted: Vec::new(),
            col_pt: None,
            reserve: 0.0,
            card_share: None,
            card_text_y: None,
            num_start: 0,
            lost_arrows: Vec::new(),
            charts,
            not_editable: Vec::new(),
            heads: 0,
        }
    }

    fn id(&mut self) -> u32 {
        self.ids += 1;
        self.ids
    }

    fn runs_xml(&self, runs: &[Run], pt: f64, color: &str) -> String {
        self.runs_xml_in(runs, pt, color, &self.look.font)
    }

    /// The heading font: a template's major (title) font, else the text's.
    fn head_font(&self) -> String {
        if self.tpl.is_some() {
            "+mj-lt".into()
        } else {
            self.look.font.clone()
        }
    }

    fn runs_xml_in(&self, runs: &[Run], pt: f64, color: &str, font: &str) -> String {
        let mut x = String::new();
        for (t, b, i, code, extra) in runs {
            for (k, part) in t.split('\n').enumerate() {
                if k > 0 {
                    x.push_str("<a:br/>");
                }
                if part.is_empty() {
                    continue;
                }
                let face = if *code { "Consolas" } else { font };
                let strike = if extra.strike {
                    " strike=\"sngStrike\""
                } else {
                    ""
                };
                // (its relationship is made when the slide is written)
                let link = extra.link.as_ref().map_or(String::new(), |u| {
                    format!("<a:hlinkClick {LINK_MARK}{}\"/>", esc(u))
                });
                x.push_str(&format!(
                    "<a:r><a:rPr lang=\"en-US\" sz=\"{}\" b=\"{}\" i=\"{}\"{strike} dirty=\"0\"><a:solidFill>{}</a:solidFill><a:latin typeface=\"{}\"/>{link}</a:rPr><a:t>{}</a:t></a:r>",
                    (pt * 100.0) as u32,
                    u8::from(*b),
                    u8::from(*i),
                    clr(color),
                    esc(face),
                    esc(part)
                ));
            }
        }
        x
    }

    fn paras_xml(&self, paras: &[Para], pt: f64, color: &str) -> String {
        // a list split over slides counts on (#1597)
        let mut start = self.num_start;
        paras
            .iter()
            .enumerate()
            .map(|(k, (r, lvl))| {
                // a block heading (###) and a label (####) on a slide (no
                // space above the first paragraph of a box)
                if *lvl == BLOCK_HEAD || *lvl == LABEL {
                    let before = if k == 0 { 0 } else { 600 };
                    let (size, color) = if *lvl == BLOCK_HEAD {
                        // the text colour: tx2 is not dark on every master
                        (pt * 1.4, self.look.ink.clone())
                    } else {
                        (pt * 0.8, self.look.accent.clone())
                    };
                    let runs: Vec<Run> = r
                        .iter()
                        .map(|(t, _, i, c, x)| (t.clone(), true, *i, *c, x.clone()))
                        .collect();
                    // capitals as a format: the words stay as written (#1597)
                    let mut runs = self.runs_xml_in(&runs, size, &color, &self.head_font());
                    if *lvl == LABEL {
                        runs = runs.replace(" dirty=\"0\">", " cap=\"all\" dirty=\"0\">");
                    }
                    return format!(
                        "<a:p><a:pPr marL=\"0\" indent=\"0\"><a:spcBef><a:spcPts val=\"{before}\"/></a:spcBef><a:spcAft><a:spcPts val=\"300\"/></a:spcAft><a:buNone/></a:pPr>{}<a:endParaRPr lang=\"en-US\" sz=\"{}\"/></a:p>",
                        runs,
                        (size * 100.0) as u32
                    );
                }
                // the template's line spacing
                let ln = self
                    .tpl
                    .as_ref()
                    .and_then(|t| t.line_pct)
                    .map(|p| format!("<a:lnSpc><a:spcPct val=\"{}\"/></a:lnSpc>", (p * 1000.0).round() as i64))
                    .unwrap_or_default();
                // a tagline: grey on a template, else as text
                let color = if *lvl == TAGLINE && self.tpl.is_some() {
                    self.look.muted.clone()
                } else {
                    color.to_string()
                };
                let color = color.as_str();
                if !matches!(list_level(*lvl), Some((d, n)) if n || d > 1) {
                    start = 0;
                }
                let ppr = if let Some((depth, numbered)) = list_level(*lvl) {
                    let mark = if numbered {
                        let at = if start > 1 && depth == 1 {
                            format!(" startAt=\"{start}\"")
                        } else {
                            String::new()
                        };
                        format!("<a:buFont typeface=\"+mn-lt\"/><a:buAutoNum type=\"arabicPeriod\"{at}/>")
                    } else {
                        "<a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/>".to_string()
                    };
                    let nth = if depth > 1 {
                        format!(" lvl=\"{}\"", depth - 1)
                    } else {
                        String::new()
                    };
                    format!("<a:pPr marL=\"{}\"{nth} indent=\"-285750\">{ln}<a:spcAft><a:spcPts val=\"400\"/></a:spcAft>{mark}</a:pPr>", 285_750 * u32::from(depth))
                } else {
                    format!("<a:pPr marL=\"0\" indent=\"0\">{ln}<a:spcAft><a:spcPts val=\"600\"/></a:spcAft><a:buNone/></a:pPr>")
                };
                format!("<a:p>{ppr}{}<a:endParaRPr lang=\"en-US\" sz=\"{}\"/></a:p>", self.runs_xml(r, pt, color), (pt * 100.0) as u32)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn text_shape(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        body: &str,
        fill: Option<&str>,
        bar: Option<&str>,
    ) -> String {
        let id = self.id();
        let fill = fill
            .map(|f| format!("<a:solidFill>{}</a:solidFill>", clr(f)))
            .unwrap_or_else(|| "<a:noFill/>".into());
        let line = bar
            .map(|_| "<a:ln><a:noFill/></a:ln>".to_string())
            .unwrap_or_default();
        let mut s = format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Text {id}\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>{fill}{line}</p:spPr>\
<p:txBody><a:bodyPr wrap=\"square\" lIns=\"{}\" tIns=\"45720\" rIns=\"91440\" bIns=\"45720\" anchor=\"t\"><a:normAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>",
            e(x), e(y), e(w), e(h),
            if bar.is_some() { 182880 } else { 91440 }
        );
        if let Some(b) = bar {
            let id = self.id();
            s.push_str(&format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Bar {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill>{}</a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
                e(x), e(y), e(0.06), e(h), clr(b)
            ));
        }
        s
    }

    /// A placeholder of the slide's layout (`ph` its `<p:ph …/>`) holding
    /// `body` (paragraphs); its place, font and colour the layout's.
    fn placeholder(&mut self, ph: &str, body: &str) -> String {
        let id = self.id();
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Placeholder {id}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody></p:sp>"
        )
    }

    /// A placeholder (`ph`, its detail `d`) holding `text` as one
    /// paragraph, its type shrunk to fit its place (#1529); `what` names it
    /// in the layout report.
    fn placeholder_fitted(
        &mut self,
        slide: usize,
        ph: &str,
        d: Option<&PhDetail>,
        text: &str,
        what: &str,
    ) -> String {
        // what the layout leaves out, from the master
        let title = d.is_some_and(|d| matches!(d.kind.as_deref(), Some("title" | "ctrTitle")));
        let inherited = self.tpl.as_ref().and_then(|t| {
            let d = d?;
            let kind = d.kind.as_deref().unwrap_or("body");
            let rect = d.rect.or_else(|| {
                t.master_phs
                    .iter()
                    .find(|m| m.0 == kind || (title && m.0 == "title"))
                    .and_then(|m| m.2)
            })?;
            let (size, bold) = match d.size {
                Some(sz) => (sz, d.bold),
                None => if title { t.title_style } else { t.body_style }?,
            };
            Some((rect, size, bold))
        });
        let f = match inherited {
            Some(((_, _, w, h), pt, bold)) => {
                let (f, cut) = fit_share(text, pt, bold, w, h);
                if f < 0.8 || cut {
                    self.fitted.push((slide, what.to_string(), f, cut));
                }
                f
            }
            None => 1.0,
        };
        let body = format!(
            "<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>",
            esc(text)
        );
        self.placeholder(ph, &body)
            .replacen("<a:bodyPr/>", &fit_body_pr(f), 1)
    }

    /// The text's size on a slide (points): a template's body text (its
    /// *Title and Content* layout's text placeholder), else 16.
    /// How tall `paras` are (inches): spaced as the template sets its text.
    fn text_h(&self, paras: &[Para], pt: f64, width: f64) -> f64 {
        match self.tpl.as_ref().and_then(|t| t.line_pct) {
            Some(p) => text_height_spaced(paras, pt, width, p),
            None => text_height(paras, pt, width),
        }
    }

    fn text_pt(&self) -> f64 {
        self.tpl.as_ref().and_then(|t| t.text_pt).unwrap_or(16.0)
    }

    /// A slide with `title` (its heading at the top).
    fn new_slide(&mut self, title: &str) {
        let shapes = if let Some(t) = &self.tpl {
            // the content layout's title placeholder, for fitting the title
            let d = t
                .layouts
                .iter()
                .find(|l| l.file == t.content_layout)
                .and_then(|l| {
                    ph_details(&l.xml)
                        .into_iter()
                        .find(|p| p.kind.as_deref() == Some("title"))
                });
            let n = self.slides.len() + 1;
            self.placeholder_fitted(n, "<p:ph type=\"title\"/>", d.as_ref(), title, "the title")
        } else {
            let (share, cut) = fit_share(title, 30.0, true, W - 2.0 * MX - 0.2, 0.85);
            if share < 0.8 || cut {
                let n = self.slides.len() + 1;
                self.fitted.push((n, "the title".into(), share, cut));
            }
            let body = self.paras_xml(
                &[para(vec![run(title, true, false, false)], 0)],
                30.0 * share,
                &self.look.heading.clone(),
            );
            let s = self.text_shape(MX, 0.4, W - 2.0 * MX, 0.9, &body, None, None);
            let mut s = as_placeholder(&s, "Title", "<p:ph type=\"title\"/>");
            let accent = clr(&self.look.accent);
            let id = self.id();
            s.push_str(&format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Rule {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill>{accent}</a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
                e(MX), e(1.25), e(1.2), e(0.05)
            ));
            s
        };
        self.slides.push(Slide {
            shapes,
            images: Vec::new(),
            charts: Vec::new(),
            head: self.heads,
            title_slide: false,
            layout: None,
            pics_placed: 0,
            min_pt: f64::MAX,
            back: 0,
            notes: Vec::new(),
            boxes: Vec::new(),
            title: title.to_string(),
            items: Vec::new(),
            fill: 0.0,
        });
        self.title = title.to_string();
        self.y = self.f.top;
        self.fresh = true;
    }

    /// Room for `h` inches more, else a continuation slide.
    fn room(&mut self, h: f64) {
        if self.slides.is_empty() || self.slides.last().is_some_and(|s| s.title_slide) {
            let t = self.title.clone();
            self.new_slide(if t.is_empty() { " " } else { &t });
        } else if self.y + h > self.f.bottom && !self.fresh {
            let t = format!("{} (cont.)", self.title.trim_end_matches(" (cont.)"));
            self.new_slide(&t);
        }
    }

    fn heading(&mut self, t: &str, part: bool) {
        // #1521: a heading with a layout or subtitle starts its own slide
        if let Some(n) = self.next_slide.take() {
            self.new_slide(t);
            self.slide_layout(t, n.layout.as_deref(), n.subtitle.as_deref());
            self.pic_at = position_of(n.position.as_deref());
            if let Some(p) = n.background.as_deref().and_then(pic_of) {
                self.background(p);
            }
            if let Some(p) = n.picture.as_deref().and_then(pic_of) {
                self.slide_picture(p, "");
            }
            self.pic_at = (0.5, 0.5);
            return;
        }
        // a section right under its part's heading shares its slide
        if !part
            && self.fresh
            && !self.slides.is_empty()
            && !self.slides.last().is_some_and(|s| s.title_slide)
        {
            let body = self.paras_xml(
                &[para(vec![run(t, true, false, false)], 0)],
                20.0,
                &self.look.accent.clone(),
            );
            let sh = self.text_shape(self.f.x, self.y, self.f.bw, 0.5, &body, None, None);
            self.push(sh, 0.55);
            self.fresh = true;
            return;
        }
        self.new_slide(t);
    }

    /// The new slide on the template layout `layout` (#1521, by name) with
    /// its placeholders filled: the title, `subtitle` in the subtitle (or
    /// body) placeholder, the slide's number among the slides on that
    /// layout ("01", "02", …) in a number placeholder. Without the layout
    /// (or a template) the subtitle is a line under the title.
    fn slide_layout(&mut self, title: &str, layout: Option<&str>, subtitle: Option<&str>) {
        let found = match (layout, &self.tpl) {
            (Some(name), Some(t)) => {
                let l = t
                    .layouts
                    .iter()
                    .find(|l| l.name.trim().eq_ignore_ascii_case(name.trim()));
                if l.is_none() {
                    self.missing_layouts
                        .push((self.slides.len(), name.trim().to_string()));
                }
                l.map(|l| {
                    let phs = ph_details(&l.xml);
                    // the first text placeholder's top: where the blocks start
                    let body_top = phs
                        .iter()
                        .zip(placeholders(&l.xml))
                        .find(|(p, _)| {
                            !p.number && matches!(p.kind.as_deref(), None | Some("body" | "obj"))
                        })
                        .and_then(|(_, r)| r.2)
                        .map(|r| r.1);
                    (l.file.clone(), phs, body_top)
                })
            }
            _ => None,
        };
        let Some((file, phs, body_top)) = found else {
            if let Some(sub) = subtitle.filter(|s| !s.trim().is_empty()) {
                self.text_block(
                    &[para(vec![run(sub.trim(), false, false, false)], 0)],
                    18.0,
                    None,
                );
                self.fresh = true;
            }
            return;
        };
        let p = |t: &str| {
            format!(
                "<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>",
                esc(t)
            )
        };
        let tag = |ph: &PhDetail| match &ph.kind {
            Some(k) => format!("<p:ph type=\"{}\" idx=\"{}\"/>", esc(k), esc(&ph.idx)),
            None => format!("<p:ph idx=\"{}\"/>", esc(&ph.idx)),
        };
        let title_ph = if phs.iter().any(|ph| ph.kind.as_deref() == Some("ctrTitle")) {
            "<p:ph type=\"ctrTitle\"/>"
        } else {
            "<p:ph type=\"title\"/>"
        };
        let title_d = phs
            .iter()
            .find(|ph| matches!(ph.kind.as_deref(), Some("title" | "ctrTitle")));
        let n = self.slides.len();
        let mut shapes = self.placeholder_fitted(n, title_ph, title_d, title, "the title");
        if let Some(ph) = phs.iter().find(|ph| ph.number) {
            let k = self
                .slides
                .iter()
                .filter(|s| s.layout.as_deref() == Some(file.as_str()))
                .count()
                + 1;
            shapes.push_str(&self.placeholder(&tag(ph), &p(&format!("{k:02}"))));
        }
        let sub_ph = phs
            .iter()
            .find(|ph| ph.kind.as_deref() == Some("subTitle"))
            .or_else(|| {
                phs.iter().find(|ph| {
                    !ph.number && matches!(ph.kind.as_deref(), None | Some("body" | "obj"))
                })
            });
        let mut sub_text = None;
        let sub = subtitle.map(str::trim).filter(|s| !s.is_empty());
        // the blocks start at the layout's content placeholder, unless the
        // subtitle takes it
        if sub.is_none() || sub_ph.is_some_and(|p| p.kind.as_deref() == Some("subTitle")) {
            if let Some(top) = body_top {
                self.y = self.y.max(top);
            }
        }
        match (sub, sub_ph) {
            (Some(sub), Some(ph)) => shapes.push_str(&self.placeholder_fitted(
                n,
                &tag(ph),
                Some(ph),
                sub,
                "the subtitle",
            )),
            (Some(sub), None) => sub_text = Some(sub.to_string()),
            _ => {}
        }
        if let Some(s) = self.slides.last_mut() {
            s.shapes = shapes;
            s.layout = Some(file);
        }
        if let Some(sub) = sub_text {
            self.text_block(&[para(vec![run(&sub, false, false, false)], 0)], 18.0, None);
            self.fresh = true;
        }
    }

    /// Speaker notes for the slide being filled (the title slide's before
    /// the first part).
    fn speaker_notes(&mut self, t: &str) {
        if let Some(s) = self.slides.last_mut().filter(|_| !t.trim().is_empty()) {
            s.notes.push(t.trim().to_string());
        }
    }

    fn push(&mut self, shapes: String, h: f64) {
        self.y += h;
        let fill = ((self.y - self.f.top) / (self.f.bottom - self.f.top)).clamp(0.0, 1.0);
        if let Some(s) = self.slides.last_mut() {
            s.shapes.push_str(&shapes);
            s.fill = s.fill.max(fill);
            if !self.item.is_empty() && s.items.last() != Some(&self.item) {
                s.items.push(self.item.clone());
            }
        }
        self.fresh = false;
    }

    /// Notes body text set at `pt` on the current slide (#1549).
    fn note_pt(&mut self, pt: f64) {
        if let Some(s) = self.slides.last_mut() {
            s.min_pt = s.min_pt.min(pt);
        }
    }

    /// A colour of a box (#1516): a theme name or `RRGGBB` as the look
    /// draws it; `None` for `none`.
    fn box_colour(&self, c: &str) -> Option<String> {
        let l = &self.look;
        Some(match c {
            "none" => return None,
            "accent" => l.accent.clone(),
            "ink" => l.ink.clone(),
            "muted" => l.muted.clone(),
            "card" => l.card.clone(),
            "bg" => l.bg.clone(),
            "line" => l.line.clone(),
            "heading" => l.heading.clone(),
            "success" => "15803D".into(),
            "warning" => "B45309".into(),
            hex => hex.to_string(),
        })
    }

    /// Boxes and arrows (#1516): native shapes with their text, and
    /// connectors glued to the boxes they join (they follow when a box is
    /// moved in PowerPoint). Placed boxes go where they say; the others in
    /// a row under what is on the slide, which then continues below them.
    /// A shape with text: `geom` a preset, `fill` / `line` its `<a:…>`
    /// fill and outline, `body` its paragraphs, no insets.
    #[allow(clippy::too_many_arguments)]
    fn sp(
        &mut self,
        name: &str,
        geom: &str,
        r: Rect,
        fill: &str,
        line: &str,
        body: &str,
        anchor: &str,
    ) -> (String, u32) {
        let id = self.id();
        let body = if body.is_empty() {
            "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>"
        } else {
            body
        };
        (
            format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{} {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"{geom}\"><a:avLst/></a:prstGeom>{fill}{line}</p:spPr>\
<p:txBody><a:bodyPr wrap=\"square\" lIns=\"0\" tIns=\"0\" rIns=\"0\" bIns=\"0\" anchor=\"{anchor}\"><a:normAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>",
                esc(name), e(r.0), e(r.1), e(r.2), e(r.3)
            ),
            id,
        )
    }

    /// A box's icon (#1523) as a native shape at `r` (inches): its Material
    /// Symbols outline as custom geometry, filled in its colour (default
    /// the accent), so it stays sharp and recolourable; `None` without one
    /// (or for a name the icons don't have).
    fn icon_sp(&mut self, s: &crate::shapes::Shape, r: Rect) -> Option<String> {
        let geom = crate::icons::custom_geometry(s.icon.as_deref()?)?;
        let colour = s
            .icon_color
            .as_deref()
            .and_then(|c| self.box_colour(c))
            .unwrap_or_else(|| self.look.accent.clone());
        let id = self.id();
        Some(format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Icon {} {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>{geom}<a:solidFill>{}</a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
            esc(s.icon.as_deref().unwrap_or("")),
            e(r.0), e(r.1), e(r.2), e(r.3),
            clr(&colour)
        ))
    }

    /// A card (#1523) at `r` (inches) as one group: the round box, its
    /// number in a badge, its title over a rule, its text, its picture at
    /// the foot. Returns the group and the box's shape id (for arrows).
    /// A card on a template's slide: a tinted panel with an accent bar on
    /// top, the number large in the accent colour, the title in the title
    /// font over a short accent rule, the text in the text font (as the PDF).
    fn card_tpl(&mut self, s: &crate::shapes::Shape, r: Rect, name: &str) -> (String, u32) {
        let (x, y, w, h) = r;
        let pad = 0.2;
        let ink = s
            .color
            .as_deref()
            .and_then(|c| self.box_colour(c))
            .unwrap_or_else(|| self.look.ink.clone());
        let accent = self.look.accent.clone();
        let fill = s
            .fill
            .as_deref()
            .and_then(|c| self.box_colour(c))
            .unwrap_or_else(|| "@accent1/10/90".into());
        let no_line = "<a:ln><a:noFill/></a:ln>";
        let solid = |c: &str| format!("<a:solidFill>{}</a:solidFill>", clr(c));
        let (mut out, box_id) = self.sp(name, "rect", r, &solid(&fill), no_line, "", "t");
        out.push_str(
            &self
                .sp(
                    "Bar",
                    "rect",
                    (x, y, w, 0.05),
                    &solid(&accent),
                    no_line,
                    "",
                    "t",
                )
                .0,
        );
        let iw = w - 2.0 * pad;
        let mut yy = y + pad + 0.05;
        let head = self.head_font();
        // #1523: an icon in the number's row, after the number
        let at = if s.number.is_some() { 0.75 } else { 0.0 };
        if let Some(icon) = self.icon_sp(s, (x + pad + at, yy, 0.45, 0.45)) {
            out.push_str(&icon);
            if s.number.is_none() {
                yy += 0.55;
            }
        }
        if let Some(n) = &s.number {
            let body = format!(
                "<a:p><a:pPr marL=\"0\" indent=\"0\"><a:buNone/></a:pPr>{}</a:p>",
                self.runs_xml_in(&[run(n, true, false, false)], 26.0, &accent, &head)
            );
            out.push_str(
                &self
                    .sp(
                        "Number",
                        "rect",
                        (x + pad, yy, iw, 0.5),
                        "<a:noFill/>",
                        "",
                        &body,
                        "t",
                    )
                    .0,
            );
            yy += 0.55;
        }
        let (title, text) = crate::shapes::card_parts(&s.text);
        if let Some(t) = title {
            let title_ink = s
                .title_color
                .as_deref()
                .and_then(|c| self.box_colour(c))
                .unwrap_or_else(|| ink.clone());
            let lines = (t.chars().count() as f64 * self.card_title_pt(s) * 0.55 / 72.0 / iw)
                .ceil()
                .max(1.0);
            let th = lines * self.card_title_pt(s) * 1.25 / 72.0;
            let body = format!(
                "<a:p><a:pPr marL=\"0\" indent=\"0\"><a:buNone/></a:pPr>{}</a:p>",
                self.runs_xml_in(
                    &[run(&t, true, false, false)],
                    self.card_title_pt(s),
                    &title_ink,
                    &head
                )
            );
            out.push_str(
                &self
                    .sp(
                        "Title",
                        "rect",
                        (x + pad, yy, iw, th),
                        "<a:noFill/>",
                        "",
                        &body,
                        "t",
                    )
                    .0,
            );
            yy += th + 0.1;
            out.push_str(
                &self
                    .sp(
                        "Rule",
                        "rect",
                        (x + pad, yy, 0.45, 0.035),
                        &solid(&accent),
                        no_line,
                        "",
                        "t",
                    )
                    .0,
            );
            yy += 0.16;
        }
        // a row of cards starts its texts at one height
        if let Some(ty) = self.card_text_y.filter(|_| s.x.is_none() || s.y.is_none()) {
            yy = yy.max(y + ty);
        }
        if !text.is_empty() {
            let th = (y + h - pad - yy).max(0.2);
            let size = s.size.unwrap_or(self.text_pt());
            let paras = box_paras(&text);
            // a row of cards shares one text size (the smallest any needs)
            let f = if s.x.is_none() || s.y.is_none() {
                self.card_share.unwrap_or_else(|| self.card_tpl_share(s, r))
            } else {
                self.card_tpl_share(s, r)
            };
            if f < 0.8 {
                self.fitted
                    .push((self.slides.len(), format!("card #{name}'s text"), f, false));
            }
            self.note_pt(size * f);
            let body = self.paras_xml(&paras, size * f, &ink);
            out.push_str(
                &self
                    .sp(
                        "Text",
                        "rect",
                        (x + pad, yy, iw, th),
                        "<a:noFill/>",
                        "",
                        &body,
                        "t",
                    )
                    .0,
            );
        }
        let gid = self.id();
        let (ox, oy, cx, cy) = (e(x), e(y), e(w), e(h));
        (
            format!(
                "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"{gid}\" name=\"Card {}\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
<p:grpSpPr><a:xfrm><a:off x=\"{ox}\" y=\"{oy}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/><a:chOff x=\"{ox}\" y=\"{oy}\"/><a:chExt cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm></p:grpSpPr>{out}</p:grpSp>",
                esc(name)
            ),
            box_id,
        )
    }

    /// The share of its text size a template card needs to fit (as
    /// [`Deck::card_tpl`] lays it out).
    /// Where a template card's text starts, from its top (inches).
    fn card_tpl_text_y(&self, s: &crate::shapes::Shape, w: f64) -> f64 {
        let iw = w - 0.4;
        let mut yy = 0.25;
        if s.number.is_some() || has_icon(s) {
            yy += 0.55;
        }
        if let (Some(t), _) = crate::shapes::card_parts(&s.text) {
            let lines = (t.chars().count() as f64 * self.card_title_pt(s) * 0.55 / 72.0 / iw)
                .ceil()
                .max(1.0);
            yy += lines * self.card_title_pt(s) * 1.25 / 72.0 + 0.26;
        }
        yy
    }

    /// A template card's title size: 1.2 times its text (#1549).
    fn card_title_pt(&self, s: &crate::shapes::Shape) -> f64 {
        s.size.unwrap_or(self.text_pt()) * 1.2
    }

    /// How tall a template card is with its text at full size (#1548);
    /// `text_y` a common text start for its row.
    /// How tall a built-in card is with its text at full size (#1568):
    /// badge row, title and rule, text, picture, as [`Self::card`] lays them.
    fn card_need(&self, s: &crate::shapes::Shape, w: f64) -> f64 {
        let pad = 0.17;
        let iw = w - 2.0 * pad;
        let mut yy = pad;
        if s.number.is_some() || has_icon(s) {
            yy += 0.52;
        }
        let (title, text) = crate::shapes::card_parts(&s.text);
        if title.is_some() {
            yy += 0.52;
        }
        if !text.is_empty() {
            let size = s.size.unwrap_or(CARD_BODY_PT);
            yy += self.text_h(&box_paras(&text), size, iw) * 1.12 + 0.1;
        }
        if s.picture.is_some() {
            yy += 1.6;
        }
        yy + pad
    }

    fn card_tpl_need(&self, s: &crate::shapes::Shape, w: f64, text_y: Option<f64>) -> f64 {
        let iw = w - 0.4;
        let yy = self.card_tpl_text_y(s, w).max(text_y.unwrap_or(0.0));
        let (_, text) = crate::shapes::card_parts(&s.text);
        if text.is_empty() {
            return yy + 0.1;
        }
        let size = s.size.unwrap_or(self.text_pt());
        yy + self.text_h(&box_paras(&text), size, iw + 0.2) * 1.12 + 0.25
    }

    fn card_tpl_share(&self, s: &crate::shapes::Shape, r: Rect) -> f64 {
        let (_, _, w, h) = r;
        let iw = w - 0.4;
        let yy = self
            .card_text_y
            .filter(|_| s.x.is_none() || s.y.is_none())
            .unwrap_or_else(|| self.card_tpl_text_y(s, w));
        let (_, text) = crate::shapes::card_parts(&s.text);
        if text.is_empty() {
            return 1.0;
        }
        let th = (h - 0.2 - yy).max(0.2);
        let size = s.size.unwrap_or(self.text_pt());
        let paras = box_paras(&text);
        let mut f: f64 = 1.0;
        // (with a little room to spare: a viewer that finds it too tight shrinks it)
        // not below the slide's floor of 14 pt (#1549)
        let floor = (14.0 / size).min(1.0);
        while f > floor + 1e-9 && self.text_h(&paras, size * f, iw + 0.2) * 1.12 > th {
            f -= 0.05;
        }
        f
    }

    fn card(&mut self, s: &crate::shapes::Shape, r: Rect, name: &str) -> (String, u32) {
        if self.tpl.is_some() {
            return self.card_tpl(s, r, name);
        }
        let (x, y, w, h) = r;
        let pad = 0.17;
        let ink = s
            .color
            .as_deref()
            .and_then(|c| self.box_colour(c))
            .unwrap_or_else(|| self.look.ink.clone());
        let fill = match s
            .fill
            .as_deref()
            // white, as the PDF (#1568: the slide's colour hid it)
            .map_or(Some("FFFFFF".to_string()), |c| self.box_colour(c))
        {
            Some(c) => format!("<a:solidFill>{}</a:solidFill>", clr(&c)),
            None => "<a:noFill/>".into(),
        };
        let line = match s.line.as_deref().and_then(|c| self.box_colour(c)) {
            Some(c) => format!(
                "<a:ln w=\"9525\"><a:solidFill>{}</a:solidFill></a:ln>",
                clr(&c)
            ),
            None => "<a:ln><a:noFill/></a:ln>".into(),
        };
        let geom = if s.kind == "rect" {
            "rect"
        } else {
            "roundRect"
        };
        let (mut out, box_id) = self.sp(name, geom, r, &fill, &line, "", "t");
        // a small corner radius, as cards have
        out = out.replacen(
            &format!("prst=\"{geom}\"><a:avLst/>"),
            &format!("prst=\"{geom}\"><a:avLst><a:gd name=\"adj\" fmla=\"val 6000\"/></a:avLst>"),
            1,
        );
        let mut yy = y + pad;
        let iw = w - 2.0 * pad;
        // #1523: an icon in the badge's row, after the badge
        let at = if s.number.is_some() { 0.52 } else { 0.0 };
        if let Some(icon) = self.icon_sp(s, (x + pad + at, yy, 0.42, 0.42)) {
            out.push_str(&icon);
            if s.number.is_none() {
                yy += 0.52;
            }
        }
        if let Some(n) = &s.number {
            let body = self
                .paras_xml(
                    &[para(vec![run(n, true, false, false)], 0)],
                    13.0,
                    &self.look.bg.clone(),
                )
                .replace("<a:pPr ", "<a:pPr algn=\"ctr\" ");
            let fill = format!("<a:solidFill>{}</a:solidFill>", clr(&ink));
            out.push_str(
                &self
                    .sp(
                        "Badge",
                        "ellipse",
                        (x + pad, yy, 0.42, 0.42),
                        &fill,
                        "<a:ln><a:noFill/></a:ln>",
                        &body,
                        "ctr",
                    )
                    .0,
            );
            yy += 0.52;
        }
        let (title, text) = crate::shapes::card_parts(&s.text);
        if let Some(t) = title {
            // #1529: a long title shrinks to its line
            let (f, cut) = fit_share(&t, 14.0, true, iw, 0.36);
            if f < 0.8 || cut {
                self.fitted
                    .push((self.slides.len(), format!("card #{name}'s title"), f, cut));
            }
            // #1523: a title in its own colour
            let title_ink = s
                .title_color
                .as_deref()
                .and_then(|c| self.box_colour(c))
                .unwrap_or_else(|| ink.clone());
            let body = self.paras_xml(
                &[para(vec![run(&t, true, false, false)], 0)],
                14.0 * f,
                &title_ink,
            );
            out.push_str(
                &self
                    .sp(
                        "Title",
                        "rect",
                        (x + pad, yy, iw, 0.36),
                        "<a:noFill/>",
                        "",
                        &body,
                        "ctr",
                    )
                    .0,
            );
            yy += 0.42;
            let rule = format!(
                "<a:solidFill>{}</a:solidFill>",
                clr(&self.look.line.clone())
            );
            out.push_str(
                &self
                    .sp(
                        "Rule",
                        "rect",
                        (x + pad, yy, iw, 0.012),
                        &rule,
                        "<a:ln><a:noFill/></a:ln>",
                        "",
                        "t",
                    )
                    .0,
            );
            yy += 0.1;
        }
        let bottom = y + h - pad;
        let pic = s.picture.as_deref().and_then(pic_of);
        let pic_h = pic.as_ref().map_or(0.0, |p| {
            (iw * p.h / p.w.max(1.0))
                .min(h * 0.4)
                .min((bottom - yy - 0.5).max(0.0))
        });
        if !text.is_empty() {
            let th = (bottom - pic_h - 0.08 - yy).max(0.2);
            // #1529: the text shrinks to the room above the picture
            let plain: String = box_paras(&text)
                .iter()
                .map(|(r, _)| r.iter().map(|x| x.0.as_str()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n\n");
            // on a slide at the 14 pt floor (#1549, #1568)
            let size = s.size.unwrap_or(CARD_BODY_PT);
            let (f, cut) = fit_share(&plain, size, false, iw, th);
            if f < 0.8 || cut {
                self.fitted
                    .push((self.slides.len(), format!("card #{name}'s text"), f, cut));
            }
            let body = self.paras_xml(&box_paras(&text), size * f, &ink);
            out.push_str(
                &self
                    .sp(
                        "Text",
                        "rect",
                        (x + pad, yy, iw, th),
                        "<a:noFill/>",
                        "",
                        &body,
                        "t",
                    )
                    .0,
            );
        }
        if let (Some(p), true) = (pic, pic_h > 0.05) {
            // the picture whole, as wide as fits, centred at the foot
            let pw = (pic_h * p.w / p.h.max(1.0)).min(iw);
            let ph = pw * p.h / p.w.max(1.0);
            let xfrm = format!(
                "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
                e(x + pad + (iw - pw) / 2.0), e(bottom - ph), e(pw), e(ph)
            );
            out.push_str(&self.pic_xml(p.bytes, p.ext, &xfrm, "", "", ""));
        }
        let gid = self.id();
        let (ox, oy, cx, cy) = (e(x), e(y), e(w), e(h));
        (
            format!(
                "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"{gid}\" name=\"Card {}\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
<p:grpSpPr><a:xfrm><a:off x=\"{ox}\" y=\"{oy}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/><a:chOff x=\"{ox}\" y=\"{oy}\"/><a:chExt cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm></p:grpSpPr>{out}</p:grpSp>",
                esc(name)
            ),
            box_id,
        )
    }

    fn shapes(&mut self, sh: &crate::shapes::Shapes) {
        if sh.is_empty() {
            return;
        }
        let unplaced = sh.shapes.iter().any(|s| s.x.is_none() || s.y.is_none());
        self.room(if unplaced { 1.2 } else { 0.0 });
        let f = self.f;
        let (mx, top, bottom) = (f.x / f.w, self.y / f.h, (f.bottom - self.reserve) / f.h);
        let mut xml = String::new();
        // template cards in rows: one text size for all of them
        // on a template, a row of cards is as tall as the tallest needs, at
        // most the room left (#1548): the bottom moves up to it
        let all_cards = sh
            .shapes
            .iter()
            .all(|s| s.card && s.h.is_none() && (s.x.is_none() || s.y.is_none()));
        // #1568: so are built-in cards
        let bottom = if all_cards && !sh.shapes.is_empty() {
            let first = sh.placed(mx, top, bottom);
            let ty = (first.len() > 1).then(|| {
                first
                    .iter()
                    .zip(&sh.shapes)
                    .map(|((_, _, _, w, _), s)| self.card_tpl_text_y(s, w * f.w))
                    .fold(0.0, f64::max)
            });
            let need = first
                .iter()
                .zip(&sh.shapes)
                .map(|((_, _, _, w, _), s)| {
                    if self.tpl.is_some() {
                        self.card_tpl_need(s, w * f.w, ty)
                    } else {
                        self.card_need(s, w * f.w)
                    }
                })
                .fold(0.0, f64::max);
            let per_row = sh.shapes.len().clamp(1, 4);
            let rows = sh.shapes.len().div_ceil(per_row) as f64;
            let gap_v = 0.021 * f.w;
            let want = top + (need * rows + gap_v * (rows - 1.0)) / f.h;
            want.min(bottom)
        } else {
            bottom
        };
        let placed = sh.placed(mx, top, bottom);
        let free_cards: Vec<(f64, &crate::shapes::Shape)> = placed
            .iter()
            .zip(&sh.shapes)
            .filter(|(_, s)| s.card && (s.x.is_none() || s.y.is_none()))
            .map(|((_, _, _, w, _), s)| (w * f.w, s))
            .collect();
        self.card_text_y = (self.tpl.is_some() && free_cards.len() > 1).then(|| {
            free_cards
                .iter()
                .map(|(w, s)| self.card_tpl_text_y(s, *w))
                .fold(0.0, f64::max)
        });
        self.card_share = if self.tpl.is_some() {
            placed
                .iter()
                .zip(&sh.shapes)
                .filter(|(_, s)| s.card && (s.x.is_none() || s.y.is_none()))
                .map(|((_, x, y, w, h), s)| {
                    self.card_tpl_share(s, (x * f.w, y * f.h, w * f.w, h * f.h))
                })
                .reduce(f64::min)
        } else {
            None
        };
        for ((id, x, y, w, h), s) in placed.into_iter().zip(&sh.shapes) {
            let r = (x * f.w, y * f.h, w * f.w, h * f.h);
            if s.card {
                let (group, sid) = self.card(s, r, &id);
                xml.push_str(&group);
                if let Some(sl) = self.slides.last_mut() {
                    sl.boxes.retain(|b| b.0 != id);
                    sl.boxes.push((id, sid, r, s.kind.clone()));
                }
                continue;
            }
            let geom = match s.kind.as_str() {
                "round" => "roundRect",
                "ellipse" => "ellipse",
                "diamond" => "diamond",
                _ => "rect",
            };
            let fill = match s
                .fill
                .as_deref()
                .map_or(Some(self.look.card.clone()), |c| self.box_colour(c))
            {
                Some(c) => format!("<a:solidFill>{}</a:solidFill>", clr(&c)),
                None => "<a:noFill/>".into(),
            };
            // a filled box has no border unless it asks for one
            let dflt = if s.fill.is_some() {
                None
            } else {
                Some(self.look.accent.clone())
            };
            let line = match s.line.as_deref().map_or(dflt, |c| self.box_colour(c)) {
                Some(c) => format!(
                    "<a:ln w=\"15875\"><a:solidFill>{}</a:solidFill></a:ln>",
                    clr(&c)
                ),
                None => "<a:ln><a:noFill/></a:ln>".into(),
            };
            let ink = s
                .color
                .as_deref()
                .and_then(|c| self.box_colour(c))
                .unwrap_or_else(|| self.look.ink.clone());
            let algn = match s.align.as_deref() {
                Some("left") => "l",
                Some("right") => "r",
                _ => "ctr",
            };
            // text taller than its box: smaller, and said so (#1597)
            let (paras, size) = (box_paras(&s.text), s.size.unwrap_or(16.0));
            let has_icon = s.icon.is_some();
            let room = r.3
                - if has_icon {
                    0.15 + (r.3 * 0.32).clamp(0.25, 0.5)
                } else {
                    0.0
                };
            let tall = |pt: f64| self.text_h(&paras, pt, r.2) - 0.15 > room.max(0.2);
            let mut pt = size;
            while pt > size * 0.6 + 1e-9 && tall(pt) {
                pt -= 0.5;
            }
            let (share, cut) = (pt / size, tall(pt));
            if share < 0.8 || cut {
                let slide = self.slides.len();
                self.fitted
                    .push((slide, format!("the text of box #{id}"), share, cut));
            }
            let body = self
                .paras_xml(&paras, pt, &ink)
                .replace("<a:pPr ", &format!("<a:pPr algn=\"{algn}\" "));
            let body = if body.is_empty() {
                "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>".to_string()
            } else {
                body
            };
            // #1523: an icon above the text, the text below it
            let ih = (r.3 * 0.32).clamp(0.25, 0.5);
            let icon = self.icon_sp(s, (r.0 + (r.2 - ih) / 2.0, r.1 + 0.1, ih, ih));
            let t_ins = if icon.is_some() {
                e(0.15 + ih).to_string()
            } else {
                "45720".to_string()
            };
            let sid = self.id();
            let sp = format!(
                "<p:sp><p:nvSpPr><p:cNvPr id=\"{sid}\" name=\"{}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"{geom}\"><a:avLst/></a:prstGeom>{fill}{line}</p:spPr>\
<p:txBody><a:bodyPr wrap=\"square\" lIns=\"91440\" tIns=\"{t_ins}\" rIns=\"91440\" bIns=\"45720\" anchor=\"ctr\"><a:normAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>",
                esc(&id), e(r.0), e(r.1), e(r.2), e(r.3)
            );
            match icon {
                // the box and its icon move as one (arrows still glue to the box)
                Some(icon) => {
                    let gid = self.id();
                    let (ox, oy, cx, cy) = (e(r.0), e(r.1), e(r.2), e(r.3));
                    xml.push_str(&format!(
                        "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"{gid}\" name=\"Box {}\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
<p:grpSpPr><a:xfrm><a:off x=\"{ox}\" y=\"{oy}\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/><a:chOff x=\"{ox}\" y=\"{oy}\"/><a:chExt cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm></p:grpSpPr>{sp}{icon}</p:grpSp>",
                        esc(&id)
                    ));
                }
                None => xml.push_str(&sp),
            }
            if let Some(sl) = self.slides.last_mut() {
                sl.boxes.retain(|b| b.0 != id);
                sl.boxes.push((id, sid, r, s.kind.clone()));
            }
        }
        for a in &sh.arrows {
            let find = |k: &str| {
                self.slides
                    .last()
                    .and_then(|sl| sl.boxes.iter().find(|b| b.0 == k).cloned())
            };
            let (Some(from), Some(to)) = (find(&a.from), find(&a.to)) else {
                let slide = self.slides.len();
                self.lost_arrows.push((slide, a.from.clone(), a.to.clone()));
                continue;
            };
            let (p, q) = crate::shapes::arrow_ends(from.2, to.2);
            // a rectangle's connection sites: 0 top, 1 left, 2 bottom,
            // 3 right; an ellipse has eight, from the top anticlockwise
            let site = |b: &PlacedBox, pt| {
                let s = crate::shapes::side(b.2, pt);
                if b.3 == "ellipse" {
                    s * 2
                } else {
                    s
                }
            };
            let colour = a
                .color
                .as_deref()
                .and_then(|c| self.box_colour(c))
                .unwrap_or_else(|| self.look.muted.clone());
            let dash = if a.dashed {
                "<a:prstDash val=\"dash\"/>"
            } else {
                ""
            };
            let cid = self.id();
            xml.push_str(&format!(
                "<p:cxnSp><p:nvCxnSpPr><p:cNvPr id=\"{cid}\" name=\"Arrow {}→{}\"/><p:cNvCxnSpPr><a:stCxn id=\"{}\" idx=\"{}\"/><a:endCxn id=\"{}\" idx=\"{}\"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr>\
<p:spPr><a:xfrm{}{}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"straightConnector1\"><a:avLst/></a:prstGeom>\
<a:ln w=\"19050\"><a:solidFill>{}</a:solidFill>{dash}<a:tailEnd type=\"triangle\" w=\"med\" len=\"med\"/></a:ln></p:spPr></p:cxnSp>",
                esc(&a.from), esc(&a.to),
                from.1, site(&from, p), to.1, site(&to, q),
                if q.0 < p.0 { " flipH=\"1\"" } else { "" },
                if q.1 < p.1 { " flipV=\"1\"" } else { "" },
                e(p.0.min(q.0)), e(p.1.min(q.1)), e((q.0 - p.0).abs()), e((q.1 - p.1).abs()),
                clr(&colour)
            ));
            if let Some(label) = &a.label {
                let mid = ((p.0 + q.0) / 2.0, (p.1 + q.1) / 2.0);
                let muted = self.look.muted.clone();
                let body = self
                    .paras_xml(
                        &[para(vec![run(label, false, false, false)], 0)],
                        12.0,
                        &muted,
                    )
                    .replace("<a:pPr ", "<a:pPr algn=\"ctr\" ");
                xml.push_str(&self.text_shape(
                    mid.0 - 0.9,
                    mid.1 - 0.36,
                    1.8,
                    0.32,
                    &body,
                    None,
                    None,
                ));
            }
        }
        // the flow continues under the row; placed boxes leave it alone
        let below = if unplaced {
            sh.row_bottom(mx, top, bottom) * f.h + 0.15 - self.y
        } else {
            0.0
        };
        self.item = format!(
            "{} box{}{}",
            sh.shapes.len(),
            if sh.shapes.len() == 1 { "" } else { "es" },
            match sh.arrows.len() {
                0 => String::new(),
                1 => ", 1 arrow".into(),
                n => format!(", {n} arrows"),
            }
        );
        if let Some(sl) = self.slides.last_mut() {
            sl.shapes.push_str(&xml);
            if sl.items.last() != Some(&self.item) {
                sl.items.push(self.item.clone());
            }
        }
        if below > 0.0 {
            self.y += below;
            if let Some(sl) = self.slides.last_mut() {
                sl.fill = sl
                    .fill
                    .max(((self.y - f.top) / (f.bottom - f.top)).clamp(0.0, 1.0));
            }
        }
        self.fresh = false;
    }

    /// The layout report (#1507).
    fn layout(&self) -> LayoutReport {
        let mut lay = LayoutReport {
            format: "pptx".into(),
            ..Default::default()
        };
        for (k, s) in self.slides.iter().enumerate() {
            let n = k + 1;
            let mut items = s.items.clone();
            if !s.title_slide && items.first().is_none_or(|i| !i.starts_with('#')) {
                items.insert(0, format!("# {}", s.title));
            }
            // #1549: the smallest body text on the slide
            if s.min_pt < f64::MAX {
                items.push(format!("smallest text {:.0} pt", s.min_pt));
            }
            lay.pages.push(crate::report_pdf::LayoutPage {
                n,
                fill: s.fill,
                items,
            });
        }
        // a slide continued on *(cont.)* slides: one warning for the run
        let mut k = 0;
        while k < self.slides.len() {
            let mut end = k;
            while self
                .slides
                .get(end + 1)
                .is_some_and(|s| s.title.ends_with(" (cont.)"))
            {
                end += 1;
            }
            if end > k {
                lay.warnings.push(crate::report_pdf::LayoutWarning {
                    code: "slide/continued".into(),
                    page: k + 1,
                    message: format!(
                        "“{}” doesn't fit on one slide: it continues over slides {}–{} — less on it, or ## sections to split it",
                        self.slides[k].title.trim_end_matches(" (cont.)"),
                        k + 1,
                        end + 1
                    ),
                });
            }
            k = end + 1;
        }
        for (k, name) in &self.missing_layouts {
            let have: Vec<&str> = self
                .tpl
                .iter()
                .flat_map(|t| t.layouts.iter().map(|l| l.name.as_str()))
                .collect();
            lay.warnings.push(crate::report_pdf::LayoutWarning {
                code: "slide/layout".into(),
                page: *k,
                message: format!(
                    "the template has no layout “{name}”: the slide is on its content layout — its layouts: {}",
                    have.join(", ")
                ),
            });
        }
        for (n, what, share, cut) in &self.fitted {
            lay.warnings.push(if *cut {
                crate::report_pdf::LayoutWarning {
                    code: "text/cut".into(),
                    page: *n,
                    message: format!("{what} doesn't fit even at 60 % of its size: it is cut — shorten it, or give it more room"),
                }
            } else {
                crate::report_pdf::LayoutWarning {
                    code: "text/shrunk".into(),
                    page: *n,
                    message: format!("{what} is set at {} % of its size to fit — shorten it", (share * 100.0).round()),
                }
            });
        }
        for (n, from, to) in &self.lost_arrows {
            lay.warnings.push(crate::report_pdf::LayoutWarning {
                code: "slide/arrow".into(),
                page: *n,
                message: format!(
                    "the arrow from #{from} to #{to} isn't drawn: both boxes must be on its slide"
                ),
            });
        }
        for (n, item, why) in &self.not_editable {
            lay.warnings.push(crate::report_pdf::LayoutWarning {
                code: "slide/not-editable".into(),
                page: *n,
                message: format!(
                    "{item} stays a picture: {why} — simplify the chart, or leave `editable` off"
                ),
            });
        }
        for (n, item, share) in &self.shrunk {
            lay.warnings.push(crate::report_pdf::LayoutWarning {
                code: "slide/shrunk".into(),
                page: *n,
                message: format!(
                    "{item} is drawn at {} % of its size to fit — give it a slide of its own, or less text above it",
                    (share * 100.0).round()
                ),
            });
        }
        lay.warnings.sort_by_key(|w| w.page);
        lay
    }

    /// Text on the slide; more than one slide holds goes on over the next
    /// ones, between paragraphs (#1597).
    fn text_block(&mut self, paras: &[Para], pt: f64, bar: Option<&str>) {
        let (w, full) = (self.f.bw, self.f.bottom - self.f.top);
        let mut rest = paras;
        while rest.len() > 1 && self.text_h(rest, pt, w) > full {
            let started = self.slides.last().is_some_and(|s| !s.title_slide) && !self.fresh;
            let left = self.f.bottom - self.y;
            let avail = if !started {
                (self.f.bottom - self.y.max(self.f.top)).min(full)
            } else if left >= full * 0.4 {
                left
            } else {
                self.room(f64::MAX / 4.0);
                continue;
            };
            let mut k = (1..rest.len())
                .take_while(|k| self.text_h(&rest[..*k], pt, w) <= avail)
                .last()
                .unwrap_or(1);
            // a heading stays with the text under it
            while k > 1 && matches!(rest[k - 1].1, BLOCK_HEAD | LABEL) {
                k -= 1;
            }
            self.text_part(&rest[..k], pt, bar);
            rest = &rest[k..];
            // the numbered items before the cut, back to the list's start
            let done = paras.len() - rest.len();
            let items = paras[..done]
                .iter()
                .rev()
                .take_while(|p| matches!(list_level(p.1), Some((d, n)) if n || d > 1))
                .filter(|p| p.1 == NUMBERED)
                .count();
            self.num_start = if items > 0 { items + 1 } else { 0 };
            self.room(f64::MAX / 4.0);
        }
        self.text_part(rest, pt, bar);
        self.num_start = 0;
    }

    fn text_part(&mut self, paras: &[Para], pt: f64, bar: Option<&str>) {
        let w = self.f.bw;
        let mut pt = pt;
        let full = self.f.bottom - self.f.top;
        // one paragraph longer than a slide: smaller, and said so
        if self.text_h(paras, pt, w) > full {
            let mut p = pt;
            while p > pt * 0.6 + 1e-9 && self.text_h(paras, p, w) > full {
                p -= 0.5;
            }
            self.room(full);
            let cut = self.text_h(paras, p, w) > full;
            let slide = self.slides.len();
            self.fitted.push((slide, "text".into(), p / pt, cut));
            pt = p;
        }
        let mut h = self.text_h(paras, pt, w).min(full);
        // a block that nearly fits the room left: a little smaller, not on
        // a slide of its own
        let avail = self.f.bottom - self.y;
        let placed = self.slides.last().is_some_and(|s| !s.title_slide);
        if placed && !self.fresh && h > avail && avail >= h * 0.7 {
            let mut p = pt;
            // (on a template not below 14 pt, #1549)
            let floor = if self.tpl.is_some() {
                14.0_f64.min(pt)
            } else {
                pt * 0.8
            };
            while p > floor.max(pt * 0.8) && self.text_h(paras, p, w) > avail {
                p -= 0.5;
            }
            if self.text_h(paras, p, w) <= avail {
                let slide = self.slides.len();
                self.fitted.push((slide, "text".into(), p / pt, false));
                h = self.text_h(paras, p, w);
                pt = p;
            }
        }
        self.room(h);
        let ink = self.look.ink.clone();
        let body = self.paras_xml(paras, pt, &ink);
        let fill = bar.map(|_| self.look.card.clone());
        let mut sh = self.text_shape(self.f.x, self.y, w, h, &body, fill.as_deref(), bar);
        if bar.is_none() {
            sh = self.in_body(sh);
        }
        self.note_pt(pt);
        self.push(sh, h + 0.12);
    }

    /// A slide's first text goes into its layout's body placeholder, so
    /// PowerPoint's outline and screen readers have it (#1597); it keeps its
    /// own place, spacing and type.
    fn in_body(&mut self, sh: String) -> String {
        let ph = match &self.tpl {
            None => "<p:ph type=\"body\" idx=\"1\"/>".to_string(),
            Some(t) => {
                let d = t
                    .layouts
                    .iter()
                    .find(|l| l.file == t.content_layout)
                    .and_then(|l| {
                        ph_details(&l.xml).into_iter().find(|p| {
                            !p.number && matches!(p.kind.as_deref(), None | Some("body" | "obj"))
                        })
                    });
                match d {
                    Some(d) => match &d.kind {
                        Some(k) => format!("<p:ph type=\"{}\" idx=\"{}\"/>", esc(k), esc(&d.idx)),
                        None => format!("<p:ph idx=\"{}\"/>", esc(&d.idx)),
                    },
                    None => return sh,
                }
            }
        };
        let Some(s) = self.slides.last_mut() else {
            return sh;
        };
        if s.title_slide || s.layout.is_some() || s.shapes.contains(&ph) {
            return sh;
        }
        // what the layout would add: its line spacing, its space above
        let mut out = String::new();
        for (k, p) in sh.split("<a:pPr ").enumerate() {
            if k == 0 {
                out.push_str(p);
                continue;
            }
            let (tag, more) = p.split_once('>').unwrap_or((p, ""));
            let (own, after) = more.split_once("</a:pPr>").unwrap_or((more, ""));
            let ln = if own.contains("<a:lnSpc>") {
                ""
            } else {
                "<a:lnSpc><a:spcPct val=\"100000\"/></a:lnSpc>"
            };
            let own = if own.contains("<a:spcBef>") {
                own.to_string()
            } else {
                own.replacen(
                    "<a:spcAft>",
                    "<a:spcBef><a:spcPts val=\"0\"/></a:spcBef><a:spcAft>",
                    1,
                )
            };
            out.push_str(&format!("<a:pPr {tag}>{ln}{own}</a:pPr>{after}"));
        }
        as_placeholder(&out, "Text", &ph)
    }

    fn image_xml(&mut self, png: Vec<u8>, x: f64, y: f64, w: f64, h: f64, alt: &str) -> String {
        let xfrm = format!(
            "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
            e(x), e(y), e(w), e(h)
        );
        self.pic_xml(png, "png", &xfrm, "", "", alt)
    }

    /// A picture on the slide being filled: `sp_pr` its place (empty in a
    /// placeholder), `crop` an `<a:srcRect>`, `ph` a `<p:ph …/>`.
    fn pic_xml(
        &mut self,
        bytes: Vec<u8>,
        ext: &str,
        sp_pr: &str,
        crop: &str,
        ph: &str,
        alt: &str,
    ) -> String {
        self.pics += 1;
        // a name no template's own media has
        let name = format!("anofox-image{}.{ext}", self.pics);
        let slide = self.slides.last_mut().expect("a slide");
        slide.images.push((name.clone(), bytes));
        let rid = format!("rIdImg{}", slide.images.len());
        let id = self.id();
        let lock = if ph.is_empty() { "" } else { " noGrp=\"1\"" };
        format!(
            "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"{name}\" descr=\"{}\"/><p:cNvPicPr><a:picLocks{lock} noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr>{ph}</p:nvPr></p:nvPicPr>\
<p:blipFill><a:blip r:embed=\"{rid}\"/>{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill>\
<p:spPr>{sp_pr}</p:spPr></p:pic>",
            esc(alt)
        )
    }

    /// Numbered items (#1523): a big number beside a bold title line and
    /// the line below it, one under the other.
    fn numbered(&mut self, items: &[(String, String)]) {
        let ink = self.look.ink.clone();
        for (k, (title, rest)) in items.iter().enumerate() {
            let h = if rest.is_empty() { 0.42 } else { 0.5 };
            self.room(h);
            let f = self.f;
            let num = self.paras_xml(
                &[para(vec![run(&(k + 1).to_string(), true, false, false)], 0)],
                30.0,
                &ink,
            );
            let (mut sh, _) = self.sp(
                "Number",
                "rect",
                (f.x, self.y, 0.65, h),
                "<a:noFill/>",
                "",
                &num,
                "ctr",
            );
            let mut lines = vec![para(vec![run(title, true, false, false)], 0)];
            if !rest.is_empty() {
                lines.push(para(vec![run(rest, false, false, false)], 0));
            }
            let body = self.paras_xml(&lines, 12.0, &ink);
            sh.push_str(
                &self
                    .sp(
                        "Item",
                        "rect",
                        (f.x + 0.72, self.y, f.bw - 0.72, h),
                        "<a:noFill/>",
                        "",
                        &body,
                        "ctr",
                    )
                    .0,
            );
            self.push(sh, h + 0.12);
        }
    }

    /// Columns (#1516 S4): each column's blocks in its share of the content
    /// area, from the same top; the flow continues under the tallest.
    fn columns(&mut self, node: &Value) {
        let code = text_of(node);
        let v: Value = serde_json::from_str(&code).unwrap_or(Value::Null);
        let cols = v["columns"].as_array().cloned().unwrap_or_default();
        if cols.is_empty() {
            return;
        }
        self.room(1.0);
        let (f, y0, gap) = (self.f, self.y, 0.3);
        let given: f64 = cols.iter().filter_map(|c| c["width"].as_f64()).sum();
        let open = cols
            .iter()
            .filter(|c| c["width"].as_f64().is_none())
            .count() as f64;
        let rest = if open > 0.0 {
            (1.0 - given).max(0.05) / open
        } else {
            0.0
        };
        let total: f64 = cols
            .iter()
            .map(|c| c["width"].as_f64().unwrap_or(rest))
            .sum();
        let avail = f.bw - gap * (cols.len() as f64 - 1.0);
        // one text size for all columns: the largest at which each fits
        let room = (f.bottom - self.reserve - y0).max(1.0);
        let mut pt = self.text_pt();
        let fits = |pt: f64| {
            cols.iter().all(|c| {
                let w = avail * c["width"].as_f64().unwrap_or(rest) / total.max(1e-6);
                let nodes = crate::report_pdf::html_nodes(c["html"].as_str().unwrap_or(""));
                let text: Vec<Value> = nodes
                    .into_iter()
                    .filter(|n| image_paragraph(n).is_none())
                    .collect();
                let paras = paras_of(&text);
                paras.is_empty() || self.text_h(&paras, pt, w) <= room
            })
        };
        // on a template, not below 14 pt (#1549)
        let min = if self.tpl.is_some() {
            14.0_f64.min(pt)
        } else {
            (pt * 0.7).max(8.0)
        };
        while pt > min && !fits(pt) {
            pt -= 0.5;
        }
        let share = pt / self.text_pt();
        if share < 0.8 {
            let slide = self.slides.len();
            self.fitted
                .push((slide, "columns".into(), share, !fits(pt)));
        }
        self.col_pt = Some(pt);
        let (mut x, mut bottom) = (f.x, y0);
        let slide = self.slides.len();
        for c in &cols {
            let w = avail * c["width"].as_f64().unwrap_or(rest) / total.max(1e-6);
            self.f.x = x;
            self.f.bw = w;
            self.y = y0;
            self.fresh = false;
            let nodes = crate::report_pdf::html_nodes(c["html"].as_str().unwrap_or(""));
            // the column's text in one box (its own shrink-to-fit), pictures between
            let mut paras = Vec::new();
            for n in &nodes {
                if let Some(pics) = image_paragraph(n) {
                    self.column_text(&mut paras);
                    for (src, alt) in pics {
                        if let Some(p) = pic_of(&src) {
                            self.picture(p, &alt);
                        }
                    }
                } else {
                    paras.extend(paras_of(std::slice::from_ref(n)));
                }
            }
            self.column_text(&mut paras);
            if self.slides.len() == slide {
                bottom = bottom.max(self.y);
            }
            x += w + gap;
        }
        self.col_pt = None;
        self.f = f;
        self.y = bottom;
    }

    /// A column's text so far as one box, no taller than the room left.
    fn column_text(&mut self, paras: &mut Vec<Para>) {
        if paras.is_empty() {
            return;
        }
        let pt = self.col_pt.unwrap_or_else(|| self.text_pt());
        let w = self.f.bw;
        let h = self
            .text_h(paras, pt, w)
            .min((self.f.bottom - self.reserve - self.y).max(0.5));
        let ink = self.look.ink.clone();
        let body = self.paras_xml(paras, pt, &ink);
        // the box reaches down to the room kept free (top-aligned text, so
        // a viewer never shrinks it for want of height); the flow goes on
        // under the estimate
        let tall = (self.f.bottom - self.reserve - self.y).max(h);
        self.note_pt(pt);
        let sh = self.text_shape(self.f.x, self.y, w, tall, &body, None, None);
        self.push(sh, h + 0.12);
        paras.clear();
    }

    /// A formula set apart, as a picture at 1.25 times the text size,
    /// centred (#1551); false when it can't be set.
    fn math_picture(&mut self, tex: &str) -> bool {
        let pt = self.text_pt() * 1.25;
        // the text colour when it is a plain one, else a near-black
        let ink = match self.look.ink.as_str() {
            c if c.len() == 6 && c.chars().all(|x| x.is_ascii_hexdigit()) => c.to_string(),
            _ => "1A1A1A".to_string(),
        };
        let Some((png, w_pt, h_pt)) = crate::report_pdf::math_png(tex, pt, &ink) else {
            return false;
        };
        let (mut w, mut h) = (w_pt / 72.0, h_pt / 72.0);
        if w > self.f.bw {
            h *= self.f.bw / w;
            w = self.f.bw;
        }
        self.room(h + 0.2);
        let x = self.f.x + (self.f.bw - w) / 2.0;
        let y = self.y + 0.1;
        let xfrm = format!(
            "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
            e(x), e(y), e(w), e(h)
        );
        let sh = self.pic_xml(png, "png", &xfrm, "", "", tex);
        self.push(sh, h + 0.25);
        true
    }

    /// Pictures side by side (#1522): one height, as large as the room
    /// left allows, centred.
    fn picture_row(&mut self, pics: Vec<(Pic, String)>) {
        let gap = 0.2;
        if self.f.bottom - self.y < (self.f.bottom - self.f.top) * 0.4 && !self.fresh {
            self.room(f64::MAX / 4.0);
        }
        self.room(0.0);
        let aspects: f64 = pics.iter().map(|(p, _)| p.w / p.h.max(1.0)).sum();
        let avail_h = self.f.bottom - self.y;
        let h = ((self.f.bw - gap * (pics.len() - 1) as f64) / aspects).min(avail_h);
        let total: f64 = pics
            .iter()
            .map(|(p, _)| h * p.w / p.h.max(1.0))
            .sum::<f64>()
            + gap * (pics.len() - 1) as f64;
        let mut x = self.f.x + (self.f.bw - total) / 2.0;
        let y = self.y;
        let mut sh = String::new();
        for (p, alt) in pics {
            let w = h * p.w / p.h.max(1.0);
            let xfrm = format!(
                "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
                e(x), e(y), e(w), e(h)
            );
            sh.push_str(&self.pic_xml(p.bytes, p.ext, &xfrm, "", "", &alt));
            x += w + gap;
        }
        self.push(sh, h + 0.15);
    }

    /// A picture behind the slide being filled (#1522, `background-image=`),
    /// cropped to cover it.
    fn background(&mut self, p: Pic) {
        let f = self.f;
        let xfrm = format!(
            "<a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
            e(f.w), e(f.h)
        );
        let crop = cover_crop_at(p.w, p.h, f.w, f.h, self.pic_at);
        let sh = self.pic_xml(p.bytes, p.ext, &xfrm, &crop, "", "");
        if let Some(s) = self.slides.last_mut() {
            s.shapes.insert_str(0, &sh);
            s.back += sh.len();
        }
    }

    /// A picture on the slide (#1522): in the next free picture placeholder
    /// of the slide's template layout (cropped to fill it), else placed as
    /// a chart is.
    fn slide_picture(&mut self, p: Pic, alt: &str) {
        let free = self
            .tpl
            .as_ref()
            .zip(self.slides.last())
            .and_then(|(t, s)| {
                if s.title_slide {
                    return None;
                }
                let file = s.layout.as_deref().unwrap_or(&t.content_layout);
                let l = t.layouts.iter().find(|l| l.file == file)?;
                placeholders(&l.xml)
                    .into_iter()
                    .filter(|ph| ph.0 == "pic")
                    .nth(s.pics_placed)
            });
        match free {
            Some((_, idx, rect)) => {
                let (_, _, w, h) = rect.unwrap_or((0.0, 0.0, p.w, p.h));
                let crop = cover_crop_at(p.w, p.h, w, h, self.pic_at);
                let ph = format!("<p:ph type=\"pic\" idx=\"{}\"/>", esc(&idx));
                let sh = self.pic_xml(p.bytes, p.ext, "", &crop, &ph, alt);
                // behind the slide's text, over its background
                if let Some(s) = self.slides.last_mut() {
                    s.shapes.insert_str(s.back, &sh);
                    s.back += sh.len();
                    s.pics_placed += 1;
                }
            }
            None => self.picture(p, alt),
        }
    }

    fn picture(&mut self, p: Pic, caption: &str) {
        self.framed(p.w, p.h, caption, |d, (x, y, w, h)| {
            let xfrm = format!(
                "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
                e(x), e(y), e(w), e(h)
            );
            d.pic_xml(p.bytes, p.ext, &xfrm, "", "", caption)
        });
        let at = self.slides.len();
        for n in self.not_editable.iter_mut().filter(|n| n.0 == 0) {
            n.0 = at;
        }
    }

    /// A native chart with its workbook (#1604), where and as large as its
    /// picture would be.
    fn chart(&mut self, c: &crate::native_chart::Chart, caption: &str) -> Result<(), String> {
        let paint = crate::native_chart::Paint {
            ink: clr(&self.look.ink),
            muted: clr(&self.look.muted),
            // (a template's lines are for tables: gridlines are lighter)
            line: clr(match self.tpl {
                Some(_) => "@tx1/15/85",
                None => &self.look.line,
            }),
            bg: clr(&self.look.bg),
            accent: (!self.look.accent.starts_with('@')).then(|| self.look.accent.clone()),
            template: self.tpl.is_some(),
        };
        let part = crate::native_chart::chart_xml(c, &paint);
        let book = crate::native_chart::workbook(c)?;
        let (w, h) = crate::dashboard::SLIDE_FIG_PX;
        let alt = [Some(caption), c.alt.as_deref(), c.title.as_deref()]
            .into_iter()
            .flatten()
            .find(|t| !t.is_empty())
            .unwrap_or("Chart")
            .to_string();
        self.framed(w as f64, h as f64, caption, |d, (x, y, w, h)| {
            d.charts += 1;
            let k = d.charts;
            let id = d.id();
            let slide = d.slides.last_mut().expect("a slide");
            slide.charts.push((k, part, book));
            format!(
                "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"Chart {k}\" descr=\"{}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"{CHART_NS}\"><c:chart xmlns:c=\"{CHART_NS}\" r:id=\"rIdChart{}\"/></a:graphicData></a:graphic></p:graphicFrame>",
                esc(&alt), e(x), e(y), e(w), e(h), slide.charts.len()
            )
        });
        Ok(())
    }

    /// A drawing of `wpx` × `hpx` in the flow, as large as fits, its
    /// caption under it.
    fn framed(
        &mut self,
        wpx: f64,
        hpx: f64,
        caption: &str,
        draw: impl FnOnce(&mut Self, Rect) -> String,
    ) {
        let cap_h = if caption.is_empty() { 0.0 } else { 0.4 };
        let max_w = self.f.bw;
        let aspect = hpx / wpx.max(1.0);
        // on a template a chart or picture fills the content's width (as far
        // as the room below allows, #1550); else its drawn size
        let mut w = if self.tpl.is_some() {
            max_w
        } else {
            (wpx / 96.0 * 1.4).min(max_w)
        };
        // at least a third of the body, else a slide of its own
        if self.f.bottom - self.y - cap_h < (self.f.bottom - self.f.top) * 0.4 && !self.fresh {
            self.room(f64::MAX / 4.0);
        }
        self.room(0.0);
        let avail = self.f.bottom - self.y - cap_h;
        if w * aspect > avail {
            let natural = w;
            w = avail / aspect;
            if w < natural * 0.6 {
                self.shrunk
                    .push((self.slides.len(), self.item.clone(), w / natural));
            }
        }
        let h = w * aspect;
        let x = self.f.x + (max_w - w) / 2.0;
        let y = self.y;
        let mut sh = draw(self, (x, y, w, h));
        if !caption.is_empty() {
            let muted = self.look.muted.clone();
            let body = self.paras_xml(
                &[para(vec![run(caption, false, false, false)], 0)],
                12.0,
                &muted,
            );
            sh.push_str(&self.text_shape(self.f.x, y + h + 0.02, max_w, 0.38, &body, None, None));
        }
        self.push(sh, h + cap_h + 0.15);
    }

    fn kpi_row(&mut self, tiles: Vec<(Vec<u8>, f64, f64)>) {
        let n = tiles.len().min(4) as f64;
        let gap = 0.25;
        let tw = ((self.f.bw - gap * (n - 1.0)) / n).min(3.2);
        for chunk in tiles.chunks(4) {
            let th = chunk
                .iter()
                .map(|(_, w, h)| tw * h / w.max(1.0))
                .fold(0.0, f64::max);
            self.room(th);
            let y = self.y;
            let mut sh = String::new();
            for (k, (png, w, h)) in chunk.iter().enumerate() {
                let x = self.f.x + k as f64 * (tw + gap);
                sh.push_str(&self.image_xml(png.clone(), x, y, tw, tw * h / w.max(1.0), "KPI"));
            }
            self.push(sh, th + 0.2);
        }
    }

    fn table(&mut self, t: &crate::dashboard::TableText) {
        self.table_with(t, &[], &[], 13.0, false);
    }

    /// A Markdown table on a slide: a native table at the text size, the
    /// header row filled in the accent colour; cells set in bold stay bold.
    fn md_table(&mut self, node: &Value) {
        let mut rows: Vec<Vec<(String, Vec<Run>)>> = Vec::new();
        // a column's alignment (`|---:|`, `|:---:|`) from its cells
        let mut align: Vec<&'static str> = Vec::new();
        let mut collect = |r: &Value| {
            for (k, c) in r
                .get("c")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|c| matches!(c.get("t").and_then(Value::as_str), Some("th" | "td")))
                .enumerate()
            {
                if align.len() <= k {
                    align.push("l");
                }
                match c.get("align").and_then(Value::as_str) {
                    Some("right") => align[k] = "r",
                    Some("center") => align[k] = "ctr",
                    _ => {}
                }
            }
            let cells = r.get("c").and_then(Value::as_array).into_iter().flatten();
            let row: Vec<(String, Vec<Run>)> = cells
                .filter(|c| matches!(c.get("t").and_then(Value::as_str), Some("th" | "td")))
                .map(|c| {
                    let cc: &[Value] = c.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                    let mut r = Vec::new();
                    runs_of(cc, false, false, false, &mut r);
                    let text: String = r.iter().map(|x| x.0.as_str()).collect();
                    (text.trim().to_string(), r)
                })
                .collect();
            if !row.is_empty() {
                rows.push(row);
            }
        };
        for p in node
            .get("c")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if p.get("t").and_then(Value::as_str) == Some("tr") {
                collect(p);
            }
            for r in p.get("c").and_then(Value::as_array).into_iter().flatten() {
                if r.get("t").and_then(Value::as_str) == Some("tr") {
                    collect(r);
                }
            }
        }
        if rows.is_empty() {
            return;
        }
        let head = rows.remove(0);
        let t = crate::dashboard::TableText {
            heads: head.iter().map(|c| c.0.clone()).collect(),
            numeric: (0..head.len())
                .map(|k| align.get(k) == Some(&"r"))
                .collect(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| c.0.clone()).collect())
                .collect(),
            totals: None,
        };
        let rich: Vec<Vec<Vec<Run>>> = rows
            .iter()
            .map(|r| r.iter().map(|c| c.1.clone()).collect())
            .collect();
        let pt = self.text_pt();
        self.table_with(&t, &rich, &align, pt, true);
    }

    /// A table (rows that don't fit continue on a new slide); `rich[r][k]`
    /// is a body cell's runs, `align[k]` a column's alignment (else a number
    /// column right), `filled` fills the header row.
    fn table_with(
        &mut self,
        t: &crate::dashboard::TableText,
        rich: &[Vec<Vec<Run>>],
        align: &[&str],
        pt: f64,
        filled: bool,
    ) {
        let row_h = (pt / 72.0 * 2.0).max(0.28);
        let w = self.f.bw;
        let ncol = t.heads.len().max(1);
        let mut rows: Vec<(Vec<String>, bool)> =
            t.rows.iter().map(|r| (r.clone(), false)).collect();
        if let Some(tot) = &t.totals {
            rows.push((tot.clone(), true));
        }
        // columns as wide as their text needs, rows as tall as their longest
        // cell wraps to (#1618: a table from SQL too, or it grows over the
        // text below)
        let col_w: Vec<f64> = {
            let weight = |k: usize| {
                let longest = std::iter::once(t.heads.get(k).map_or(0, |h| h.chars().count()))
                    .chain(
                        rows.iter()
                            .map(|(r, _)| r.get(k).map_or(0, |c| c.chars().count())),
                    )
                    .max()
                    .unwrap_or(0);
                longest.clamp(8, 45) as f64
            };
            let ws: Vec<f64> = (0..ncol).map(weight).collect();
            let sum: f64 = ws.iter().sum::<f64>().max(1.0);
            ws.iter().map(|x| w * x / sum).collect()
        };
        // a cell's margins, both sides together (in)
        let (pad_x, pad_y) = if filled { (0.25, 0.12) } else { (0.14, 0.08) };
        let height_of = |r: &[String]| {
            let lines = (0..ncol)
                .map(|k| {
                    let n = r.get(k).map_or(0, |c| c.chars().count()) as f64;
                    (n * pt * 0.5 / 72.0 / (col_w[k] - pad_x).max(0.3))
                        .ceil()
                        .max(1.0)
                })
                .fold(1.0, f64::max);
            let h = lines * pt * 1.2 / 72.0 + pad_y;
            if filled {
                h
            } else {
                h.max(row_h)
            }
        };
        let head_h = height_of(&t.heads);
        let mut start = 0;
        loop {
            self.room(head_h + rows.get(start).map_or(0.0, |r| height_of(&r.0)) * 2.0);
            let mut end = start;
            let mut used = head_h;
            while end < rows.len()
                && (end == start || used + height_of(&rows[end].0) <= self.f.bottom - self.y)
            {
                used += height_of(&rows[end].0);
                end += 1;
            }
            let cell = |deck: &Deck, v: &[Run], k: usize, head: bool, row: usize| {
                let band = row % 2 == 1;
                let al = align
                    .get(k)
                    .copied()
                    .unwrap_or(if t.numeric.get(k) == Some(&true) {
                        "r"
                    } else {
                        "l"
                    });
                let color = if head && filled {
                    deck.look.bg.clone()
                } else if head {
                    deck.look.muted.clone()
                } else {
                    deck.look.ink.clone()
                };
                // no grid but the rules drawn here (a viewer's default table style has one)
                let rule = |side: &str| {
                    format!(
                        "<a:{side} w=\"12700\"><a:solidFill>{}</a:solidFill></a:{side}>",
                        clr(&deck.look.line)
                    )
                };
                // (the rule under the header is its cells' bottom and the
                // first row's top: viewers differ in which one wins)
                let top = if !filled && !head && row == 0 {
                    rule("lnT")
                } else {
                    "<a:lnT><a:noFill/></a:lnT>".to_string()
                };
                let no_lines = format!("<a:lnL><a:noFill/></a:lnL><a:lnR><a:noFill/></a:lnR>{top}");
                let fill = if head && filled {
                    format!("<a:solidFill>{}</a:solidFill>", clr(&deck.look.accent))
                } else if band && filled {
                    format!("<a:solidFill>{}</a:solidFill>", clr("@accent1/8/92"))
                } else {
                    "<a:noFill/>".to_string()
                };
                let border = if head && !filled {
                    rule("lnB")
                } else {
                    "<a:lnB><a:noFill/></a:lnB>".to_string()
                };
                format!(
                    "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr algn=\"{}\"/>{}</a:p></a:txBody><a:tcPr marL=\"{m}\" marR=\"{m}\" marT=\"{mv}\" marB=\"{mv}\" anchor=\"ctr\">{no_lines}{border}{fill}</a:tcPr></a:tc>",
                    al,
                    deck.runs_xml(v, pt, &color),
                    m = if filled { 114300 } else { 64008 },
                    mv = if filled { 45720 } else { 27432 },
                )
            };
            let mut x = String::new();
            x.push_str(&format!("<a:tr h=\"{}\">", e(head_h)));
            for (k, h) in t.heads.iter().enumerate() {
                x.push_str(&cell(self, &[run(h, true, false, false)], k, true, 0));
            }
            x.push_str("</a:tr>");
            for (ri, (r, bold)) in rows[start..end].iter().enumerate() {
                x.push_str(&format!("<a:tr h=\"{}\">", e(height_of(r))));
                for k in 0..ncol {
                    let plain = [run(
                        r.get(k).map(String::as_str).unwrap_or(""),
                        *bold,
                        false,
                        false,
                    )];
                    let v = rich
                        .get(start + ri)
                        .and_then(|r| r.get(k))
                        .map_or(&plain[..], |c| c);
                    x.push_str(&cell(self, v, k, false, ri));
                }
                x.push_str("</a:tr>");
            }
            let grid: String = col_w
                .iter()
                .map(|cw| format!("<a:gridCol w=\"{}\"/>", e(*cw)))
                .collect();
            let h = head_h
                + rows[start..end]
                    .iter()
                    .map(|(r, _)| height_of(r))
                    .sum::<f64>();
            let id = self.id();
            let sh = format!(
                "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"Table {id}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>\
<p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\">\
<a:tbl><a:tblPr firstRow=\"1\"/><a:tblGrid>{grid}</a:tblGrid>{x}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
                e(self.f.x), e(self.y), e(w), e(h)
            );
            self.note_pt(pt);
            self.push(sh, h + 0.2);
            start = end;
            if start >= rows.len() {
                break;
            }
            let t2 = format!("{} (cont.)", self.title.trim_end_matches(" (cont.)"));
            self.new_slide(&t2);
        }
    }

    fn title_slide(&mut self, doc: &Doc) {
        let desc = doc
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty());
        // #1521: a template's title slide with a date placeholder takes the
        // date there
        let date_ph = self.tpl.as_ref().and_then(|t| t.date_ph.clone());
        let date = doc
            .date
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty() && date_ph.is_some());
        let by: Vec<&str> = [&doc.author, &doc.date]
            .into_iter()
            .flatten()
            .filter(|s| date.is_none() || Some(s.trim()) != date)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let by = by.join(" · ");
        let shapes = match self
            .tpl
            .as_ref()
            .map(|t| (t.title_ph.clone(), t.subtitle_ph.clone()))
        {
            // the template's Title Slide: its title and subtitle placeholders
            Some((title_ph, subtitle_ph)) => {
                let p = |t: &str| {
                    format!(
                        "<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>",
                        esc(t)
                    )
                };
                let mut s = self.placeholder(&title_ph, &p(&doc.title));
                if let (Some(ph), Some(d)) = (&date_ph, date) {
                    s.push_str(&self.placeholder(ph, &p(d)));
                }
                let sub: String = desc
                    .into_iter()
                    .chain((!by.is_empty()).then_some(by.as_str()))
                    .map(p)
                    .collect();
                if !sub.is_empty() {
                    match subtitle_ph {
                        Some(ph) => s.push_str(&self.placeholder(&ph, &sub)),
                        None => {
                            let (f, ink) = (self.f, self.look.ink.clone());
                            let lines: Vec<Para> = desc
                                .into_iter()
                                .chain((!by.is_empty()).then_some(by.as_str()))
                                .map(|t| para(vec![run(t, false, false, false)], 0))
                                .collect();
                            let body = self.paras_xml(&lines, 18.0, &ink);
                            s.push_str(&self.text_shape(
                                f.x,
                                f.h * 0.62,
                                f.bw,
                                1.0,
                                &body,
                                None,
                                None,
                            ));
                        }
                    }
                }
                s
            }
            None => {
                let mut shapes = String::new();
                let heading = self.look.heading.clone();
                let muted = self.look.muted.clone();
                let accent = self.look.accent.clone();
                let t = self.paras_xml(
                    &[para(vec![run(&doc.title, true, false, false)], 0)],
                    40.0,
                    &heading,
                );
                let sh = self.text_shape(MX + 0.2, 2.2, W - 2.0 * MX - 0.4, 1.6, &t, None, None);
                shapes.push_str(&as_placeholder(&sh, "Title", "<p:ph type=\"ctrTitle\"/>"));
                let mut y = 3.85;
                if let Some(d) = desc {
                    let b =
                        self.paras_xml(&[para(vec![run(d, false, false, false)], 0)], 20.0, &muted);
                    let sh = self.text_shape(MX + 0.2, y, W - 2.0 * MX - 0.4, 0.7, &b, None, None);
                    shapes.push_str(&as_placeholder(
                        &sh,
                        "Subtitle",
                        "<p:ph type=\"subTitle\" idx=\"1\"/>",
                    ));
                    y += 0.75;
                }
                if !by.is_empty() {
                    let b = self.paras_xml(
                        &[para(vec![run(&by, true, false, false)], 0)],
                        16.0,
                        &accent,
                    );
                    shapes.push_str(&self.text_shape(
                        MX + 0.2,
                        y,
                        W - 2.0 * MX - 0.4,
                        0.5,
                        &b,
                        None,
                        None,
                    ));
                }
                let id = self.id();
                shapes.push_str(&format!(
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Accent {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill>{}</a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
                    e(0.35), e(H), clr(&accent)
                ));
                shapes
            }
        };
        self.slides.push(Slide {
            shapes,
            images: Vec::new(),
            charts: Vec::new(),
            head: self.heads,
            title_slide: true,
            layout: None,
            pics_placed: 0,
            min_pt: f64::MAX,
            back: 0,
            notes: Vec::new(),
            boxes: Vec::new(),
            title: doc.title.clone(),
            items: vec!["title".into()],
            fill: 0.0,
        });
    }

    /// A slide's part and its relationships part, `layout` the target of
    /// its layout relative to the slide.
    /// With `notes` (the notes master) and notes on the slide, its notes
    /// page too.
    fn slide_parts(
        k: usize,
        s: &Slide,
        layout: &str,
        notes: Option<&NotesMaster>,
    ) -> Vec<(String, Vec<u8>)> {
        let mut rels = format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/slideLayout\" Target=\"{layout}\"/>");
        let mut out = Vec::new();
        if let Some(m) = notes.filter(|_| !s.notes.is_empty()) {
            rels.push_str(&format!("<Relationship Id=\"rIdNotes\" Type=\"{REL}/notesSlide\" Target=\"../notesSlides/notesSlide{k}.xml\"/>"));
            let paras: String = s
                .notes
                .join("\n\n")
                .lines()
                .map(|l| match l.trim() {
                    "" => "<a:p><a:endParaRPr lang=\"en-US\"/></a:p>".to_string(),
                    l => format!(
                        "<a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>{}</a:t></a:r></a:p>",
                        esc(l)
                    ),
                })
                .collect();
            out.push((format!("ppt/notesSlides/notesSlide{k}.xml"), format!(
                "{HEAD}<p:notes {NS}><p:cSld><p:spTree>{GROUP}\
<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\" idx=\"{}\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>\
<p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"{}\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{paras}</p:txBody></p:sp>\
</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>",
                esc(&m.img_idx), esc(&m.body_idx)).into_bytes()));
            out.push((format!("ppt/notesSlides/_rels/notesSlide{k}.xml.rels"), format!(
                "{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/notesMaster\" Target=\"../notesMasters/{}\"/><Relationship Id=\"rId2\" Type=\"{REL}/slide\" Target=\"../slides/slide{k}.xml\"/></Relationships>",
                m.file).into_bytes()));
        }
        for (j, (name, _)) in s.images.iter().enumerate() {
            rels.push_str(&format!(
                "<Relationship Id=\"rIdImg{}\" Type=\"{REL}/image\" Target=\"../media/{name}\"/>",
                j + 1
            ));
        }
        for (j, (k, part, book)) in s.charts.iter().enumerate() {
            rels.push_str(&format!(
                "<Relationship Id=\"rIdChart{}\" Type=\"{REL}/chart\" Target=\"../charts/anofox-chart{k}.xml\"/>",
                j + 1
            ));
            out.push((
                format!("ppt/charts/anofox-chart{k}.xml"),
                part.clone().into_bytes(),
            ));
            out.push((format!("ppt/charts/_rels/anofox-chart{k}.xml.rels"), format!(
                "{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/package\" Target=\"../embeddings/anofox-data{k}.xlsx\"/></Relationships>").into_bytes()));
            out.push((format!("ppt/embeddings/anofox-data{k}.xlsx"), book.clone()));
        }
        // the links (#1597), an address once
        let mut shapes = s.shapes.clone();
        let mut j = 0;
        while let Some(at) = shapes.find(LINK_MARK) {
            let from = at + LINK_MARK.len();
            let end = shapes[from..].find('"').map_or(shapes.len(), |e| from + e);
            let url = shapes[from..end].to_string();
            j += 1;
            shapes = shapes.replace(
                &format!("{LINK_MARK}{url}\""),
                &format!("r:id=\"rIdLink{j}\""),
            );
            rels.push_str(&format!(
                "<Relationship Id=\"rIdLink{j}\" Type=\"{REL}/hyperlink\" Target=\"{url}\" TargetMode=\"External\"/>"
            ));
        }
        rels.push_str("</Relationships>");
        out.push((format!("ppt/slides/slide{k}.xml"), format!(
            "{HEAD}<p:sld {NS}><p:cSld><p:spTree>{GROUP}{}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>", shapes).into_bytes()));
        out.push((
            format!("ppt/slides/_rels/slide{k}.xml.rels"),
            rels.into_bytes(),
        ));
        out
    }

    fn has_notes(&self) -> bool {
        self.slides.iter().any(|s| !s.notes.is_empty())
    }

    fn finish(mut self, doc: &Doc) -> Result<Vec<u8>, String> {
        match self.tpl.take() {
            Some(t) => self.finish_template(doc, t),
            None => self.finish_built_in(doc),
        }
    }

    fn finish_built_in(self, doc: &Doc) -> Result<Vec<u8>, String> {
        let n = self.slides.len();
        let notes = self.has_notes().then(NotesMaster::ours);
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut ct = format!(
            "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"jpeg\" ContentType=\"image/jpeg\"/><Default Extension=\"gif\" ContentType=\"image/gif\"/>\
<Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\
<Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
<Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
<Override PartName=\"/ppt/slideLayouts/slideLayout2.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
<Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>"
        );
        ct.push_str(&slide_overrides(n));
        ct = with_charts(&ct, &self.slides);
        if notes.is_some() {
            ct.push_str(&notes_overrides(
                &self.slides,
                Some("/ppt/theme/theme2.xml"),
            ));
        }
        ct.push_str("</Types>");
        files.push(("[Content_Types].xml".into(), ct.into_bytes()));
        files.push(("_rels/.rels".into(), format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\">\
<Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"ppt/presentation.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>").into_bytes()));
        files.push(("docProps/core.xml".into(), core_xml(doc).into_bytes()));
        files.push(("ppt/presentation.xml".into(), format!("{HEAD}<p:presentation {NS} saveSubsetFonts=\"1\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rIdM\"/></p:sldMasterIdLst>{}{}<p:sldSz cx=\"{}\" cy=\"{}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>",
            if notes.is_some() { NOTES_MASTER_ID } else { "" }, sld_ids(n), e(W), e(H)).into_bytes()));
        let mut prels = format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rIdM\" Type=\"{REL}/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/><Relationship Id=\"rIdT\" Type=\"{REL}/theme\" Target=\"theme/theme1.xml\"/>");
        prels.push_str(&slide_rels(n));
        if notes.is_some() {
            prels.push_str(NOTES_MASTER_REL);
        }
        prels.push_str("</Relationships>");
        files.push(("ppt/_rels/presentation.xml.rels".into(), prels.into_bytes()));
        let l = &self.look;
        if notes.is_some() {
            files.extend(notes_master_parts("../theme/theme2.xml"));
            files.push(("ppt/theme/theme2.xml".into(), theme_xml(l).into_bytes()));
        }
        files.push(("ppt/slideMasters/slideMaster1.xml".into(), format!("{HEAD}<p:sldMaster {NS}><p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree>{GROUP}{}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rIdL\"/><p:sldLayoutId id=\"2147483650\" r:id=\"rIdL2\"/></p:sldLayoutIdLst></p:sldMaster>", l.bg, content_phs()).into_bytes()));
        files.push(("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rIdL\" Type=\"{REL}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/><Relationship Id=\"rIdL2\" Type=\"{REL}/slideLayout\" Target=\"../slideLayouts/slideLayout2.xml\"/><Relationship Id=\"rIdT\" Type=\"{REL}/theme\" Target=\"../theme/theme1.xml\"/></Relationships>").into_bytes()));
        for (k, kind, name, phs) in [
            (1, "title", "Title Slide", title_phs()),
            (2, "obj", "Title and Content", content_phs()),
        ] {
            files.push((format!("ppt/slideLayouts/slideLayout{k}.xml"), format!("{HEAD}<p:sldLayout {NS} type=\"{kind}\" preserve=\"1\"><p:cSld name=\"{name}\"><p:spTree>{GROUP}{phs}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>").into_bytes()));
            files.push((format!("ppt/slideLayouts/_rels/slideLayout{k}.xml.rels"), format!("{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>").into_bytes()));
        }
        files.push(("ppt/theme/theme1.xml".into(), theme_xml(l).into_bytes()));
        for (k, s) in self.slides.into_iter().enumerate() {
            files.extend(Self::slide_parts(
                k + 1,
                &s,
                if s.title_slide {
                    "../slideLayouts/slideLayout1.xml"
                } else {
                    "../slideLayouts/slideLayout2.xml"
                },
                notes.as_ref(),
            ));
            for (name, png) in s.images {
                files.push((format!("ppt/media/{name}"), png));
            }
        }
        zip(&files)
    }

    /// The template's package with its slides replaced by the deck's.
    fn finish_template(self, doc: &Doc, t: Template) -> Result<Vec<u8>, String> {
        let n = self.slides.len();
        // speaker notes: on the template's notes master, else on ours
        let notes = self.has_notes().then(|| t.notes_master.clone());
        let add_master = matches!(notes, Some(None));
        let notes = notes.map(|m| m.unwrap_or_else(NotesMaster::ours));
        let dropped = |name: &str, replaced: &[String]| {
            name.starts_with("ppt/slides/")
                || name.starts_with("ppt/notesSlides/")
                || name == "docProps/core.xml"
                || replaced.iter().any(|r| r == name)
        };
        // layouts with a slide-number placeholder: their slides fill it
        let numbered: Vec<(String, String)> = t
            .parts
            .iter()
            .filter(|(name, _)| name.starts_with("ppt/slideLayouts/") && name.ends_with(".xml"))
            .filter_map(|(name, data)| {
                let x = String::from_utf8_lossy(data);
                let ph = elements(&x, "p:ph").find(|p| attr(p, "type") == Some("sldNum"))?;
                let idx = attr(ph, "idx").unwrap_or("12").to_string();
                Some((
                    name.trim_start_matches("ppt/slideLayouts/").to_string(),
                    idx,
                ))
            })
            .collect();
        // the report's fonts that the template's themes name: embedded
        let families: Vec<String> = t
            .parts
            .iter()
            .filter(|(name, _)| name.starts_with("ppt/theme/") && name.ends_with(".xml"))
            .flat_map(|(_, data)| {
                let x = String::from_utf8_lossy(data).into_owned();
                ["a:majorFont", "a:minorFont"]
                    .iter()
                    .filter_map(|tag| {
                        let (a, b) = element_at(&x, tag, 0)?;
                        start_tag(&x[a..b], "a:latin")
                            .and_then(|t| attr(t, "typeface"))
                            .map(str::to_string)
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let (faces, _) = crate::pptx_fonts::faces_for(&doc.fonts, &families);
        // a template's own embedded fonts of these families (often subsets of
        // the characters its sample slides used) give way to the full ones:
        // their entries, relationships and files go
        let mut replaced_rids: Vec<String> = Vec::new();
        if let Some((_, pres)) = t.parts.iter().find(|(n, _)| n == "ppt/presentation.xml") {
            let pres = String::from_utf8_lossy(pres);
            for ef in elements(&pres, "p:embeddedFont") {
                let tf = start_tag(ef, "p:font")
                    .and_then(|t| attr(t, "typeface"))
                    .unwrap_or("");
                if faces.iter().any(|f| f.family.eq_ignore_ascii_case(tf)) {
                    let mut from = 0;
                    while let Some(i) = ef[from..].find("r:id=\"") {
                        let a = from + i + 6;
                        let Some(e) = ef[a..].find('"') else { break };
                        replaced_rids.push(ef[a..a + e].to_string());
                        from = a + e;
                    }
                }
            }
        }
        let replaced_files: Vec<String> = t
            .parts
            .iter()
            .find(|(n, _)| n == "ppt/_rels/presentation.xml.rels")
            .map(|(_, d)| {
                let r = String::from_utf8_lossy(d).into_owned();
                elements(&r, "Relationship")
                    .filter(|el| {
                        attr(el, "Id").is_some_and(|i| replaced_rids.iter().any(|x| x == i))
                    })
                    .filter_map(|el| attr(el, "Target").map(|t| resolve_part("ppt", t)))
                    .collect()
            })
            .unwrap_or_default();
        let mut font_list = String::new();
        let mut font_rels = String::new();
        let mut font_files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut fams: Vec<String> = Vec::new();
        for f in &faces {
            if !fams.contains(&f.family) {
                fams.push(f.family.clone());
            }
        }
        for fam in &fams {
            let mut slots = String::new();
            for (tag, bold, italic) in [
                ("regular", false, false),
                ("bold", true, false),
                ("italic", false, true),
                ("boldItalic", true, true),
            ] {
                if let Some(f) = faces
                    .iter()
                    .find(|f| &f.family == fam && f.bold == bold && f.italic == italic)
                {
                    let k = font_files.len() + 1;
                    font_files.push((format!("ppt/fonts/anofox-font{k}.fntdata"), f.eot.clone()));
                    font_rels.push_str(&format!(
                        "<Relationship Id=\"rIdAnofoxFont{k}\" Type=\"{REL}/font\" Target=\"fonts/anofox-font{k}.fntdata\"/>"
                    ));
                    slots.push_str(&format!("<p:{tag} r:id=\"rIdAnofoxFont{k}\"/>"));
                }
            }
            font_list.push_str(&format!(
                "<p:embeddedFont><p:font typeface=\"{}\"/>{slots}</p:embeddedFont>",
                esc(fam)
            ));
        }
        // what only the template's own slides show goes with them (#1597)
        let mut replaced_files = replaced_files;
        replaced_files.extend(only_on_slides(&t.parts));
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut have_core = false;
        for (name, data) in t.parts {
            if dropped(&name, &replaced_files) {
                have_core |= name == "docProps/core.xml";
                continue;
            }
            let text = || String::from_utf8_lossy(&data).into_owned();
            let data = match name.as_str() {
                "[Content_Types].xml" => {
                    let mut ct = retain(&text(), "Override", |el| {
                        let part = attr(el, "PartName").unwrap_or("");
                        !(part.starts_with("/ppt/slides/")
                            || part.starts_with("/ppt/notesSlides/")
                            || part
                                .strip_prefix('/')
                                .is_some_and(|p| replaced_files.iter().any(|r| r == p)))
                    })
                    .replace(
                        "presentationml.template.main+xml",
                        "presentationml.presentation.main+xml",
                    );
                    for (ext, mime) in [
                        ("png", "image/png"),
                        ("jpeg", "image/jpeg"),
                        ("gif", "image/gif"),
                    ] {
                        if !ct
                            .to_ascii_lowercase()
                            .contains(&format!("extension=\"{ext}\""))
                        {
                            ct = ct.replacen(
                                "<Default ",
                                &format!("<Default Extension=\"{ext}\" ContentType=\"{mime}\"/><Default "),
                                1,
                            );
                        }
                    }
                    if !font_files.is_empty()
                        && !ct.to_ascii_lowercase().contains("extension=\"fntdata\"")
                    {
                        ct = ct.replacen(
                            "<Default ",
                            "<Default Extension=\"fntdata\" ContentType=\"application/x-fontdata\"/><Default ",
                            1,
                        );
                    }
                    if notes.is_some() {
                        let theme = add_master.then_some("/ppt/theme/anofox-notes-theme.xml");
                        let mut o = notes_overrides(&self.slides, theme);
                        if !add_master {
                            o = o.replace(&notes_master_override(), "");
                        }
                        ct = ct.replacen("</Types>", &format!("{o}</Types>"), 1);
                    }
                    if !have_core && !ct.contains("/docProps/core.xml") {
                        ct = ct.replacen("</Types>", "<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>", 1);
                    }
                    let ct = with_charts(&ct, &self.slides);
                    ct.replacen("</Types>", &format!("{}</Types>", slide_overrides(n)), 1)
                }
                "_rels/.rels" => {
                    let r = text();
                    if r.contains("docProps/core.xml") {
                        r
                    } else {
                        r.replacen("</Relationships>", "<Relationship Id=\"rIdAnofoxCore\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>", 1)
                    }
                }
                "ppt/_rels/presentation.xml.rels" => retain(&text(), "Relationship", |el| {
                    !attr(el, "Type").unwrap_or("").ends_with("/slide")
                        && !attr(el, "Id").is_some_and(|i| replaced_rids.iter().any(|x| x == i))
                })
                .replacen(
                    "</Relationships>",
                    &format!(
                        "{}{}{font_rels}</Relationships>",
                        slide_rels(n),
                        if add_master { NOTES_MASTER_REL } else { "" }
                    ),
                    1,
                ),
                "ppt/presentation.xml" => {
                    let mut p = presentation_with(&text(), &sld_ids(n))?;
                    if !font_list.is_empty() {
                        // the template's entries for the families replaced go
                        p = retain(&p, "p:embeddedFont", |ef| {
                            let tf = start_tag(ef, "p:font")
                                .and_then(|t| attr(t, "typeface"))
                                .unwrap_or("");
                            !faces.iter().any(|f| f.family.eq_ignore_ascii_case(tf))
                        });
                        p = with_embedded_fonts(&p, &font_list);
                    }
                    if add_master {
                        p.replacen(
                            "</p:sldMasterIdLst>",
                            &format!("</p:sldMasterIdLst>{NOTES_MASTER_ID}"),
                            1,
                        )
                    } else {
                        p
                    }
                }
                _ => {
                    files.push((name, data));
                    continue;
                }
            };
            files.push((name, data.into_bytes()));
        }
        files.extend(font_files);
        files.push(("docProps/core.xml".into(), core_xml(doc).into_bytes()));
        if add_master {
            files.extend(notes_master_parts("../theme/anofox-notes-theme.xml"));
            files.push((
                "ppt/theme/anofox-notes-theme.xml".into(),
                theme_xml(&with_defaults(&Look::default())).into_bytes(),
            ));
        }
        for (k, mut s) in self.slides.into_iter().enumerate() {
            let layout = if s.title_slide {
                &t.title_layout
            } else {
                s.layout.as_ref().unwrap_or(&t.content_layout)
            };
            if let Some((_, idx)) = numbered.iter().find(|(l, _)| l == layout) {
                s.shapes.push_str(&format!(
                    "<p:sp><p:nvSpPr><p:cNvPr id=\"9999\" name=\"Slide Number\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldNum\" sz=\"quarter\" idx=\"{}\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:fld id=\"{{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}}\" type=\"slidenum\"><a:rPr lang=\"en-US\"/><a:t>{}</a:t></a:fld><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody></p:sp>",
                    esc(idx),
                    k + 1
                ));
            }
            files.extend(Self::slide_parts(
                k + 1,
                &s,
                &format!("../slideLayouts/{layout}"),
                notes.as_ref(),
            ));
            for (name, png) in s.images {
                files.push((format!("ppt/media/{name}"), png));
            }
        }
        zip(&files)
    }
}

/// The content types with the slides' charts and their workbooks (#1604).
fn with_charts(ct: &str, slides: &[Slide]) -> String {
    let mut out = ct.to_string();
    let charts: Vec<u32> = slides
        .iter()
        .flat_map(|s| s.charts.iter().map(|c| c.0))
        .collect();
    if charts.is_empty() {
        return out;
    }
    if !out.to_ascii_lowercase().contains("extension=\"xlsx\"") {
        out = out.replacen("<Default ", "<Default Extension=\"xlsx\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet\"/><Default ", 1);
    }
    let o: String = charts
        .iter()
        .map(|k| format!("<Override PartName=\"/ppt/charts/anofox-chart{k}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/>"))
        .collect();
    match out.find("</Types>") {
        Some(at) => out.insert_str(at, &o),
        None => out.push_str(&o),
    }
    out
}

const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

/// The parts of a template that only its own slides use — pictures, charts
/// with their workbooks, drawings: they go with those slides (#1597, #1604).
fn only_on_slides(parts: &[(String, Vec<u8>)]) -> Vec<String> {
    let own = |n: &str| n.starts_with("ppt/slides/") || n.starts_with("ppt/notesSlides/");
    let of_kind = |p: &str| {
        ["media", "charts", "embeddings", "drawings", "diagrams"]
            .iter()
            .any(|d| p.starts_with(&format!("ppt/{d}/")))
    };
    let targets = |rels: &str, data: &[u8]| -> Vec<String> {
        let dir = rels.split("/_rels/").next().unwrap_or("").to_string();
        let x = String::from_utf8_lossy(data).into_owned();
        elements(&x, "Relationship")
            .filter(|el| attr(el, "TargetMode") != Some("External"))
            .filter_map(|el| attr(el, "Target").map(|t| resolve_part(&dir, t)))
            .filter(|p| of_kind(p))
            .collect()
    };
    let rels_of = |p: &str| match p.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{p}.rels"),
    };
    // everything reached from the slides, or from the rest
    let reach = |slides: bool| {
        let mut found: Vec<String> = Vec::new();
        let mut next: Vec<String> = parts
            .iter()
            .filter(|(n, _)| n.ends_with(".rels") && own(n) == slides)
            // (what a chart needs counts for whoever shows the chart)
            .filter(|(n, _)| !of_kind(n))
            .flat_map(|(n, d)| targets(n, d))
            .collect();
        while let Some(p) = next.pop() {
            if found.contains(&p) {
                continue;
            }
            let rels = rels_of(&p);
            if let Some((n, d)) = parts.iter().find(|x| x.0 == rels) {
                next.extend(targets(n, d));
            }
            found.push(p);
        }
        found
    };
    let kept = reach(false);
    let mut out: Vec<String> = reach(true)
        .into_iter()
        .filter(|p| !kept.contains(p))
        .collect();
    let rels: Vec<String> = out.iter().map(|p| rels_of(p)).collect();
    out.extend(rels);
    out
}

/// A placeholder of the built-in look's layouts: `ph` its `<p:ph …/>`, its
/// place in inches, its prompt and its first level's style.
fn layout_ph(id: u32, name: &str, ph: &str, r: Rect, prompt: &str, style: &str) -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>{ph}</p:nvPr></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>\
<p:txBody><a:bodyPr><a:normAutofit/></a:bodyPr><a:lstStyle>{style}</a:lstStyle><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{prompt}</a:t></a:r></a:p></p:txBody></p:sp>",
        e(r.0), e(r.1), e(r.2), e(r.3)
    )
}

/// A list style's first level: size (points), bold, a theme colour.
fn lvl1(pt: u32, bold: bool, color: &str, bullet: bool) -> String {
    let (margin, mark) = if bullet {
        (
            "marL=\"285750\" indent=\"-285750\"",
            "<a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/>",
        )
    } else {
        ("marL=\"0\" indent=\"0\"", "<a:buNone/>")
    };
    format!(
        "<a:lvl1pPr {margin}>{mark}<a:defRPr sz=\"{}\" b=\"{}\"><a:solidFill><a:schemeClr val=\"{color}\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr>",
        pt * 100,
        u8::from(bold)
    )
}

/// The built-in *Title and Content* layout's placeholders (its master's too).
fn content_phs() -> String {
    let w = W - 2.0 * MX;
    layout_ph(
        2,
        "Title",
        "<p:ph type=\"title\"/>",
        (MX, 0.4, w, 0.9),
        "Title",
        &lvl1(30, true, "tx2", false),
    ) + &layout_ph(
        3,
        "Text",
        "<p:ph type=\"body\" idx=\"1\"/>",
        (MX, BODY_TOP, w, BODY_BOTTOM - BODY_TOP),
        "Text",
        &lvl1(16, false, "tx1", true),
    )
}

/// The built-in *Title Slide* layout's placeholders.
fn title_phs() -> String {
    let (x, w) = (MX + 0.2, W - 2.0 * MX - 0.4);
    layout_ph(
        2,
        "Title",
        "<p:ph type=\"ctrTitle\"/>",
        (x, 2.2, w, 1.6),
        "Title",
        &lvl1(40, true, "tx2", false),
    ) + &layout_ph(
        3,
        "Subtitle",
        "<p:ph type=\"subTitle\" idx=\"1\"/>",
        (x, 3.85, w, 0.7),
        "Subtitle",
        &lvl1(20, false, "tx1", false),
    )
}

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
const GROUP: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

fn slide_overrides(n: usize) -> String {
    (1..=n)
        .map(|k| format!("<Override PartName=\"/ppt/slides/slide{k}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"))
        .collect()
}

fn slide_rels(n: usize) -> String {
    (1..=n)
        .map(|k| format!("<Relationship Id=\"rIdAnofoxS{k}\" Type=\"{REL}/slide\" Target=\"slides/slide{k}.xml\"/>"))
        .collect()
}

fn sld_ids(n: usize) -> String {
    let ids: String = (1..=n)
        .map(|k| format!("<p:sldId id=\"{}\" r:id=\"rIdAnofoxS{k}\"/>", 255 + k))
        .collect();
    format!("<p:sldIdLst>{ids}</p:sldIdLst>")
}

/// A notes master: its file in `ppt/notesMasters/` and the idx of its
/// slide image and notes body placeholders (P3).
#[derive(Clone, Debug, PartialEq)]
struct NotesMaster {
    file: String,
    img_idx: String,
    body_idx: String,
}

impl NotesMaster {
    /// The one [`notes_master_parts`] writes.
    fn ours() -> Self {
        NotesMaster {
            file: "anofox-notesMaster.xml".into(),
            img_idx: "2".into(),
            body_idx: "3".into(),
        }
    }
}

const NOTES_MASTER_ID: &str =
    "<p:notesMasterIdLst><p:notesMasterId r:id=\"rIdAnofoxN\"/></p:notesMasterIdLst>";
const NOTES_MASTER_REL: &str = "<Relationship Id=\"rIdAnofoxN\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster\" Target=\"notesMasters/anofox-notesMaster.xml\"/>";

fn notes_master_override() -> String {
    "<Override PartName=\"/ppt/notesMasters/anofox-notesMaster.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml\"/>".into()
}

/// The content types of the notes pages, our notes master and (`theme`)
/// its theme.
fn notes_overrides(slides: &[Slide], theme: Option<&str>) -> String {
    let mut o = notes_master_override();
    if let Some(t) = theme {
        o.push_str(&format!("<Override PartName=\"{t}\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>"));
    }
    for (k, s) in slides.iter().enumerate() {
        if !s.notes.is_empty() {
            o.push_str(&format!("<Override PartName=\"/ppt/notesSlides/notesSlide{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml\"/>", k + 1));
        }
    }
    o
}

/// A plain notes master (portrait: the slide above, the notes below) and
/// its relationships, its theme at `theme` (relative to it).
fn notes_master_parts(theme: &str) -> [(String, Vec<u8>); 2] {
    let ph = |id: u32, name: &str, ph: &str, (x, y, w, h): (i64, i64, i64, i64), body: &str| {
        format!("<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>{body}</p:sp>")
    };
    let text =
        "<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang=\"en-US\"/></a:p></p:txBody>";
    let shapes = ph(
        2,
        "Slide Image",
        "<p:ph type=\"sldImg\" idx=\"2\"/>",
        (685_800, 685_800, 5_486_400, 3_086_100),
        "",
    ) + &ph(
        3,
        "Notes",
        "<p:ph type=\"body\" sz=\"quarter\" idx=\"3\"/>",
        (685_800, 4_114_800, 5_486_400, 4_114_800),
        text,
    );
    [
        ("ppt/notesMasters/anofox-notesMaster.xml".into(), format!(
            "{HEAD}<p:notesMaster {NS}><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/></p:notesMaster>").into_bytes()),
        ("ppt/notesMasters/_rels/anofox-notesMaster.xml.rels".into(), format!(
            "{HEAD}<Relationships xmlns=\"{PKG_REL}\"><Relationship Id=\"rId1\" Type=\"{REL}/theme\" Target=\"{theme}\"/></Relationships>").into_bytes()),
    ]
}

fn core_xml(doc: &Doc) -> String {
    format!("{HEAD}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title>{}</cp:coreProperties>",
        esc(&doc.title), doc.author.as_deref().map(|a| format!("<dc:creator>{}</dc:creator>", esc(a))).unwrap_or_default())
}

/// The deck's theme: the report theme's colours as the scheme (accent1 its
/// accent), its font as the major and minor font.
fn theme_xml(l: &Look) -> String {
    let font = esc(&l.font);
    let solid = |c: &str| format!("<a:solidFill><a:schemeClr val=\"{c}\"/></a:solidFill>");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Report\"><a:themeElements>\
<a:clrScheme name=\"Report\"><a:dk1><a:srgbClr val=\"{ink}\"/></a:dk1><a:lt1><a:srgbClr val=\"{bg}\"/></a:lt1><a:dk2><a:srgbClr val=\"{heading}\"/></a:dk2><a:lt2><a:srgbClr val=\"{card}\"/></a:lt2>\
<a:accent1><a:srgbClr val=\"{accent}\"/></a:accent1><a:accent2><a:srgbClr val=\"{muted}\"/></a:accent2><a:accent3><a:srgbClr val=\"15803D\"/></a:accent3><a:accent4><a:srgbClr val=\"B45309\"/></a:accent4><a:accent5><a:srgbClr val=\"7C3AED\"/></a:accent5><a:accent6><a:srgbClr val=\"0E7490\"/></a:accent6>\
<a:hlink><a:srgbClr val=\"{accent}\"/></a:hlink><a:folHlink><a:srgbClr val=\"{muted}\"/></a:folHlink></a:clrScheme>\
<a:fontScheme name=\"Report\"><a:majorFont><a:latin typeface=\"{font}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:majorFont><a:minorFont><a:latin typeface=\"{font}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/></a:minorFont></a:fontScheme>\
<a:fmtScheme name=\"Report\"><a:fillStyleLst>{p}{p}{p}</a:fillStyleLst>\
<a:lnStyleLst><a:ln w=\"6350\">{p}</a:ln><a:ln w=\"12700\">{p}</a:ln><a:ln w=\"19050\">{p}</a:ln></a:lnStyleLst>\
<a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst>\
<a:bgFillStyleLst>{p}{p}{p}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>",
        ink = l.ink, bg = l.bg, heading = l.heading, card = l.card, accent = l.accent, muted = l.muted,
        p = solid("phClr"),
    )
}

/// A company template (`reference-doc:`, #1506 P2): its parts, the layouts
/// the title slide and the other slides take, their placeholders and the
/// content area.
struct Template {
    parts: Vec<(String, Vec<u8>)>,
    /// file names in `ppt/slideLayouts/`
    title_layout: String,
    content_layout: String,
    /// the title slide's `<p:ph …/>` for the title and the subtitle
    title_ph: String,
    subtitle_ph: Option<String>,
    /// the title slide's date placeholder (#1521), if it has one
    date_ph: Option<String>,
    frame: Frame,
    /// all its layouts, for `{layout="…"}` (#1521)
    layouts: Vec<Layout>,
    /// the master's placeholders and its title and body type (points,
    /// bold): what a layout's placeholder inherits (#1529)
    master_phs: Vec<(String, String, Option<Rect>)>,
    title_style: Option<(f64, bool)>,
    body_style: Option<(f64, bool)>,
    /// the body text's size (points): the *Title and Content* layout's
    /// text placeholder (#1530)
    text_pt: Option<f64>,
    /// the body text's line spacing (percent), from the same placeholder
    line_pct: Option<f64>,
    /// the template's own notes master (P3), if it has one
    notes_master: Option<NotesMaster>,
}

/// A layout: its file name, `type` and name.
struct Layout {
    file: String,
    kind: String,
    name: String,
    xml: String,
}

/// A rectangle in inches: x, y, width, height.
type Rect = (f64, f64, f64, f64);

impl Template {
    fn read(b: &[u8]) -> Result<Template, String> {
        // (a source stored in it is not the new deck's, #1597)
        let parts =
            crate::report_source::strip(unzip(b).map_err(|e| format!("reference-doc: {e}"))?);
        let text = |name: &str| {
            parts
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
        };
        let pres = text("ppt/presentation.xml")
            .ok_or("reference-doc: not a PowerPoint file or template (no ppt/presentation.xml)")?;
        if text("[Content_Types].xml").is_some_and(|c| c.contains("macroEnabled")) {
            return Err("reference-doc: a file with macros (.pptm / .potm) is not taken".into());
        }
        let size = start_tag(&pres, "p:sldSz");
        let num = |k: &str| {
            size.and_then(|t| attr(t, k))
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v / EMU)
        };
        let (w, h) = (num("cx").unwrap_or(W), num("cy").unwrap_or(H));
        let mut layouts: Vec<Layout> = parts
            .iter()
            .filter_map(|(n, d)| {
                let file = n.strip_prefix("ppt/slideLayouts/")?;
                if file.contains('/') || !file.ends_with(".xml") {
                    return None;
                }
                let xml = String::from_utf8_lossy(d).into_owned();
                Some(Layout {
                    file: file.to_string(),
                    kind: start_tag(&xml, "p:sldLayout")
                        .and_then(|t| attr(t, "type"))
                        .unwrap_or("cust")
                        .to_string(),
                    name: start_tag(&xml, "p:cSld")
                        .and_then(|t| attr(t, "name"))
                        .unwrap_or("")
                        .to_string(),
                    xml,
                })
            })
            .collect();
        // slideLayout2 before slideLayout10
        layouts.sort_by_key(|l| {
            let d: String = l.file.chars().filter(char::is_ascii_digit).collect();
            (d.parse::<u32>().unwrap_or(u32::MAX), l.file.clone())
        });
        if layouts.is_empty() {
            return Err("reference-doc: the template has no slide layouts".into());
        }
        // by name first (a template's own names), then by type
        let pick = |names: &[&str], kinds: &[&str]| -> Option<&Layout> {
            names
                .iter()
                .find_map(|n| layouts.iter().find(|l| l.name.eq_ignore_ascii_case(n)))
                .or_else(|| {
                    kinds
                        .iter()
                        .find_map(|k| layouts.iter().find(|l| l.kind == *k))
                })
        };
        let has_title = |l: &&Layout| placeholders(&l.xml).iter().any(|p| p.0 == "title");
        let title_l = pick(&["Title Slide"], &["title"]).unwrap_or(&layouts[0]);
        let content_l = pick(&["Title Only"], &["titleOnly"])
            .or_else(|| pick(&["Title and Content"], &["obj", "tx"]))
            .or_else(|| layouts.iter().find(has_title))
            .unwrap_or(&layouts[0]);
        let body_l = pick(&["Title and Content"], &["obj", "tx"]);

        // the master of the content layout
        let master = text(&format!("ppt/slideLayouts/_rels/{}.rels", content_l.file))
            .and_then(|r| {
                elements(&r, "Relationship")
                    .find(|el| attr(el, "Type").unwrap_or("").ends_with("/slideMaster"))
                    .and_then(|el| attr(el, "Target"))
                    .and_then(|t| t.rsplit('/').next())
                    .map(|f| format!("ppt/slideMasters/{f}"))
            })
            .and_then(|m| text(&m))
            .unwrap_or_default();
        let m_ph = placeholders(&master);
        let style = |tag: &str| {
            let (a, b) = element_at(&master, tag, 0)?;
            let st = &master[a..b];
            let lvl = element_at(st, "a:lvl1pPr", 0).map_or(st, |(a, b)| &st[a..b]);
            let d = start_tag(lvl, "a:defRPr")?;
            Some((
                attr(d, "sz")?.parse::<f64>().ok()? / 100.0,
                attr(d, "b") == Some("1"),
            ))
        };
        let (title_style, body_style) = (style("p:titleStyle"), style("p:bodyStyle"));
        let rect_of = |phs: &[(String, String, Option<Rect>)],
                       kinds: &[&str],
                       idx: Option<&str>| {
            phs.iter()
                .find(|p| {
                    kinds.contains(&p.0.as_str()) || idx.is_some_and(|i| p.1 == i && p.0 != "title")
                })
                .and_then(|p| p.2)
        };
        let title_r = rect_of(&placeholders(&content_l.xml), &["title"], None)
            .or_else(|| rect_of(&m_ph, &["title"], None));
        let body_r = body_l
            .and_then(|l| rect_of(&placeholders(&l.xml), &["body", "obj"], Some("1")))
            .or_else(|| rect_of(&m_ph, &["body"], None));
        let fallback = {
            let x = title_r.map_or(w * 0.05, |r| r.0);
            Frame {
                w,
                h,
                x,
                bw: w - 2.0 * x,
                top: title_r.map_or(h * 0.2, |r| r.1 + r.3 + 0.15),
                bottom: h - 0.5,
            }
        };
        let frame = match body_r {
            Some((x, y, bw, bh)) => Frame {
                w,
                h,
                x,
                bw,
                top: title_r.map_or(y, |t| y.max(t.1 + t.3 + 0.1)),
                bottom: y + bh,
            },
            None => fallback,
        };
        // too small or off the slide: a margin all round
        let frame = if frame.bottom - frame.top < 2.0
            || frame.bw < 3.0
            || frame.x < 0.0
            || frame.x + frame.bw > w + 0.01
            || frame.bottom > h + 0.01
        {
            fallback
        } else {
            frame
        };

        let tph = placeholders(&title_l.xml);
        let title_ph = if tph.iter().any(|p| p.0 == "ctrTitle") {
            "<p:ph type=\"ctrTitle\"/>".to_string()
        } else {
            "<p:ph type=\"title\"/>".to_string()
        };
        let subtitle_ph = tph
            .iter()
            .find(|p| p.0 == "subTitle")
            .map(|p| format!("<p:ph type=\"subTitle\" idx=\"{}\"/>", esc(&p.1)));
        // a notes master the presentation lists
        let notes_master = text("ppt/_rels/presentation.xml.rels")
            .and_then(|r| {
                elements(&r, "Relationship")
                    .find(|el| attr(el, "Type").unwrap_or("").ends_with("/notesMaster"))
                    .and_then(|el| attr(el, "Target"))
                    .and_then(|t| t.rsplit('/').next())
                    .map(str::to_string)
            })
            .and_then(|file| {
                let xml = text(&format!("ppt/notesMasters/{file}"))?;
                let phs = placeholders(&xml);
                let idx = |k: &str| phs.iter().find(|p| p.0 == k).map(|p| p.1.clone());
                Some(NotesMaster {
                    img_idx: idx("sldImg")?,
                    body_idx: idx("body")?,
                    file,
                })
            });
        let date_ph = tph
            .iter()
            .find(|p| p.0 == "dt")
            .map(|p| format!("<p:ph type=\"dt\" idx=\"{}\"/>", esc(&p.1)));
        let (title_layout, content_layout) = (title_l.file.clone(), content_l.file.clone());
        Ok(Template {
            notes_master,
            title_layout,
            content_layout,
            title_ph,
            subtitle_ph,
            date_ph,
            frame,
            text_pt: body_l.and_then(|l| body_text_size(&l.xml)),
            line_pct: body_l.and_then(|l| body_line_spacing(&l.xml)),
            layouts,
            master_phs: m_ph,
            title_style,
            body_style,
            parts,
        })
    }
}

/// The start tag `<name …>` (or `<name …/>`) of the first `name` element.
pub(crate) fn start_tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let mut from = 0;
    while let Some(i) = xml[from..].find(&open) {
        let at = from + i;
        let after = xml[at + open.len()..].chars().next()?;
        if after.is_whitespace() || after == '>' || after == '/' {
            let end = xml[at..].find('>')?;
            return Some(&xml[at..=at + end]);
        }
        from = at + open.len();
    }
    None
}

/// An attribute's value in a start tag (either quote).
pub(crate) fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    for q in ['"', '\''] {
        let pat = format!("{name}={q}");
        let mut from = 0;
        while let Some(i) = tag[from..].find(&pat) {
            let at = from + i;
            if tag[..at].ends_with(char::is_whitespace) {
                let r = &tag[at + pat.len()..];
                return r.find(q).map(|j| &r[..j]);
            }
            from = at + pat.len();
        }
    }
    None
}

/// The `<tag …/>` (or `<tag …>…</tag>`) elements of `xml`, whole.
pub(crate) fn elements<'a>(xml: &'a str, tag: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    let mut from = 0;
    std::iter::from_fn(move || {
        let (at, end) = element_at(xml, tag, from)?;
        from = end;
        Some(&xml[at..end])
    })
}

/// The next `tag` element at or after `from`: its start and end.
pub(crate) fn element_at(xml: &str, tag: &str, from: usize) -> Option<(usize, usize)> {
    let start = start_tag(&xml[from..], tag)?;
    let at = from + xml[from..].find(start)?;
    let mut end = at + start.len();
    if !start.ends_with("/>") {
        let close = format!("</{tag}>");
        end += xml[end..].find(&close)? + close.len();
    }
    Some((at, end))
}

/// `xml` with only the `tag` elements `keep` takes.
pub(crate) fn retain(xml: &str, tag: &str, keep: impl Fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut from = 0;
    while let Some((at, end)) = element_at(xml, tag, from) {
        out.push_str(&xml[from..at]);
        if keep(&xml[at..end]) {
            out.push_str(&xml[at..end]);
        }
        from = end;
    }
    out.push_str(&xml[from..]);
    out
}

/// `xml` without its first `tag` element (and with the `p:ext` holding it
/// when `in_ext`).
fn without(xml: &str, tag: &str, in_ext: bool) -> String {
    let Some((at, end)) = element_at(xml, tag, 0) else {
        return xml.to_string();
    };
    let (mut at, mut end) = (at, end);
    if in_ext {
        if let (Some(a), Some(b)) = (xml[..at].rfind("<p:ext "), xml[end..].find("</p:ext>")) {
            at = a;
            end += b + "</p:ext>".len();
        }
    }
    format!("{}{}", &xml[..at], &xml[end..])
}

/// The template's `presentation.xml` with the deck's slide list (its own
/// slides, sections and custom shows gone).
/// `presentation.xml` with its embedded fonts (`list`, the
/// `<p:embeddedFont>` elements): the list after the notes size (as the
/// schema orders it) and `embedTrueTypeFonts="1"`, without which PowerPoint
/// ignores them.
fn with_embedded_fonts(xml: &str, list: &str) -> String {
    let mut p = xml.to_string();
    // a list the template has: ours joins it
    if let Some(at) = p.find("</p:embeddedFontLst>") {
        p.insert_str(at, list);
    } else if let Some(at) = p.find("<p:notesSz") {
        let end = p[at..]
            .find("/>")
            .map(|e| at + e + 2)
            .or_else(|| p[at..].find("</p:notesSz>").map(|e| at + e + 12));
        if let Some(end) = end {
            p.insert_str(
                end,
                &format!("<p:embeddedFontLst>{list}</p:embeddedFontLst>"),
            );
        }
    }
    if !p.contains("embedTrueTypeFonts=") {
        p = p.replacen(
            "<p:presentation ",
            "<p:presentation embedTrueTypeFonts=\"1\" ",
            1,
        );
    }
    p
}

fn presentation_with(xml: &str, ids: &str) -> Result<String, String> {
    let mut x = without(xml, "p:sldIdLst", false);
    x = without(&x, "p:custShowLst", false);
    x = without(&x, "p14:sectionLst", true);
    let at = ["<p:sldSz", "<p:notesSz"]
        .iter()
        .find_map(|t| x.find(t))
        .ok_or("reference-doc: presentation.xml has no slide size")?;
    x.insert_str(at, ids);
    Ok(x)
}

/// A slide part's placeholders: (type, idx, place). An unnamed type is
/// `obj` (the content placeholder), an unnamed idx 0.
fn placeholders(xml: &str) -> Vec<(String, String, Option<Rect>)> {
    elements(xml, "p:sp")
        .filter_map(|sp| {
            let ph = start_tag(sp, "p:ph")?;
            let num = |t: Option<&str>, k: &str| -> Option<f64> {
                Some(attr(t?, k)?.parse::<f64>().ok()? / EMU)
            };
            let sppr = element_at(sp, "p:spPr", 0).map(|(a, b)| &sp[a..b]);
            let off = sppr.and_then(|s| start_tag(s, "a:off"));
            let ext = sppr.and_then(|s| start_tag(s, "a:ext"));
            let rect = (|| {
                Some((
                    num(off, "x")?,
                    num(off, "y")?,
                    num(ext, "cx")?,
                    num(ext, "cy")?,
                ))
            })();
            Some((
                attr(ph, "type").unwrap_or("obj").to_string(),
                attr(ph, "idx").unwrap_or("0").to_string(),
                rect,
            ))
        })
        .collect()
}

/// A placeholder of a layout (#1521): its `type` (none: a body / object
/// placeholder), `idx`, and whether it holds a number ("01" of a section
/// header): named so, or a text placeholder in large type (40 pt and up).
struct PhDetail {
    kind: Option<String>,
    idx: String,
    number: bool,
    /// its place (inches) and type (points, bold), for fitting text (#1529)
    rect: Option<Rect>,
    size: Option<f64>,
    bold: bool,
}

/// #1529: the share of its size, from 1 down to 0.6, at which `text` fits
/// `w` × `h` inches at `pt` points — an estimate from the characters per
/// line — and whether it is cut even then.
fn fit_share(text: &str, pt: f64, bold: bool, w: f64, h: f64) -> (f64, bool) {
    let fits = |f: f64| {
        let cw = pt * f * if bold { 0.56 } else { 0.5 } / 72.0;
        let per_line = (w / cw).floor().max(1.0);
        let lines: f64 = text
            .split('\n')
            .map(|l| (l.chars().count() as f64 / per_line).ceil().max(1.0))
            .sum();
        lines * pt * f * 1.2 / 72.0 <= h + 0.01
    };
    for k in 0..9 {
        let f = 1.0 - k as f64 * 0.05;
        if fits(f) {
            return (f, false);
        }
    }
    (0.6, true)
}

/// What stands for a link's relationship until its slide is written.
const LINK_MARK: &str = "r:id=\"link:";

/// A text box as the layout placeholder `ph`.
fn as_placeholder(sh: &str, name: &str, ph: &str) -> String {
    sh.replacen(
        "<p:cNvSpPr txBox=\"1\"/><p:nvPr/>",
        &format!("<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>{ph}</p:nvPr>"),
        1,
    )
    .replacen("name=\"Text ", &format!("name=\"{name} "), 1)
}

/// `<a:bodyPr …>` with PowerPoint's shrink-on-overflow at `f` of the size.
fn fit_body_pr(f: f64) -> String {
    if f < 1.0 {
        format!(
            "<a:bodyPr><a:normAutofit fontScale=\"{}\"/></a:bodyPr>",
            (f * 100_000.0).round() as i64
        )
    } else {
        "<a:bodyPr/>".into()
    }
}

/// A layout's first text placeholder's line spacing (percent), if it sets one.
fn body_line_spacing(xml: &str) -> Option<f64> {
    let sp = elements(xml, "p:sp").find(|sp| {
        start_tag(sp, "p:ph")
            .is_some_and(|ph| matches!(attr(ph, "type"), None | Some("body" | "obj")))
    })?;
    let at = sp.find("<a:lnSpc>")?;
    start_tag(&sp[at..], "a:spcPct")
        .and_then(|t| attr(t, "val"))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v / 1000.0)
}

/// A layout's first text placeholder's type size (points), if it sets one.
fn body_text_size(xml: &str) -> Option<f64> {
    elements(xml, "p:sp")
        .find(|sp| {
            start_tag(sp, "p:ph")
                .is_some_and(|ph| matches!(attr(ph, "type"), None | Some("body" | "obj")))
        })
        .and_then(|sp| start_tag(sp, "a:defRPr"))
        .and_then(|t| attr(t, "sz"))
        .and_then(|v| v.parse::<f64>().ok())
        .map(|v| v / 100.0)
}

fn ph_details(xml: &str) -> Vec<PhDetail> {
    elements(xml, "p:sp")
        .filter_map(|sp| {
            let ph = start_tag(sp, "p:ph")?;
            let kind = attr(ph, "type").map(str::to_string);
            let name = start_tag(sp, "p:cNvPr")
                .and_then(|t| attr(t, "name"))
                .unwrap_or("")
                .to_ascii_lowercase();
            let big = start_tag(sp, "a:defRPr")
                .and_then(|t| attr(t, "sz"))
                .and_then(|v| v.parse::<u32>().ok())
                .is_some_and(|sz| sz >= 4000);
            let text_ph = matches!(kind.as_deref(), None | Some("body" | "obj"));
            let rect = element_at(sp, "p:spPr", 0)
                .map(|(a, b)| &sp[a..b])
                .and_then(|sppr| {
                    let n =
                        |t: Option<&str>, k: &str| Some(attr(t?, k)?.parse::<f64>().ok()? / EMU);
                    let (off, ext) = (start_tag(sppr, "a:off"), start_tag(sppr, "a:ext"));
                    Some((n(off, "x")?, n(off, "y")?, n(ext, "cx")?, n(ext, "cy")?))
                });
            let def = start_tag(sp, "a:defRPr");
            Some(PhDetail {
                number: text_ph && (name.contains("number") || name.contains("nummer") || big),
                idx: attr(ph, "idx").unwrap_or("0").to_string(),
                kind,
                rect,
                size: def
                    .and_then(|t| attr(t, "sz"))
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|v| v / 100.0),
                bold: def.and_then(|t| attr(t, "b")) == Some("1"),
            })
        })
        .collect()
}

/// A company template's look for the Typst slides (#1525): the slide
/// size, the content area, the theme's colours and, per layout (by its
/// name, lower case), its background, its rectangles and pictures and its
/// placeholders' places and type — as `/design.json` data, the pictures as
/// files (`/tpl/…`).
pub struct Design {
    pub json: Value,
    pub files: Vec<(String, Vec<u8>)>,
}

pub fn slide_design(template: &[u8]) -> Result<Design, String> {
    use serde_json::json;
    let t = Template::read(template)?;
    let text = |name: &str| {
        t.parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
    };
    let pres = text("ppt/presentation.xml").unwrap_or_default();
    let size = start_tag(&pres, "p:sldSz");
    let num = |k: &str| {
        size.and_then(|t| attr(t, k))
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v / EMU)
    };
    let (w, h) = (num("cx").unwrap_or(W), num("cy").unwrap_or(H));
    // a part's relationships: rId → part name
    let rels_of = |part: &str| -> Vec<(String, String)> {
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        text(&format!("{dir}/_rels/{file}.rels"))
            .map(|r| {
                elements(&r, "Relationship")
                    .filter_map(|el| {
                        let id = attr(el, "Id")?.to_string();
                        let target = attr(el, "Target")?;
                        Some((id, resolve_part(dir, target)))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut media = |part: &str| -> Option<String> {
        let name = format!("/tpl/{}", part.trim_start_matches("ppt/"));
        if !files.iter().any(|(n, _)| *n == name) {
            let (_, d) = t.parts.iter().find(|(n, _)| n == part)?;
            files.push((name.clone(), d.clone()));
        }
        Some(name)
    };

    // the master of the content layout, and its theme
    let master_part = rels_of(&format!("ppt/slideLayouts/{}", t.content_layout))
        .into_iter()
        .find(|(_, p)| p.contains("slideMasters/"))
        .map(|(_, p)| p)
        .unwrap_or_else(|| "ppt/slideMasters/slideMaster1.xml".into());
    let master = text(&master_part).unwrap_or_default();
    let theme_xml = rels_of(&master_part)
        .into_iter()
        .find(|(_, p)| p.contains("theme/"))
        .and_then(|(_, p)| text(&p))
        .unwrap_or_default();
    let mut theme = serde_json::Map::new();
    if let Some((a, b)) = element_at(&theme_xml, "a:clrScheme", 0) {
        let scheme = &theme_xml[a..b];
        for k in [
            "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6",
        ] {
            let v = element_at(scheme, &format!("a:{k}"), 0).and_then(|(a, b)| {
                let el = &scheme[a..b];
                start_tag(el, "a:srgbClr")
                    .and_then(|t| attr(t, "val"))
                    .or_else(|| start_tag(el, "a:sysClr").and_then(|t| attr(t, "lastClr")))
                    .map(str::to_string)
            });
            if let Some(v) = v {
                theme.insert(k.into(), Value::String(v));
            }
        }
    }
    let colour = |el: &str| -> Option<String> {
        let (a, b) = element_at(el, "a:solidFill", 0)?;
        let f = &el[a..b];
        if let Some(v) = start_tag(f, "a:srgbClr").and_then(|t| attr(t, "val")) {
            return Some(v.to_string());
        }
        let name = start_tag(f, "a:schemeClr").and_then(|t| attr(t, "val"))?;
        let key = match name {
            "bg1" => "lt1",
            "tx1" => "dk1",
            "bg2" => "lt2",
            "tx2" => "dk2",
            n => n,
        };
        theme.get(key).and_then(Value::as_str).map(str::to_string)
    };
    let background = |xml: &str| -> Option<String> {
        let (a, b) = element_at(xml, "p:bg", 0)?;
        colour(&xml[a..b])
    };
    let rect_of = |sp: &str| -> Option<Rect> {
        let (a, b) = element_at(sp, "a:xfrm", 0)?;
        let x = &sp[a..b];
        let n = |t: Option<&str>, k: &str| Some(attr(t?, k)?.parse::<f64>().ok()? / EMU);
        let (off, ext) = (start_tag(x, "a:off"), start_tag(x, "a:ext"));
        Some((n(off, "x")?, n(off, "y")?, n(ext, "cx")?, n(ext, "cy")?))
    };
    let major_font = element_at(&theme_xml, "a:majorFont", 0)
        .and_then(|(a, b)| start_tag(&theme_xml[a..b], "a:latin"))
        .and_then(|t| attr(t, "typeface"))
        .unwrap_or("+mj-lt")
        .to_string();
    // the shapes a layout or master draws: filled rectangles and pictures
    // (groups left out)
    let mut drawn = |xml: &str, part: &str| -> Vec<Value> {
        let rels = rels_of(part);
        let tree = element_at(xml, "p:spTree", 0)
            .map(|(a, b)| retain(&xml[a..b], "p:grpSp", |_| false))
            .unwrap_or_default();
        let mut out = Vec::new();
        let mut from = 0;
        loop {
            let sp = element_at(&tree, "p:sp", from);
            let pic = element_at(&tree, "p:pic", from);
            let (at, end, is_pic) = match (sp, pic) {
                (Some(a), Some(b)) if b.0 < a.0 => (b.0, b.1, true),
                (Some(a), _) => (a.0, a.1, false),
                (None, Some(b)) => (b.0, b.1, true),
                (None, None) => break,
            };
            from = end;
            let el = &tree[at..end];
            if start_tag(el, "p:ph").is_some() {
                continue;
            }
            let Some((x, y, w, h)) = rect_of(el) else {
                continue;
            };
            if is_pic {
                let Some(src) = start_tag(el, "a:blip")
                    .and_then(|t| attr(t, "r:embed"))
                    .and_then(|id| rels.iter().find(|(i, _)| i == id))
                    .and_then(|(_, p)| media(p))
                else {
                    continue;
                };
                let crop = start_tag(el, "a:srcRect")
                    .map(|t| {
                        ["l", "t", "r", "b"].map(|k| {
                            attr(t, k)
                                .and_then(|v| v.parse::<f64>().ok())
                                .unwrap_or(0.0)
                                / 100_000.0
                        })
                    })
                    .unwrap_or([0.0; 4]);
                out.push(
                    json!({"t": "img", "x": x, "y": y, "w": w, "h": h, "src": src, "crop": crop}),
                );
            } else {
                if let Some(fill) = element_at(el, "p:spPr", 0).and_then(|(a, b)| colour(&el[a..b]))
                {
                    let geom = start_tag(el, "a:prstGeom")
                        .and_then(|t| attr(t, "prst"))
                        .unwrap_or("rect");
                    out.push(json!({"t": "rect", "x": x, "y": y, "w": w, "h": h, "fill": fill, "round": geom == "roundRect"}));
                }
                // a layout's own text (a claim, a footer line): its paragraphs
                // in its first run's size, weight, italics, colour and font
                let paras: Vec<String> = elements(el, "a:p")
                    .map(|p| {
                        elements(p, "a:t")
                            .map(|t| {
                                let inner = t.find('>').map_or("", |i| &t[i + 1..]);
                                crate::report_import::unescape(inner.trim_end_matches("</a:t>"))
                            })
                            .collect::<String>()
                    })
                    .filter(|t| !t.trim().is_empty())
                    .collect();
                if !paras.is_empty() {
                    let r = element_at(el, "a:rPr", 0).map_or("", |(a, b)| &el[a..b]);
                    let tag = start_tag(r, "a:rPr");
                    let face = start_tag(r, "a:latin").and_then(|t| attr(t, "typeface"));
                    out.push(json!({
                        "t": "text", "x": x, "y": y, "w": w, "h": h,
                        "lines": paras,
                        "size": tag.and_then(|t| attr(t, "sz")).and_then(|v| v.parse::<f64>().ok()).map_or(18.0, |v| v / 100.0),
                        "bold": tag.and_then(|t| attr(t, "b")) == Some("1"),
                        "italic": tag.and_then(|t| attr(t, "i")) == Some("1"),
                        "color": colour(r),
                        "major": face.is_some_and(|f| f == "+mj-lt" || f == major_font),
                    }));
                }
            }
        }
        out
    };
    // a text style: the first level's size, weight and colour
    let style = |xml: &str, tag: &str| -> (Option<f64>, Option<bool>, Option<String>) {
        let Some((a, b)) = element_at(xml, tag, 0) else {
            return (None, None, None);
        };
        let s = &xml[a..b];
        let lvl = element_at(s, "a:lvl1pPr", 0).map_or(s, |(a, b)| &s[a..b]);
        let d = start_tag(lvl, "a:defRPr");
        (
            d.and_then(|t| attr(t, "sz"))
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v / 100.0),
            d.and_then(|t| attr(t, "b")).map(|v| v == "1"),
            element_at(lvl, "a:defRPr", 0).and_then(|(a, b)| colour(&lvl[a..b])),
        )
    };
    let master_title = style(&master, "p:titleStyle");
    let master_body = style(&master, "p:bodyStyle");
    let master_phs: Vec<(String, String, Option<Rect>)> = placeholders(&master);
    let master_bg = background(&master);
    let master_items = drawn(&master, &master_part);

    let mut layouts = serde_json::Map::new();
    for l in &t.layouts {
        let part = format!("ppt/slideLayouts/{}", l.file);
        let show_master =
            start_tag(&l.xml, "p:sldLayout").and_then(|t| attr(t, "showMasterSp")) != Some("0");
        let mut items = if show_master {
            master_items.clone()
        } else {
            Vec::new()
        };
        items.extend(drawn(&l.xml, &part));
        let mut ph = serde_json::Map::new();
        let mut pics = Vec::new();
        for sp in elements(&l.xml, "p:sp") {
            let Some(tag) = start_tag(sp, "p:ph") else {
                continue;
            };
            let kind = attr(tag, "type").unwrap_or("obj");
            let name = start_tag(sp, "p:cNvPr")
                .and_then(|t| attr(t, "name"))
                .unwrap_or("")
                .to_ascii_lowercase();
            let rect = rect_of(sp).or_else(|| {
                master_phs
                    .iter()
                    .find(|m| m.0 == kind || (kind == "ctrTitle" && m.0 == "title"))
                    .and_then(|m| m.2)
            });
            let Some((x, y, w, h)) = rect else { continue };
            if kind == "pic" {
                pics.push(json!({"x": x, "y": y, "w": w, "h": h}));
                continue;
            }
            let (sz, b, c) = style(sp, "a:lstStyle");
            let title = matches!(kind, "title" | "ctrTitle");
            let m = if title { &master_title } else { &master_body };
            let anchor = start_tag(sp, "a:bodyPr")
                .and_then(|t| attr(t, "anchor"))
                .unwrap_or("t");
            let big = sz.is_some_and(|s| s >= 40.0);
            let lst = element_at(sp, "a:lstStyle", 0).map_or("", |(a, b)| &sp[a..b]);
            let face = start_tag(lst, "a:latin").and_then(|t| attr(t, "typeface"));
            let major = face.map_or(title, |f| f == "+mj-lt" || f == major_font);
            let italic = start_tag(lst, "a:defRPr").and_then(|t| attr(t, "i")) == Some("1");
            let role = match kind {
                "sldNum" => "slidenum",
                "title" | "ctrTitle" => "title",
                "subTitle" => "subtitle",
                "dt" => "date",
                "body" | "obj" if name.contains("number") || name.contains("nummer") || big => {
                    "number"
                }
                // the first text placeholder takes a subtitle
                "body" | "obj" if ph.contains_key("body") => continue,
                "body" | "obj" => "body",
                _ => continue,
            };
            if ph.contains_key(role) {
                continue;
            }
            ph.insert(
                role.into(),
                json!({
                    "x": x, "y": y, "w": w, "h": h,
                    "size": sz.or(m.0).unwrap_or(if title { 28.0 } else { 16.0 }),
                    "bold": b.or(m.1).unwrap_or(false),
                    "color": c.or_else(|| m.2.clone()),
                    "anchor": anchor,
                    "major": major,
                    "italic": italic,
                    "align": start_tag(lst, "a:lvl1pPr").and_then(|t| attr(t, "algn")).unwrap_or("l"),
                }),
            );
        }
        ph.insert("pic".into(), Value::Array(pics));
        layouts.insert(
            l.name.trim().to_lowercase(),
            json!({"bg": background(&l.xml).or_else(|| master_bg.clone()), "items": items, "ph": ph}),
        );
    }
    let name_of = |file: &str| {
        t.layouts
            .iter()
            .find(|l| l.file == file)
            .map(|l| l.name.trim().to_lowercase())
            .unwrap_or_default()
    };
    // the boxes' theme colours (#1516), as the deck's template_look draws them
    let tc = |k: &str, d: &str| {
        theme
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or(d)
            .to_string()
    };
    let (dk1, lt1, accent) = (
        tc("dk1", "000000"),
        tc("lt1", "FFFFFF"),
        tc("accent1", "1D4ED8"),
    );
    let look = json!({
        "accent": accent, "ink": dk1, "bg": lt1, "heading": tc("dk2", &dk1),
        "card": mix(&accent, &lt1, 0.15), "muted": mix(&dk1, &lt1, 0.65), "line": mix(&dk1, &lt1, 0.25),
    });
    // the theme's fonts: headings (major) and text (minor)
    let font = |tag: &str| {
        element_at(&theme_xml, tag, 0)
            .and_then(|(a, b)| start_tag(&theme_xml[a..b], "a:latin"))
            .and_then(|t| attr(t, "typeface"))
            .unwrap_or("")
            .to_string()
    };
    let fonts = json!({"major": font("a:majorFont"), "minor": font("a:minorFont")});
    let f = t.frame;
    Ok(Design {
        json: json!({
            "w": w, "h": h,
            "frame": {"x": f.x, "top": f.top, "w": f.bw, "bottom": f.bottom},
            "theme": theme,
            "look": look,
            "fonts": fonts,
            "text_size": t.text_pt,
            "line_spacing": t.line_pct,
            "title": name_of(&t.title_layout),
            "content": name_of(&t.content_layout),
            "layouts": layouts,
        }),
        files,
    })
}

/// `a` × `t` + `b` × (1 − `t`), colours as `RRGGBB`.
fn mix(a: &str, b: &str, t: f64) -> String {
    let ch = |c: &str, k: usize| {
        u8::from_str_radix(c.get(k..k + 2).unwrap_or("00"), 16).unwrap_or(0) as f64
    };
    (0..3)
        .map(|i| {
            format!(
                "{:02X}",
                (ch(a, 2 * i) * t + ch(b, 2 * i) * (1.0 - t)).round() as u8
            )
        })
        .collect()
}

/// `dashboard template check` (#1530): a template's layouts — name, type,
/// placeholders, what each draws — which ones the deck uses, and what will
/// go wrong, as text.
pub fn template_check(template: &[u8]) -> Result<String, String> {
    let t = Template::read(template)?;
    let d = slide_design(template)?;
    let mut out = String::new();
    let n_masters = t
        .parts
        .iter()
        .filter(|(n, _)| {
            n.starts_with("ppt/slideMasters/") && n.ends_with(".xml") && !n.contains("_rels")
        })
        .count();
    let slides: Vec<&(String, Vec<u8>)> = t
        .parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .collect();
    out.push_str(&format!(
        "slide {:.2} × {:.2} in, {} master{}, {} layout{}, {} sample slide{}\n",
        d.json["w"].as_f64().unwrap_or(0.0),
        d.json["h"].as_f64().unwrap_or(0.0),
        n_masters,
        if n_masters == 1 { "" } else { "s" },
        t.layouts.len(),
        if t.layouts.len() == 1 { "" } else { "s" },
        slides.len(),
        if slides.len() == 1 { "" } else { "s" },
    ));
    let name_of = |file: &str| {
        t.layouts
            .iter()
            .find(|l| l.file == file)
            .map(|l| l.name.clone())
            .unwrap_or_default()
    };
    out.push_str(&format!(
        "title slide: {}   other slides: {}   (pick another with # Heading {{layout=\"…\"}})\n\n",
        name_of(&t.title_layout),
        name_of(&t.content_layout)
    ));
    let mut empty = Vec::new();
    let mut exported = Vec::new();
    for l in &t.layouts {
        let key = l.name.trim().to_lowercase();
        let lay = &d.json["layouts"][&key];
        let ph = &lay["ph"];
        let mut parts: Vec<String> = ["title", "subtitle", "number", "date", "body"]
            .iter()
            .filter(|k| ph.get(**k).is_some())
            .map(|k| k.to_string())
            .collect();
        let pics = ph["pic"].as_array().map_or(0, Vec::len);
        if pics > 0 {
            parts.push(format!("picture×{pics}"));
        }
        let items = lay["items"].as_array().map_or(0, Vec::len);
        let bg = lay["bg"]
            .as_str()
            .map(|c| format!(" bg #{c}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {:<28} {:<10} {:<40} draws {items}{bg}\n",
            l.name.trim(),
            l.kind,
            if parts.is_empty() {
                "—".to_string()
            } else {
                parts.join(", ")
            },
        ));
        let own_items = drawn_count(&l.xml);
        if parts.is_empty() && own_items == 0 {
            empty.push(l.name.trim().to_string());
        }
        let n = l.name.trim();
        if n.starts_with("Generated (")
            || n.starts_with("CUSTOM")
            || (n.len() > 2 && n == n.to_uppercase() && n.contains('_'))
        {
            exported.push(n.to_string());
        }
    }
    let mut warn = Vec::new();
    if !empty.is_empty() {
        // the sample slides on those layouts
        let empty_files: Vec<&str> = t
            .layouts
            .iter()
            .filter(|l| empty.iter().any(|e| e == l.name.trim()))
            .map(|l| l.file.as_str())
            .collect();
        let on_empty = slides
            .iter()
            .filter(|(n, _)| {
                let file = n.rsplit('/').next().unwrap_or("");
                t.parts
                    .iter()
                    .find(|(r, _)| *r == format!("ppt/slides/_rels/{file}.rels"))
                    .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
                    .is_some_and(|r| {
                        empty_files
                            .iter()
                            .any(|f| r.contains(&format!("slideLayouts/{f}\"")))
                    })
            })
            .count();
        warn.push(format!(
            "{} layout{} hold neither placeholders nor shapes of their own ({}…){}: slides on them carry their look themselves, and it is lost when the sample slides are dropped — make real layouts of them (`dashboard import`)",
            empty.len(),
            if empty.len() == 1 { "" } else { "s" },
            empty.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
            if on_empty > 0 { format!(", {on_empty} of the {} sample slides on them", slides.len()) } else { String::new() }
        ));
    }
    if !exported.is_empty() {
        warn.push(format!(
            "{} layout name{} look exported (Google Slides: {}…): rename them in the slide master (Title Slide, Section Header, Title Only, …) so authors can pick them",
            exported.len(),
            if exported.len() == 1 { "" } else { "s" },
            exported.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if t.layouts.len() > 20 {
        warn.push(format!(
            "{} layouts: keep the ones the deck needs (under 15 is easier to pick from)",
            t.layouts.len()
        ));
    }
    if !t
        .layouts
        .iter()
        .any(|l| l.name.trim().eq_ignore_ascii_case("Title Slide"))
    {
        warn.push("no layout named Title Slide: the title slide takes the first of type title, else the first layout".into());
    }
    if n_masters > 1 {
        warn.push(format!(
            "{n_masters} slide masters: the deck uses the content layout's; one is clearer"
        ));
    }
    if !slides.is_empty() {
        warn.push(format!(
            "{} sample slide{} (dropped in each deck)",
            slides.len(),
            if slides.len() == 1 { "" } else { "s" }
        ));
    }
    if warn.is_empty() {
        out.push_str("\nno warnings\n");
    } else {
        out.push_str("\nwarnings:\n");
        for w in warn {
            out.push_str(&format!("  - {w}\n"));
        }
    }
    Ok(out)
}

/// The shapes a layout draws itself (not placeholders, groups counted once).
fn drawn_count(xml: &str) -> usize {
    let tree = element_at(xml, "p:spTree", 0).map_or("", |(a, b)| &xml[a..b]);
    let groups = elements(tree, "p:grpSp").count();
    let tree = retain(tree, "p:grpSp", |_| false);
    groups
        + elements(&tree, "p:sp")
            .filter(|sp| start_tag(sp, "p:ph").is_none())
            .count()
        + elements(&tree, "p:pic").count()
}

/// A deck showing each of a template's layouts once (#1530, `dashboard
/// template check --pdf`): its title slide, then a slide per layout titled
/// with its name.
pub fn layout_sheet(template: &[u8]) -> Result<crate::report_pdf::Doc, String> {
    use crate::report_pdf::{Block, Doc};
    let t = Template::read(template)?;
    let mut blocks = Vec::new();
    for l in t.layouts.iter().filter(|l| l.file != t.title_layout) {
        // sample text in the places the layout has: a subtitle in its
        // subtitle placeholder, else the text in its body
        let phs = ph_details(&l.xml);
        let has_sub = phs.iter().any(|p| p.kind.as_deref() == Some("subTitle"));
        blocks.push(Block::Slide {
            layout: Some(l.name.trim().to_string()),
            subtitle: has_sub.then(|| "Subtitle".into()),
            picture: None,
            background: None,
            position: None,
        });
        blocks.push(Block::Part(l.name.trim().to_string()));
        if !phs.iter().any(|p| p.kind.as_deref() == Some("pic")) || has_sub {
            blocks.push(Block::Prose(
                None,
                crate::report_pdf::html_nodes("<p>Text in the content area.</p>"),
            ));
        }
    }
    Ok(Doc {
        title: "Title Slide".into(),
        description: Some("Subtitle".into()),
        date: Some("Date".into()),
        slides: true,
        lang: "en".into(),
        blocks,
        template: Some(template.to_vec()),
        ..Default::default()
    })
}

/// A relationship's target as a part name: `../media/image1.png` from
/// `ppt/slideLayouts` is `ppt/media/image1.png`.
pub(crate) fn resolve_part(dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The files of a zip (stored or deflated), from its central directory.
/// At most 2,000 files and 100 MB unpacked: a template, not an archive.
#[doc(hidden)]
pub fn unzip(b: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    use std::io::Read;
    const MAX: usize = 100 << 20;
    let u16_at = |k: usize| -> Result<usize, String> {
        b.get(k..k + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
            .ok_or_else(|| "not a zip file".to_string())
    };
    let u32_at = |k: usize| -> Result<usize, String> {
        b.get(k..k + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
            .ok_or_else(|| "not a zip file".to_string())
    };
    // the end of central directory record, searched back over a comment
    let eocd = (0..=b.len().saturating_sub(22))
        .rev()
        .take(22 + 65_535)
        .find(|&i| b[i..i + 4] == 0x0605_4b50u32.to_le_bytes())
        .ok_or("not a zip file (a .potx or .pptx is one)")?;
    let count = u16_at(eocd + 10)?;
    let mut at = u32_at(eocd + 16)?;
    if count > 2000 {
        return Err("too many files for a template".into());
    }
    let mut out = Vec::with_capacity(count);
    let mut total = 0usize;
    for _ in 0..count {
        if u32_at(at)? != 0x0201_4b50 {
            return Err("a broken zip directory".into());
        }
        let (method, packed, size) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
        let (n, extra, comment) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let local = u32_at(at + 42)?;
        let name = b
            .get(at + 46..at + 46 + n)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .ok_or("a broken zip directory")?;
        at += 46 + n + extra + comment;
        if name.ends_with('/') {
            continue;
        }
        if u32_at(local)? != 0x0403_4b50 {
            return Err(format!("{name}: a broken zip entry"));
        }
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let raw = b
            .get(start..start + packed)
            .ok_or_else(|| format!("{name}: cut short"))?;
        total += size;
        if total > MAX {
            return Err("too large for a template (over 100 MB unpacked)".into());
        }
        let data = match method {
            0 => raw.to_vec(),
            8 => {
                let mut d = Vec::with_capacity(size.min(MAX));
                flate2::read::DeflateDecoder::new(raw)
                    .take((MAX - total + size) as u64 + 1)
                    .read_to_end(&mut d)
                    .map_err(|e| format!("{name}: {e}"))?;
                if d.len() != size {
                    return Err(format!("{name}: its size is wrong"));
                }
                d
            }
            m => return Err(format!("{name}: compression method {m} is not read")),
        };
        out.push((name, data));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::TableText;
    use crate::report_pdf::html_nodes;

    #[test]
    fn writes_a_powerpoint_deck() {
        let chart = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"300\"><rect width=\"100\" height=\"50\" fill=\"#123456\"/></svg>";
        let rows: Vec<Vec<String>> = (0..40)
            .map(|i| vec![format!("r{i}"), format!("{i}")])
            .collect();
        let doc = Doc {
            title: "Churn <review>".into(),
            author: Some("Ana".into()),
            slides: true,
            look: Look {
                accent: "C2410C".into(),
                font: "Hanken Grotesk".into(),
                ..Default::default()
            },
            blocks: vec![
                Block::Part("Findings".into()),
                Block::Section("Detail".into()),
                Block::Prose(
                    None,
                    html_nodes(
                        "<p>Calls <strong>help</strong>.</p><ul><li>one</li><li>two</li></ul>",
                    ),
                ),
                Block::Figure {
                    svg: chart.into(),
                    caption: html_nodes("<p><strong>Figure 1.</strong> Cap</p>"),
                    name: None,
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
                    name: None,
                },
                Block::Callout {
                    kind: "warning".into(),
                    title: Some("Mind".into()),
                    nodes: html_nodes("<p>Careful.</p>"),
                },
            ],
            ..Default::default()
        };
        let b = pptx(&doc).expect("a deck");
        assert_eq!(&b[..4], b"PK\x03\x04");
        let has = |s: &str| b.windows(s.len()).any(|w| w == s.as_bytes());
        for f in [
            "ppt/presentation.xml",
            "ppt/slides/slide1.xml",
            "ppt/slides/slide2.xml",
            "ppt/slides/slide4.xml",
            "ppt/media/anofox-image1.png",
            "ppt/theme/theme1.xml",
        ] {
            assert!(has(f), "{f}");
        }
        // title slide + Findings (with Detail and the figure) + Numbers and
        // its long table continued + the callout
        assert!(!has("ppt/slides/slide7.xml"));
    }

    fn sample_doc() -> Doc {
        let chart = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"900\" height=\"300\"><rect width=\"100\" height=\"50\" fill=\"#123456\"/></svg>";
        Doc {
            title: "Churn review".into(),
            description: Some("Q3".into()),
            author: Some("Ana".into()),
            date: Some("2026-12-07".into()),
            slides: true,
            blocks: vec![
                Block::Part("Findings".into()),
                Block::Prose(None, html_nodes("<p>Calls <strong>help</strong>.</p>")),
                Block::Figure {
                    svg: chart.into(),
                    caption: html_nodes("<p>Cap</p>"),
                    name: None,
                    kpi: false,
                },
            ],
            ..Default::default()
        }
    }

    /// #1597: a deck in the built-in look as the template of the next keeps
    /// that look, in its own colours; with a logo on its master it is a
    /// template like any other.
    #[test]
    fn the_built_in_look_comes_back() {
        let mut doc = sample_doc();
        doc.look.accent = "AA3377".into();
        doc.look.font = "Georgia".into();
        let one = pptx(&doc).unwrap();
        let l = our_look(&one).expect("our look");
        assert_eq!((l.accent.as_str(), l.font.as_str()), ("AA3377", "Georgia"));
        doc.look = Look::default();
        let two = pptx_with(&doc, Some(&one)).unwrap();
        let slides = |b: &[u8]| -> Vec<(String, Vec<u8>)> {
            unzip(b)
                .unwrap()
                .into_iter()
                .filter(|p| p.0.starts_with("ppt/slides/") || p.0.starts_with("ppt/theme/"))
                .collect()
        };
        assert!(slides(&one) == slides(&two), "the same slides");
        let with = |part: &str, a: &str, b: &str| {
            let mut parts = unzip(&one).unwrap();
            let p = parts.iter_mut().find(|p| p.0 == part).unwrap();
            let x = String::from_utf8(p.1.clone()).unwrap();
            assert!(x.contains(a));
            p.1 = x.replacen(a, b, 1).into_bytes();
            zip(&parts).unwrap()
        };
        let master = "ppt/slideMasters/slideMaster1.xml";
        // (the first placeholder's place, not the slide's group's)
        let moved = start_tag(&content_phs(), "a:off").unwrap().to_string();
        assert!(!moved.contains("x=\"0\""), "{moved}");
        for other in [
            with(master, "</p:spTree>", "<p:pic></p:pic></p:spTree>"),
            with(master, &moved, &moved.replace("x=\"", "x=\"9")),
            with("ppt/presentation.xml", "<p:sldSz cx=\"", "<p:sldSz cx=\"9"),
            include_bytes!("../tests/fixtures/report/brand.potx").to_vec(),
        ] {
            assert!(our_look(&other).is_none());
        }
    }

    /// #1597: a deck of ours as the template of the next (as `import` sets
    /// it up): no two parts of one name, and the old slides' pictures gone.
    #[test]
    fn a_deck_of_ours_is_a_template() {
        let mut deck = include_bytes!("../tests/fixtures/report/brand.potx").to_vec();
        let mut count = Vec::new();
        for _ in 0..3 {
            deck = pptx_with(&sample_doc(), Some(&deck)).expect("a deck");
            let mut names: Vec<String> = unzip(&deck)
                .expect("a zip")
                .into_iter()
                .map(|f| f.0)
                .collect();
            count.push(names.len());
            names.sort();
            let all = names.len();
            names.dedup();
            assert_eq!(all, names.len(), "two parts of one name");
        }
        assert_eq!(count[1], count[2], "it does not grow: {count:?}");
    }

    #[test]
    fn builds_on_a_company_template() {
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        let b = pptx_with(&sample_doc(), Some(tpl)).expect("a deck");
        let files = unzip(&b).expect("a zip");
        let get = |n: &str| {
            files
                .iter()
                .find(|(f, _)| f == n)
                .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
                .unwrap_or_else(|| panic!("{n}"))
        };
        let names: Vec<&str> = files.iter().map(|(f, _)| f.as_str()).collect();
        // the template's masters, layouts and theme come along …
        for n in [
            "ppt/slideMasters/slideMaster1.xml",
            "ppt/slideLayouts/slideLayout11.xml",
            "ppt/media/anofox-image1.png",
        ] {
            assert!(names.contains(&n), "{n}");
        }
        assert!(get("ppt/theme/theme1.xml").contains("Georgia"));
        // … its sample slide does not: a title slide and one for the part
        assert!(
            names.contains(&"ppt/slides/slide2.xml") && !names.contains(&"ppt/slides/slide3.xml")
        );
        assert!(
            !b.windows(6).any(|w| w == b"remove"),
            "the sample slide is gone"
        );
        let ct = get("[Content_Types].xml");
        assert!(
            ct.contains("presentationml.presentation.main+xml") && !ct.contains("template.main")
        );
        assert!(ct.contains("Extension=\"png\""));
        let pres = get("ppt/presentation.xml");
        assert!(pres.contains("<p:sldIdLst><p:sldId id=\"256\" r:id=\"rIdAnofoxS1\"/><p:sldId id=\"257\" r:id=\"rIdAnofoxS2\"/></p:sldIdLst><p:sldSz"));
        assert!(pres.contains("cx=\"9144000\""), "the template's 4:3 size");
        let prels = get("ppt/_rels/presentation.xml.rels");
        assert_eq!(prels.matches("/slide\"").count(), 2, "{prels}");
        // the title slide on Title Slide, its placeholders filled
        assert!(get("ppt/slides/_rels/slide1.xml.rels").contains("slideLayout1.xml"));
        let s1 = get("ppt/slides/slide1.xml");
        assert!(s1.contains("<p:ph type=\"ctrTitle\"/>") && s1.contains("Churn review"));
        assert!(s1.contains("<p:ph type=\"subTitle\" idx=\"1\"/>") && s1.contains(">Ana<"));
        // #1521: the date in the layout's date placeholder, not the subtitle
        assert!(s1.contains("<p:ph type=\"dt\" idx=\"10\"/>") && s1.contains(">2026-12-07<"));
        assert!(!s1.contains("Ana · "));
        // the part on Title Only, the blocks in the content area in theme colours
        assert!(get("ppt/slides/_rels/slide2.xml.rels").contains("slideLayout6.xml"));
        let s2 = get("ppt/slides/slide2.xml");
        assert!(s2.contains("<p:ph type=\"title\"/>") && s2.contains("Findings"));
        assert!(s2.contains("<a:schemeClr val=\"tx1\">") && s2.contains("+mn-lt"));
        assert!(!s2.contains("srgbClr"), "no fixed colours on a template");
        let shapes = s2.split("</p:grpSpPr>").nth(1).unwrap();
        for off in shapes.split("<a:off x=\"").skip(1) {
            let x: i64 = off.split('"').next().unwrap().parse().unwrap();
            assert!(
                (457_200..9_144_000).contains(&x),
                "inside the body's left edge: {x}"
            );
        }
        assert!(get("docProps/core.xml").contains("Churn review"));
    }

    /// #1618: a table from SQL whose cells wrap is as tall as its rows need,
    /// so the text after it starts below it.
    #[test]
    fn a_sql_table_with_wrapped_cells_stays_above_the_text() {
        let long = "No growth or lengthening delays that call for more staff, so nothing changes; \
                    we look again when the numbers for the next quarter are in";
        let doc = Doc {
            title: "Deck".into(),
            slides: true,
            blocks: vec![
                Block::Part("Options".into()),
                Block::Table {
                    text: TableText {
                        heads: vec!["Option".into(), "Cost".into(), "Why".into()],
                        numeric: vec![false, true, false],
                        rows: vec![vec!["Hire".into(), "90".into(), long.into()]; 3],
                        totals: None,
                    },
                    name: None,
                },
                Block::Prose(None, html_nodes("<p>After the table.</p>")),
            ],
            ..Default::default()
        };
        let files = unzip(&pptx(&doc).expect("a deck")).expect("a zip");
        let s2 = files
            .iter()
            .find(|(f, _)| f == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap();
        let num = |s: &str, key: &str| -> f64 {
            let at = s.find(key).expect(key) + key.len();
            s[at..].split('"').next().unwrap().parse().unwrap()
        };
        let cols: Vec<f64> = s2
            .split("<a:gridCol ")
            .skip(1)
            .map(|c| num(c, "w=\""))
            .collect();
        assert!(cols[2] > 2.0 * cols[1], "widths by content: {cols:?}");
        let rows: Vec<f64> = s2.split("<a:tr ").skip(1).map(|c| num(c, "h=\"")).collect();
        // two lines of 13 pt at least
        assert!(rows[1] > 2.0 * 13.0 * 1.2 * 12700.0, "{rows:?}");
        let (frame, after) = s2.split_once("</p:graphicFrame>").unwrap();
        let frame = &frame[frame.rfind("<p:graphicFrame>").unwrap()..];
        let bottom = num(frame, " y=\"") + rows.iter().sum::<f64>();
        let text = &after[..after.find("After the table.").unwrap()];
        let text = &text[text.rfind("<p:sp>").unwrap()..];
        assert!(num(text, " y=\"") >= bottom, "{bottom} {text}");
    }

    /// #1521: `{layout="…" subtitle="…"}` puts a heading's slide on that
    /// template layout with its placeholders filled; a layout the template
    /// lacks is a layout warning, and without a template the subtitle is a
    /// line under the title.
    /// A Markdown table on a slide is a native table (header filled in the
    /// accent colour, bold cells kept); `###` and `####` are a block heading
    /// in the title font and a label in capitals; a note's bar is the accent;
    /// a layout with a slide-number placeholder numbers its slides.
    #[test]
    fn tables_headings_labels_and_page_numbers() {
        let doc = Doc {
            title: "Deck".into(),
            slides: true,
            blocks: vec![
                Block::Part("Options".into()),
                Block::Prose(
                    None,
                    html_nodes("<h3>Option one</h3><h4>Strength</h4><p>Runs.</p><table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td><strong>x</strong></td><td>y</td></tr></tbody></table>"),
                ),
                Block::Callout {
                    kind: "note".into(),
                    title: Some("What it means".into()),
                    nodes: html_nodes("<p>Test it.</p>"),
                },
            ],
            ..Default::default()
        };
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        let b = pptx_with(&doc, Some(tpl)).expect("a deck");
        let files = unzip(&b).expect("a zip");
        let s2 = files
            .iter()
            .find(|(f, _)| f == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap();
        assert!(
            s2.contains("<a:tbl>") && s2.contains(">A<") && s2.contains(">y<"),
            "{s2}"
        );
        assert!(
            s2.contains("<a:schemeClr val=\"accent1\"></a:schemeClr></a:solidFill></a:tcPr>"),
            "{s2}"
        );
        assert!(s2.contains("b=\"1\" i=\"0\" dirty=\"0\"><a:solidFill><a:schemeClr val=\"tx1\"></a:schemeClr></a:solidFill><a:latin typeface=\"+mn-lt\"/></a:rPr><a:t>x<"), "{s2}");
        assert!(
            s2.contains("typeface=\"+mj-lt\"/></a:rPr><a:t>Option one<"),
            "{s2}"
        );
        assert!(
            s2.contains("<a:t>Strength<")
                && s2.contains("<a:t>What it means<")
                && s2.matches(" cap=\"all\"").count() == 2,
            "{s2}"
        );
        assert!(
            s2.contains("type=\"slidenum\"><a:rPr lang=\"en-US\"/><a:t>2<"),
            "{s2}"
        );
        assert!(!s2.contains("1D4ED8"), "the note's bar is the accent: {s2}");
    }

    /// Embedded fonts: the list after the notes size and the flag PowerPoint
    /// needs; a list the template has takes ours too.
    #[test]
    fn embedded_fonts_in_the_presentation() {
        let list =
            "<p:embeddedFont><p:font typeface=\"Lato\"/><p:regular r:id=\"rF\"/></p:embeddedFont>";
        let p = with_embedded_fonts(
            "<p:presentation xmlns:p=\"x\"><p:sldSz cx=\"1\" cy=\"1\"/><p:notesSz cx=\"1\" cy=\"1\"/><p:defaultTextStyle/></p:presentation>",
            list,
        );
        assert!(
            p.starts_with("<p:presentation embedTrueTypeFonts=\"1\" "),
            "{p}"
        );
        assert!(p.contains(&format!("<p:notesSz cx=\"1\" cy=\"1\"/><p:embeddedFontLst>{list}</p:embeddedFontLst><p:defaultTextStyle/>")), "{p}");
        let q = with_embedded_fonts("<p:presentation embedTrueTypeFonts=\"1\" x=\"\"><p:embeddedFontLst></p:embeddedFontLst></p:presentation>", list);
        assert_eq!(q.matches("<p:embeddedFontLst>").count(), 1);
        assert!(q.contains(list));
    }

    #[test]
    fn a_slide_on_a_named_layout() {
        let mut doc = sample_doc();
        doc.blocks.splice(
            0..0,
            [
                Block::Slide {
                    layout: Some("section header".into()),
                    subtitle: Some("Why & how".into()),
                    picture: None,
                    background: None,
                    position: None,
                },
                Block::Part("Intro".into()),
            ],
        );
        doc.blocks.push(Block::Slide {
            layout: Some("Closing".into()),
            subtitle: None,
            picture: None,
            background: None,
            position: None,
        });
        doc.blocks.push(Block::Part("Thanks".into()));
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        let b = pptx_with(&doc, Some(tpl)).expect("a deck");
        let files = unzip(&b).expect("a zip");
        let get = |n: &str| {
            files
                .iter()
                .find(|(f, _)| f == n)
                .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
                .unwrap_or_else(|| panic!("{n}"))
        };
        // Intro on Section Header (matched without case), its subtitle in
        // the body placeholder
        assert!(get("ppt/slides/_rels/slide2.xml.rels").contains("slideLayout3.xml"));
        let s2 = get("ppt/slides/slide2.xml");
        assert!(s2.contains("<p:ph type=\"title\"/>") && s2.contains(">Intro<"));
        assert!(s2.contains("<p:ph type=\"body\" idx=\"1\"/>") && s2.contains(">Why &amp; how<"));
        // Findings on the content layout as before; Thanks there too, warned
        assert!(get("ppt/slides/_rels/slide3.xml.rels").contains("slideLayout6.xml"));
        assert!(get("ppt/slides/_rels/slide4.xml.rels").contains("slideLayout6.xml"));
        let lay = pptx_layout(&doc, Some(tpl)).unwrap();
        let w: Vec<_> = lay
            .warnings
            .iter()
            .filter(|w| w.code == "slide/layout")
            .collect();
        assert_eq!(w.len(), 1, "{:?}", lay.warnings);
        assert_eq!(w[0].page, 4);
        assert!(w[0].message.contains("“Closing”") && w[0].message.contains("Section Header"));
        // built in: the subtitle under the title
        let b = pptx(&doc).expect("a deck");
        let files = unzip(&b).expect("a zip");
        let s2 = files
            .iter()
            .find(|(f, _)| f == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap();
        assert!(s2.contains(">Intro<") && s2.contains(">Why &amp; how<"));
    }

    /// #1522: a heading's `picture=` fills its layout's picture placeholder
    /// (cropped to fill it), `background-image=` lies behind the slide, and
    /// a paragraph of pictures in the text is placed as a chart is — JPEG
    /// kept as JPEG.
    #[test]
    fn pictures_on_slides() {
        // a 4 × 2 px PNG and a 3 × 3 px JPEG header (sizes only)
        let png = {
            let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            b.extend(4u32.to_be_bytes());
            b.extend(2u32.to_be_bytes());
            b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
            b
        };
        let jpeg: Vec<u8> = vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0, 3, 0, 3, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1,
            0xFF, 0xD9,
        ];
        let uri = |mime: &str, b: &[u8]| crate::host::app_brand::data_uri(mime, b);
        assert!(pic_of(&uri("image/png", &png)).is_some_and(|p| (p.w, p.h) == (4.0, 2.0)));
        let j = pic_of(&uri("image/jpeg", &jpeg)).expect("a jpeg");
        assert_eq!((j.ext, j.w, j.h), ("jpeg", 3.0, 3.0));
        assert!(pic_of(&uri("image/webp", &png)).is_none());
        assert_eq!(
            cover_crop(4.0, 2.0, 1.0, 1.0),
            "<a:srcRect l=\"25000\" r=\"25000\"/>"
        );
        assert_eq!(
            cover_crop(1.0, 2.0, 1.0, 1.0),
            "<a:srcRect t=\"25000\" b=\"25000\"/>"
        );
        assert_eq!(cover_crop(2.0, 1.0, 4.0, 2.0), "");

        let mut doc = sample_doc();
        doc.blocks = vec![
            Block::Slide {
                layout: Some("Picture with Caption".into()),
                subtitle: None,
                picture: Some(uri("image/jpeg", &jpeg)),
                background: None,
                position: None,
            },
            Block::Part("Hall".into()),
            Block::Slide {
                layout: None,
                subtitle: None,
                picture: None,
                background: Some(uri("image/png", &png)),
                position: None,
            },
            Block::Part("Team".into()),
            Block::Prose(
                None,
                html_nodes(&format!(
                    "<p>Before.</p><p><img src=\"{}\" alt=\"The team\"></p>",
                    uri("image/png", &png)
                )),
            ),
        ];
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        let b = pptx_with(&doc, Some(tpl)).expect("a deck");
        let files = unzip(&b).expect("a zip");
        let get = |n: &str| {
            files
                .iter()
                .find(|(f, _)| f == n)
                .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
                .unwrap_or_else(|| panic!("{n}"))
        };
        let names: Vec<&str> = files.iter().map(|(f, _)| f.as_str()).collect();
        assert!(
            get("[Content_Types].xml").contains("Extension=\"jpeg\" ContentType=\"image/jpeg\"")
        );
        // the picture in Picture with Caption's placeholder (idx 1), cropped
        assert!(get("ppt/slides/_rels/slide2.xml.rels").contains("slideLayout9.xml"));
        let s2 = get("ppt/slides/slide2.xml");
        assert!(s2.contains("<p:ph type=\"pic\" idx=\"1\"/>"), "{s2}");
        assert!(
            s2.find("type=\"pic\"") < s2.find("type=\"title\""),
            "the picture behind the text"
        );
        assert!(
            s2.contains("<a:srcRect"),
            "a square picture in a wide frame is cropped"
        );
        assert!(names
            .iter()
            .any(|n| n.starts_with("ppt/media/anofox-image") && n.ends_with(".jpeg")));
        // Team: the background first, covering the slide; the text's picture
        // after its paragraph, with its alt text
        let s3 = get("ppt/slides/slide3.xml");
        let tree = s3.split("</p:grpSpPr>").nth(1).unwrap();
        assert!(
            tree.starts_with("<p:pic>")
                && tree.contains("<a:off x=\"0\" y=\"0\"/><a:ext cx=\"9144000\" cy=\"6858000\"/>"),
            "{tree}"
        );
        assert!(s3.contains("Before.") && s3.contains("descr=\"The team\""));
        assert!(s3.find("Before.") < s3.find("descr=\"The team\""));
        assert!(!names.contains(&"ppt/slides/slide4.xml"));
    }

    /// #1523: cards are groups (box, badge, title, rule, text, picture),
    /// eight of them wrap into two rows of four; a bold-led numbered list
    /// is an agenda.
    #[test]
    fn cards_and_agendas() {
        let card = |n: usize| crate::shapes::Shape {
            id: format!("c{n}"),
            card: true,
            kind: "round".into(),
            number: Some(format!("0{n}")),
            text: "### Title\nSome text.".into(),
            ..Default::default()
        };
        let sh = crate::shapes::Shapes {
            shapes: (1..=8).map(card).collect(),
            arrows: vec![],
        };
        let placed = sh.placed(0.05, 0.2, 0.9);
        assert_eq!(placed[0].2, placed[3].2, "four in the first row");
        assert!(
            placed[4].2 > placed[0].2 + placed[0].4,
            "the fifth starts the second row"
        );
        assert!((placed[4].1 - placed[0].1).abs() < 1e-9);
        let mut d = Deck::new(template_look(), None);
        d.new_slide("Cards");
        d.shapes(&crate::shapes::Shapes {
            shapes: vec![card(1)],
            arrows: vec![],
        });
        let x = &d.slides[0].shapes;
        assert_eq!(x.matches("<p:grpSp>").count(), 1, "{x}");
        assert!(x.contains("prst=\"ellipse\"") && x.contains(">01<"));
        assert!(x.contains(">Title<") && x.contains(">Some text.<"));
        assert!(x.contains("name=\"Rule "));
        let items = numbered_items(&html_nodes("<ol><li><strong>Intro</strong> What to expect</li><li><strong>Two</strong></li></ol>")[0]).unwrap();
        assert_eq!(
            items,
            [
                ("Intro".to_string(), "What to expect".to_string()),
                ("Two".to_string(), String::new())
            ]
        );
        assert!(numbered_items(&html_nodes("<ol><li>plain</li></ol>")[0]).is_none());
    }

    /// #1529: a title too long for its placeholder is written shrunk
    /// (fontScale, sizes from the master when the layout has none) and
    /// reported; a card's long text is set smaller and reported.
    #[test]
    fn text_shrinks_to_fit() {
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        let long = "A title that goes on and on about everything the slide holds and then some more words to say";
        let mut doc = sample_doc();
        doc.blocks = vec![Block::Part("Short".into()), Block::Part(long.into())];
        let b = pptx_with(&doc, Some(tpl)).unwrap();
        let files = unzip(&b).unwrap();
        let slide = |n: usize| {
            files
                .iter()
                .find(|(f, _)| *f == format!("ppt/slides/slide{n}.xml"))
                .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
                .unwrap()
        };
        assert!(!slide(2).contains("fontScale"));
        assert!(
            slide(3).contains("<a:normAutofit fontScale=\""),
            "{}",
            slide(3)
        );
        let w = pptx_layout(&doc, Some(tpl)).unwrap().warnings;
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!((w[0].code.as_str(), w[0].page), ("text/shrunk", 3));
        assert!(w[0].message.starts_with("the title is set at"));
        // a card with too much text
        let mut d = Deck::new(template_look(), None);
        d.new_slide("Cards");
        d.shapes(&crate::shapes::Shapes {
            shapes: vec![crate::shapes::Shape {
                id: "c".into(),
                card: true,
                kind: "round".into(),
                h: Some(0.3),
                text: format!("### T\n{}", "word ".repeat(3000)),
                ..Default::default()
            }],
            arrows: vec![],
        });
        assert!(
            d.fitted.iter().any(|f| f.1 == "card #c's text" && f.3),
            "{:?}",
            d.fitted
        );
    }

    /// #1530: `template check` lists the layouts and what the deck uses;
    /// the layout sheet has a slide per layout.
    #[test]
    fn template_check_lists_layouts() {
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        let t = template_check(tpl).unwrap();
        assert!(
            t.starts_with("slide 10.00 × 7.50 in, 1 master, 11 layouts, 1 sample slide\n"),
            "{t}"
        );
        assert!(
            t.contains("title slide: Title Slide   other slides: Title Only"),
            "{t}"
        );
        assert!(t.contains("  Section Header "), "{t}");
        assert!(t.contains("1 sample slide (dropped in each deck)"), "{t}");
        assert!(!t.contains("look exported"), "{t}");
        let doc = layout_sheet(tpl).unwrap();
        let parts = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Part(_)))
            .count();
        assert_eq!(parts, 10, "every layout but the title slide's");
        assert_eq!(crate::report_pdf::svg_pages(&doc).unwrap().svgs.len(), 11);
    }

    /// #1522: `picture-position=` keeps that side of a cropped picture.
    #[test]
    fn picture_position_crops() {
        assert_eq!(position_of(Some("left")), (0.0, 0.5));
        assert_eq!(position_of(Some("Bottom right")), (1.0, 1.0));
        assert_eq!(position_of(None), (0.5, 0.5));
        // a 4:2 picture in a square: half its width goes
        assert_eq!(
            cover_crop_at(4.0, 2.0, 1.0, 1.0, (0.0, 0.5)),
            "<a:srcRect l=\"0\" r=\"50000\"/>"
        );
        assert_eq!(
            cover_crop_at(4.0, 2.0, 1.0, 1.0, (1.0, 0.5)),
            "<a:srcRect l=\"50000\" r=\"0\"/>"
        );
        assert_eq!(
            cover_crop_at(1.0, 2.0, 1.0, 1.0, (0.5, 0.0)),
            "<a:srcRect t=\"0\" b=\"50000\"/>"
        );
        // the PDF slides typeset it
        let png = crate::host::app_brand::data_uri(
            "image/png",
            &resvg::tiny_skia::Pixmap::new(400, 100)
                .unwrap()
                .encode_png()
                .unwrap(),
        );
        let doc = crate::report_pdf::Doc {
            title: "T".into(),
            slides: true,
            lang: "en".into(),
            template: Some(include_bytes!("../tests/fixtures/report/brand.potx").to_vec()),
            blocks: vec![
                Block::Slide {
                    layout: Some("Picture with Caption".into()),
                    subtitle: None,
                    picture: Some(png.clone()),
                    background: Some(png),
                    position: Some("left".into()),
                },
                Block::Part("P".into()),
            ],
            ..Default::default()
        };
        assert!(crate::report_pdf::svg_pages(&doc).is_ok());
        let b = pptx_with(
            &doc,
            Some(include_bytes!("../tests/fixtures/report/brand.potx")),
        )
        .unwrap();
        let s2 = unzip(&b)
            .unwrap()
            .into_iter()
            .find(|(n, _)| n == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(&d).into_owned())
            .unwrap();
        assert!(s2.contains("<a:srcRect l=\"0\""), "{s2}");
    }

    /// #1523: a card's title in its own colour (`title-color=`).
    #[test]
    fn card_title_colour() {
        let mut warnings = Vec::new();
        let a = crate::shapes::attrs("{.card title-color=E21A21}");
        let sh = crate::shapes::shape_of(&a, "### BOSCH\nText", 1, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(sh.title_color.as_deref(), Some("E21A21"));
        let back = crate::shapes::Shapes::from_json(
            &crate::shapes::Shapes {
                shapes: vec![sh.clone()],
                arrows: vec![],
            }
            .json(),
        );
        assert_eq!(back.shapes[0].title_color.as_deref(), Some("E21A21"));
        let mut d = Deck::new(template_look(), None);
        d.new_slide("Cards");
        d.shapes(&crate::shapes::Shapes {
            shapes: vec![sh],
            arrows: vec![],
        });
        let x = &d.slides[0].shapes;
        let title = &x[x.find(">BOSCH<").unwrap().saturating_sub(300)..x.find(">BOSCH<").unwrap()];
        assert!(title.contains("E21A21"), "{title}");
    }

    /// #1521: a section header's number placeholder — named so, or in large
    /// type — takes "01", "02", … counted per layout.
    #[test]
    fn section_numbers_count_per_layout() {
        let sp = |name: &str, ph: &str, sz: u32| {
            format!("<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"{name}\"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:txBody><a:bodyPr/><a:lstStyle><a:lvl1pPr><a:defRPr sz=\"{sz}\"/></a:lvl1pPr></a:lstStyle></p:txBody></p:sp>")
        };
        let xml = [
            sp("Title", "<p:ph type=\"title\"/>", 9900),
            sp("Big", "<p:ph idx=\"14\"/>", 8000),
            sp("Nummer 2", "<p:ph type=\"body\" idx=\"15\"/>", 1200),
            sp("Text", "<p:ph type=\"body\" idx=\"1\"/>", 2100),
            sp("Slide Number", "<p:ph type=\"sldNum\" idx=\"12\"/>", 900),
        ]
        .concat();
        let n: Vec<(Option<String>, String, bool)> = ph_details(&xml)
            .into_iter()
            .map(|p| (p.kind, p.idx, p.number))
            .collect();
        assert_eq!(
            n,
            [
                (Some("title".into()), "0".into(), false),
                (None, "14".into(), true),
                (Some("body".into()), "15".into(), true),
                (Some("body".into()), "1".into(), false),
                (Some("sldNum".into()), "12".into(), false),
            ]
        );
        // on a deck: two parts on a layout with a number placeholder
        let mut t = Template::read(include_bytes!("../tests/fixtures/report/brand.potx")).unwrap();
        assert_eq!(t.layouts[2].name, "Section Header");
        let number = format!("{}</p:spTree>", sp("Number", "<p:ph idx=\"14\"/>", 6000));
        t.layouts[2].xml = t.layouts[2].xml.replacen("</p:spTree>", &number, 1);
        let mut d = Deck::new(template_look(), Some(t));
        for part in ["A", "B"] {
            d.next_slide = Some(NextSlide {
                layout: Some("Section Header".into()),
                ..Default::default()
            });
            d.heading(part, true);
        }
        let s: Vec<&str> = d.slides.iter().map(|s| s.shapes.as_str()).collect();
        assert!(
            s[0].contains("<p:ph idx=\"14\"/>") && s[0].contains(">01<"),
            "{}",
            s[0]
        );
        assert!(s[1].contains(">02<"), "{}", s[1]);
    }

    /// P3: speaker notes become notes pages — on our notes master, or the
    /// template's when it has one.
    #[test]
    fn speaker_notes_become_notes_pages() {
        let mut doc = sample_doc();
        doc.blocks
            .insert(0, Block::SpeakerNotes("Hello <all>".into()));
        doc.blocks
            .push(Block::SpeakerNotes("Point one.\n\nPoint two.".into()));
        let tpl = include_bytes!("../tests/fixtures/report/brand.potx");
        for template in [None, Some(&tpl[..])] {
            let b = pptx_with(&doc, template).expect("a deck");
            let files = unzip(&b).expect("a zip");
            let get = |n: &str| {
                files
                    .iter()
                    .find(|(f, _)| f == n)
                    .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
                    .unwrap_or_else(|| panic!("{n}"))
            };
            let n1 = get("ppt/notesSlides/notesSlide1.xml");
            assert!(n1.contains("<a:t>Hello &lt;all&gt;</a:t>"), "{n1}");
            let n2 = get("ppt/notesSlides/notesSlide2.xml");
            assert!(n2.contains("<a:t>Point one.</a:t></a:r></a:p><a:p><a:endParaRPr lang=\"en-US\"/></a:p><a:p><a:r><a:rPr lang=\"en-US\" dirty=\"0\"/><a:t>Point two.</a:t>"));
            assert!(n2.contains("type=\"body\" idx=\"3\""));
            assert!(
                get("ppt/slides/_rels/slide2.xml.rels").contains("../notesSlides/notesSlide2.xml")
            );
            assert!(get("ppt/notesSlides/_rels/notesSlide2.xml.rels")
                .contains("../notesMasters/anofox-notesMaster.xml"));
            assert!(get("ppt/notesMasters/anofox-notesMaster.xml").contains("type=\"sldImg\""));
            let ct = get("[Content_Types].xml");
            assert!(
                ct.contains("/ppt/notesSlides/notesSlide2.xml") && ct.contains("notesMaster+xml")
            );
            assert_eq!(ct.matches("notesMaster+xml").count(), 1);
            let pres = get("ppt/presentation.xml");
            assert!(pres.contains("</p:sldMasterIdLst><p:notesMasterIdLst><p:notesMasterId r:id=\"rIdAnofoxN\"/></p:notesMasterIdLst>"), "{pres}");
            assert!(get("ppt/_rels/presentation.xml.rels")
                .contains("notesMasters/anofox-notesMaster.xml"));
        }
        // without notes, no notes parts
        let b = pptx(&sample_doc()).unwrap();
        assert!(!b.windows(9).any(|w| w == b"notesMast"));
    }

    /// #1516: boxes are shapes with their text, arrows connectors glued to
    /// them; an unplaced row pushes the text after it down.
    #[test]
    /// #1523: an icon is a native shape (custom geometry, the icon's
    /// colour); a box with one is grouped with it, a card's sits in its
    /// group; an arrow still glues to the box
    fn icons_are_native_shapes() {
        let md = "::: {#a .box icon=show_chart}\nTrend\n:::\n::: {.card number=1 icon=savings icon-color=success}\n### Save\nMore.\n:::\n[]{.arrow from=a to=box2}\n";
        let c = crate::report::md_to_dashboard(md);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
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
        let files = unzip(&pptx(&doc).unwrap()).unwrap();
        let s2 = files
            .iter()
            .find(|(n, _)| n == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap();
        assert_eq!(s2.matches("<a:custGeom>").count(), 2, "{s2}");
        assert!(s2.contains("name=\"Icon show_chart") && s2.contains("name=\"Icon savings"));
        assert!(
            s2.contains("<a:moveTo><a:pt x=\"126\" y=\"740\"/></a:moveTo>"),
            "show_chart's path"
        );
        // the box and its icon in one group, the arrow from the box
        let g = s2.find("name=\"Box a\"").expect("a group for box a");
        let end = g + s2[g..].find("</p:grpSp>").unwrap();
        assert!(s2[g..end].contains("name=\"a\"") && s2[g..end].contains("Icon show_chart"));
        assert!(s2.contains("straightConnector1"));
    }

    /// #1568: built-in cards in a row are as tall as their text needs (not
    /// the whole slide), white on the slide's colour
    #[test]
    fn built_in_cards_fit_their_text() {
        let md = "::: {.card number=1}\n### One\nShort.\n:::\n::: {.card number=2}\n### Two\nShort too.\n:::\n";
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
            slides: true,
            blocks: vec![
                Block::Part("Cards".into()),
                Block::Prose(
                    None,
                    html_nodes(&crate::markdown_html::render(&fence, &mut o)),
                ),
            ],
            ..Default::default()
        };
        let files = unzip(&pptx(&doc).unwrap()).unwrap();
        let s2 = files
            .iter()
            .find(|(n, _)| n == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap();
        let g = s2.find("name=\"Card ").expect("a card group");
        let ext = start_tag(&s2[g..], "a:ext").unwrap();
        let cy: f64 = attr(ext, "cy").unwrap().parse().unwrap();
        assert!(cy / EMU < 2.5, "a card {:.2} in tall", cy / EMU);
        assert!(s2[g..].contains("<a:srgbClr val=\"FFFFFF\"/>"), "white");
    }

    #[test]
    fn boxes_and_arrows_are_native_shapes() {
        let md = "::: {#a .box}\nCall **us**\n:::\n::: {#b .box shape=ellipse fill=warning}\nFix\n:::\n::: {#c .box .absolute left=1in top=6in width=2in height=0.5in shape=diamond}\nC\n:::\n[2 h]{.arrow from=a to=b .dashed}\n[]{.arrow from=a to=c}\n";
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
            slides: true,
            blocks: vec![
                Block::Part("Flow".into()),
                Block::Prose(
                    None,
                    html_nodes(&crate::markdown_html::render(
                        &format!("Before.\n\n{fence}\n\nAfter."),
                        &mut o,
                    )),
                ),
            ],
            ..Default::default()
        };
        let files = unzip(&pptx(&doc).unwrap()).unwrap();
        let s2 = files
            .iter()
            .find(|(n, _)| n == "ppt/slides/slide2.xml")
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .unwrap();
        for want in [
            "name=\"a\"",
            "prst=\"ellipse\"",
            "prst=\"diamond\"",
            "<a:t>us</a:t>",
            "straightConnector1",
            "<a:prstDash val=\"dash\"/>",
            "<a:t>2 h</a:t>",
        ] {
            assert!(s2.contains(want), "{want}");
        }
        // glued: the first connector starts on a's right side, ends on b's left
        let id = |name: &str| {
            s2.split(&format!("name=\"{name}\""))
                .next()
                .unwrap()
                .rsplit("id=\"")
                .next()
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_string()
        };
        assert!(
            s2.contains(&format!(
                "<a:stCxn id=\"{}\" idx=\"3\"/><a:endCxn id=\"{}\" idx=\"2\"/>",
                id("a"),
                id("b")
            )),
            "{s2}"
        );
        // a filled box has no border; "After." comes under the row
        assert!(s2
            .split("name=\"b\"")
            .nth(1)
            .unwrap()
            .split("</p:spPr>")
            .next()
            .unwrap()
            .contains("<a:ln><a:noFill/></a:ln>"));
        let y = |text: &str| {
            let before = s2.split(&format!("<a:t>{text}</a:t>")).next().unwrap();
            let off = before.rsplit("<a:off ").next().unwrap();
            off.split("y=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .parse::<i64>()
                .unwrap()
        };
        assert!(
            y("After.") > y("us") + 914_400 / 2,
            "the text goes under the row"
        );
        assert_eq!(
            pptx_layout(&doc, None).unwrap().pages[1].items[2],
            "3 boxes, 2 arrows"
        );
    }

    /// #1507: the slides' layout — items, fill, a continued slide.
    #[test]
    fn layout_of_the_slides() {
        let mut doc = sample_doc();
        let rows: Vec<Vec<String>> = (0..30)
            .map(|i| vec![format!("r{i}"), format!("{i}")])
            .collect();
        doc.blocks.push(Block::Part("Numbers".into()));
        doc.blocks.push(Block::Table {
            text: TableText {
                heads: vec!["Row".into(), "N".into()],
                numeric: vec![false, true],
                rows,
                totals: None,
            },
            name: Some("tbl-n".into()),
        });
        let lay = pptx_layout(&doc, None).expect("a layout");
        let text = lay.text();
        assert!(text.starts_with("PowerPoint: 5 slides\n"), "{text}");
        assert_eq!(
            lay.pages[1].items,
            [
                "# Findings",
                "“Calls help.”",
                "figure",
                "smallest text 16 pt"
            ]
        );
        assert_eq!(
            lay.pages[3].items,
            [
                "# Numbers (cont.)",
                "table (tbl-n, 30 rows)",
                "smallest text 13 pt"
            ]
        );
        assert!(lay.pages.iter().all(|p| (0.0..=1.0).contains(&p.fill)));
        assert_eq!(lay.warnings.len(), 1, "{text}");
        assert_eq!(
            (lay.warnings[0].code.as_str(), lay.warnings[0].page),
            ("slide/continued", 3)
        );
        assert!(lay.warnings[0]
            .message
            .starts_with("“Numbers” doesn't fit on one slide: it continues over slides 3–5"));
    }

    #[test]
    fn the_content_area_comes_from_the_template() {
        let t = Template::read(include_bytes!("../tests/fixtures/report/brand.potx")).unwrap();
        // master body 0.5 in from the left, 1.75 in down, 6.69 in at the bottom
        assert_eq!(
            (t.title_layout.as_str(), t.content_layout.as_str()),
            ("slideLayout1.xml", "slideLayout6.xml")
        );
        assert!((t.frame.x - 0.5).abs() < 0.01 && (t.frame.top - 1.75).abs() < 0.01);
        assert!((t.frame.bottom - 6.6938).abs() < 0.01 && (t.frame.w - 10.0).abs() < 0.01);
    }

    #[test]
    fn a_broken_template_says_so() {
        for (b, want) in [
            (&b"not a zip"[..], "not a zip file"),
            (
                &crate::report_docx::zip(&[("a.txt".into(), b"x".to_vec())]).unwrap()[..],
                "no ppt/presentation.xml",
            ),
        ] {
            let e = pptx_with(&sample_doc(), Some(b)).expect_err("an error");
            assert!(e.starts_with("reference-doc: ") && e.contains(want), "{e}");
        }
    }

    #[test]
    fn xml_helpers() {
        let x = "<r><Relationship Id='a' Type=\"t/slide\"/><Relationship Id=\"b\" Type=\"t/slideMaster\"></Relationship></r>";
        assert_eq!(attr(start_tag(x, "Relationship").unwrap(), "Id"), Some("a"));
        assert_eq!(elements(x, "Relationship").count(), 2);
        let kept = retain(x, "Relationship", |el| {
            !attr(el, "Type").unwrap().ends_with("/slide")
        });
        assert_eq!(
            kept,
            "<r><Relationship Id=\"b\" Type=\"t/slideMaster\"></Relationship></r>"
        );
        let p = "<p:presentation><p:sldIdLst><p:sldId id=\"256\"/></p:sldIdLst><p:sldSz cx=\"1\"/><p:extLst><p:ext uri=\"{x}\"><p14:sectionLst><p14:section/></p14:sectionLst></p:ext></p:extLst></p:presentation>";
        assert_eq!(
            presentation_with(p, "<p:sldIdLst/>").unwrap(),
            "<p:presentation><p:sldIdLst/><p:sldSz cx=\"1\"/><p:extLst></p:extLst></p:presentation>"
        );
        assert_eq!(clr("@tx1/65/35"), "<a:schemeClr val=\"tx1\"><a:lumMod val=\"65000\"/><a:lumOff val=\"35000\"/></a:schemeClr>");
        assert_eq!(clr("C2410C"), "<a:srgbClr val=\"C2410C\"/>");
    }
}
