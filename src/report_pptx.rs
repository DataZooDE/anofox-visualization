//! PowerPoint (#1506): a report as a `.pptx`, from the same document the
//! PDF and Word come from ([`Doc`]). A title slide, then a slide at each
//! part and section (a section right under its part's heading shares its
//! slide), its blocks stacked down the slide and continued on a next slide
//! (*title (cont.)*) when they don't fit: prose as text with its bullets,
//! charts as pictures (PNG at 2×), KPI tiles in a row, tables as PowerPoint
//! tables (split across slides with the header repeated), callouts as tinted
//! boxes, notes in small type. P1: a built-in master whose colours and font
//! come from the report's theme ([`Doc::look`]); a company template
//! (`reference-doc:`) is P2.
//!
//! PresentationML written by hand into the Word writer's zip; no new crate.

use crate::report_docx::{esc, rasterize, zip};
use crate::report_pdf::{Block, Doc, Look};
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

/// The document as a `.pptx` file.
pub fn pptx(doc: &Doc) -> Result<Vec<u8>, String> {
    let look = with_defaults(&doc.look);
    let mut d = Deck::new(look);
    d.title_slide(doc);
    let figures = doc.figures();
    let mut fig = 0;
    let mut kpis: Vec<(Vec<u8>, f64, f64)> = Vec::new();
    for b in &doc.blocks {
        if !matches!(b, Block::Figure { kpi: true, .. }) && !kpis.is_empty() {
            d.kpi_row(std::mem::take(&mut kpis));
        }
        match b {
            Block::Part(t) | Block::Appendix(t) => d.heading(t, true),
            Block::Section(t) => d.heading(t, false),
            Block::Prose(title, nodes) => {
                if let Some(t) = title {
                    d.text_block(&[para(vec![run(t, true, false, false)], 0)], 16.0, None);
                }
                let paras = paras_of(nodes);
                if !paras.is_empty() {
                    d.text_block(&paras, 16.0, None);
                }
            }
            Block::Figure { caption, kpi, .. } => {
                let svg = figures.get(fig).cloned().unwrap_or_default();
                fig += 1;
                let (png, w, h) = rasterize(&svg)?;
                if *kpi {
                    kpis.push((png, w, h));
                } else {
                    let cap: String = caption.iter().map(text_of).collect::<Vec<_>>().join(" ");
                    d.picture(png, w, h, cap.trim());
                }
            }
            Block::Table { text, .. } => d.table(text),
            Block::Note(t) => {
                d.text_block(&[para(vec![run(t, false, true, false)], 0)], 11.0, None)
            }
            Block::Callout { kind, title, nodes } => {
                let mut paras = Vec::new();
                if let Some(t) = title {
                    paras.push(para(vec![run(t, true, false, false)], 0));
                }
                paras.extend(paras_of(nodes));
                let bar = match kind.as_str() {
                    "warning" => "B45309",
                    "success" => "15803D",
                    _ => "1D4ED8",
                };
                d.text_block(&paras, 15.0, Some(bar));
            }
        }
    }
    if !kpis.is_empty() {
        d.kpi_row(kpis);
    }
    d.finish(doc)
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

/// A run of text: (text, bold, italic, code).
type Run = (String, bool, bool, bool);
/// A paragraph: its runs and its list level (0 none, 1 a bullet).
type Para = (Vec<Run>, u8);

fn run(t: &str, b: bool, i: bool, code: bool) -> Run {
    (t.to_string(), b, i, code)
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

/// Inline nodes as runs (bold, italic, code kept).
fn runs_of(nodes: &[Value], b: bool, i: bool, code: bool, out: &mut Vec<Run>) {
    for n in nodes {
        match n {
            Value::String(s) => out.push(run(s, b, i, code)),
            Value::Object(m) => {
                let c: &[Value] = m.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                match m.get("t").and_then(Value::as_str).unwrap_or("") {
                    "b" => runs_of(c, true, i, code, out),
                    "i" => runs_of(c, b, true, code, out),
                    "code" => runs_of(c, b, i, true, out),
                    "br" => out.push(run("\n", b, i, code)),
                    "img" => out.push(run(
                        m.get("alt").and_then(Value::as_str).unwrap_or(""),
                        b,
                        true,
                        code,
                    )),
                    _ => runs_of(c, b, i, code, out),
                }
            }
            _ => {}
        }
    }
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
            "ul" | "ol" => {
                for li in c.iter().filter(|x| x.is_object()) {
                    let lc: &[Value] = li.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                    let mut r = Vec::new();
                    runs_of(lc, false, false, false, &mut r);
                    out.push(para(r, 1));
                }
            }
            "pre" => {
                if m.get("raw").and_then(Value::as_str) == Some("typst") {
                    continue;
                }
                for line in text_of(n).trim_end_matches('\n').split('\n') {
                    out.push(para(vec![run(line, false, false, true)], 0));
                }
            }
            "h" => {
                let mut r = Vec::new();
                runs_of(c, true, false, false, &mut r);
                out.push(para(r, 0));
            }
            "hr" => {}
            _ => {
                let mut r = Vec::new();
                runs_of(c, false, false, false, &mut r);
                if r.iter().any(|x| !x.0.trim().is_empty()) {
                    out.push(para(r, 0));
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
            ((n as f64 + 4.0 * *lvl as f64) / per_line).ceil().max(1.0)
        })
        .sum();
    lines * pt * 1.25 / 72.0 + 0.25
}

struct Slide {
    title: String,
    shapes: String,
    images: Vec<(String, Vec<u8>)>,
    title_slide: bool,
}

struct Deck {
    look: Look,
    slides: Vec<Slide>,
    /// where the next block goes on the current slide (inches)
    y: f64,
    /// the current slide's title, for a continuation
    title: String,
    /// the slide holds only its title so far
    fresh: bool,
    ids: u32,
    pics: u32,
}

impl Deck {
    fn new(look: Look) -> Self {
        Deck {
            look,
            slides: Vec::new(),
            y: BODY_TOP,
            title: String::new(),
            fresh: true,
            ids: 1,
            pics: 0,
        }
    }

    fn id(&mut self) -> u32 {
        self.ids += 1;
        self.ids
    }

    fn runs_xml(&self, runs: &[Run], pt: f64, color: &str) -> String {
        let mut x = String::new();
        for (t, b, i, code) in runs {
            for (k, part) in t.split('\n').enumerate() {
                if k > 0 {
                    x.push_str("<a:br/>");
                }
                if part.is_empty() {
                    continue;
                }
                let face = if *code { "Consolas" } else { &self.look.font };
                x.push_str(&format!(
                    "<a:r><a:rPr lang=\"en-US\" sz=\"{}\" b=\"{}\" i=\"{}\" dirty=\"0\"><a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill><a:latin typeface=\"{}\"/></a:rPr><a:t>{}</a:t></a:r>",
                    (pt * 100.0) as u32,
                    u8::from(*b),
                    u8::from(*i),
                    esc(face),
                    esc(part)
                ));
            }
        }
        x
    }

    fn paras_xml(&self, paras: &[Para], pt: f64, color: &str) -> String {
        paras
            .iter()
            .map(|(r, lvl)| {
                let ppr = if *lvl > 0 {
                    "<a:pPr marL=\"285750\" indent=\"-285750\"><a:spcAft><a:spcPts val=\"400\"/></a:spcAft><a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/></a:pPr>".to_string()
                } else {
                    "<a:pPr><a:spcAft><a:spcPts val=\"600\"/></a:spcAft><a:buNone/></a:pPr>".to_string()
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
            .map(|f| format!("<a:solidFill><a:srgbClr val=\"{f}\"/></a:solidFill>"))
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
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"{b}\"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
                e(x), e(y), e(0.06), e(h)
            ));
        }
        s
    }

    /// A slide with `title` (its heading at the top).
    fn new_slide(&mut self, title: &str) {
        let body = self.paras_xml(
            &[para(vec![run(title, true, false, false)], 0)],
            30.0,
            &self.look.heading.clone(),
        );
        let shapes = self.text_shape(MX, 0.4, W - 2.0 * MX, 0.9, &body, None, None);
        let accent = self.look.accent.clone();
        let id = self.id();
        let rule = format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Rule {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"{accent}\"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
            e(MX), e(1.25), e(1.2), e(0.05)
        );
        self.slides.push(Slide {
            title: title.to_string(),
            shapes: shapes + &rule,
            images: Vec::new(),
            title_slide: false,
        });
        self.title = title.to_string();
        self.y = BODY_TOP;
        self.fresh = true;
    }

    /// Room for `h` inches more, else a continuation slide.
    fn room(&mut self, h: f64) {
        if self.slides.is_empty() || self.slides.last().is_some_and(|s| s.title_slide) {
            let t = self.title.clone();
            self.new_slide(if t.is_empty() { " " } else { &t });
        } else if self.y + h > BODY_BOTTOM && !self.fresh {
            let t = format!("{} (cont.)", self.title.trim_end_matches(" (cont.)"));
            self.new_slide(&t);
        }
    }

    fn heading(&mut self, t: &str, part: bool) {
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
            let sh = self.text_shape(MX, self.y, W - 2.0 * MX, 0.5, &body, None, None);
            self.push(sh, 0.55);
            self.fresh = true;
            return;
        }
        self.new_slide(t);
    }

    fn push(&mut self, shapes: String, h: f64) {
        if let Some(s) = self.slides.last_mut() {
            s.shapes.push_str(&shapes);
        }
        self.y += h;
        self.fresh = false;
    }

    fn text_block(&mut self, paras: &[Para], pt: f64, bar: Option<&str>) {
        let w = W - 2.0 * MX;
        let h = text_height(paras, pt, w).min(BODY_BOTTOM - BODY_TOP);
        self.room(h);
        let ink = self.look.ink.clone();
        let body = self.paras_xml(paras, pt, &ink);
        let fill = bar.map(|_| self.look.card.clone());
        let sh = self.text_shape(MX, self.y, w, h, &body, fill.as_deref(), bar);
        self.push(sh, h + 0.12);
    }

    fn image_xml(&mut self, png: Vec<u8>, x: f64, y: f64, w: f64, h: f64, alt: &str) -> String {
        self.pics += 1;
        let name = format!("image{}.png", self.pics);
        let slide = self.slides.last_mut().expect("a slide");
        slide.images.push((name.clone(), png));
        let rid = format!("rIdImg{}", slide.images.len());
        let id = self.id();
        format!(
            "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"{name}\" descr=\"{}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>\
<p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
            esc(alt), e(x), e(y), e(w), e(h)
        )
    }

    fn picture(&mut self, png: Vec<u8>, wpx: f64, hpx: f64, caption: &str) {
        let cap_h = if caption.is_empty() { 0.0 } else { 0.4 };
        let max_w = W - 2.0 * MX;
        let aspect = hpx / wpx.max(1.0);
        let mut w = (wpx / 96.0 * 1.4).min(max_w);
        // at least a third of the body, else a slide of its own
        if BODY_BOTTOM - self.y - cap_h < 2.2 && !self.fresh {
            self.room(f64::MAX / 4.0);
        }
        self.room(0.0);
        let avail = BODY_BOTTOM - self.y - cap_h;
        if w * aspect > avail {
            w = avail / aspect;
        }
        let h = w * aspect;
        let x = (W - w) / 2.0;
        let y = self.y;
        let mut sh = self.image_xml(png, x, y, w, h, caption);
        if !caption.is_empty() {
            let muted = self.look.muted.clone();
            let body = self.paras_xml(
                &[para(vec![run(caption, false, false, false)], 0)],
                12.0,
                &muted,
            );
            sh.push_str(&self.text_shape(MX, y + h + 0.02, max_w, 0.38, &body, None, None));
        }
        self.push(sh, h + cap_h + 0.15);
    }

    fn kpi_row(&mut self, tiles: Vec<(Vec<u8>, f64, f64)>) {
        let n = tiles.len().min(4) as f64;
        let gap = 0.25;
        let tw = ((W - 2.0 * MX - gap * (n - 1.0)) / n).min(3.2);
        for chunk in tiles.chunks(4) {
            let th = chunk
                .iter()
                .map(|(_, w, h)| tw * h / w.max(1.0))
                .fold(0.0, f64::max);
            self.room(th);
            let y = self.y;
            let mut sh = String::new();
            for (k, (png, w, h)) in chunk.iter().enumerate() {
                let x = MX + k as f64 * (tw + gap);
                sh.push_str(&self.image_xml(png.clone(), x, y, tw, tw * h / w.max(1.0), "KPI"));
            }
            self.push(sh, th + 0.2);
        }
    }

    fn table(&mut self, t: &crate::dashboard::TableText) {
        let row_h = 0.36;
        let w = W - 2.0 * MX;
        let ncol = t.heads.len().max(1);
        let mut rows: Vec<(Vec<String>, bool)> =
            t.rows.iter().map(|r| (r.clone(), false)).collect();
        if let Some(tot) = &t.totals {
            rows.push((tot.clone(), true));
        }
        let mut start = 0;
        loop {
            self.room(row_h * 3.0);
            let fit = (((BODY_BOTTOM - self.y) / row_h).floor() as usize)
                .saturating_sub(1)
                .max(1);
            let end = (start + fit).min(rows.len());
            let cell = |deck: &Deck, v: &str, k: usize, head: bool, bold: bool| {
                let right = t.numeric.get(k) == Some(&true);
                let color = if head {
                    deck.look.muted.clone()
                } else {
                    deck.look.ink.clone()
                };
                let border = if head {
                    format!("<a:lnB w=\"12700\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill></a:lnB>", deck.look.line)
                } else {
                    String::new()
                };
                format!(
                    "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr algn=\"{}\"/>{}</a:p></a:txBody><a:tcPr marL=\"64008\" marR=\"64008\" marT=\"27432\" marB=\"27432\">{border}<a:noFill/></a:tcPr></a:tc>",
                    if right { "r" } else { "l" },
                    deck.runs_xml(&[run(v, head || bold, false, false)], 13.0, &color)
                )
            };
            let mut x = String::new();
            x.push_str(&format!("<a:tr h=\"{}\">", e(row_h)));
            for (k, h) in t.heads.iter().enumerate() {
                x.push_str(&cell(self, h, k, true, false));
            }
            x.push_str("</a:tr>");
            for (r, bold) in &rows[start..end] {
                x.push_str(&format!("<a:tr h=\"{}\">", e(row_h)));
                for k in 0..ncol {
                    x.push_str(&cell(
                        self,
                        r.get(k).map(String::as_str).unwrap_or(""),
                        k,
                        false,
                        *bold,
                    ));
                }
                x.push_str("</a:tr>");
            }
            let grid: String = (0..ncol)
                .map(|_| format!("<a:gridCol w=\"{}\"/>", e(w / ncol as f64)))
                .collect();
            let h = row_h * (end - start + 1) as f64;
            let id = self.id();
            let sh = format!(
                "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"Table {id}\"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>\
<p:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></p:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\">\
<a:tbl><a:tblPr firstRow=\"1\"/><a:tblGrid>{grid}</a:tblGrid>{x}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
                e(MX), e(self.y), e(w), e(h)
            );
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
        let mut shapes = String::new();
        let heading = self.look.heading.clone();
        let muted = self.look.muted.clone();
        let accent = self.look.accent.clone();
        let t = self.paras_xml(
            &[para(vec![run(&doc.title, true, false, false)], 0)],
            40.0,
            &heading,
        );
        shapes.push_str(&self.text_shape(MX + 0.2, 2.2, W - 2.0 * MX - 0.4, 1.6, &t, None, None));
        let mut y = 3.85;
        if let Some(d) = doc.description.as_deref().filter(|d| !d.trim().is_empty()) {
            let b = self.paras_xml(&[para(vec![run(d, false, false, false)], 0)], 20.0, &muted);
            shapes.push_str(&self.text_shape(MX + 0.2, y, W - 2.0 * MX - 0.4, 0.7, &b, None, None));
            y += 0.75;
        }
        let by: Vec<&str> = [&doc.author, &doc.date]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if !by.is_empty() {
            let b = self.paras_xml(
                &[para(vec![run(&by.join(" · "), true, false, false)], 0)],
                16.0,
                &accent,
            );
            shapes.push_str(&self.text_shape(MX + 0.2, y, W - 2.0 * MX - 0.4, 0.5, &b, None, None));
        }
        let id = self.id();
        shapes.push_str(&format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Accent {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"{accent}\"/></a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
            e(0.35), e(H)
        ));
        self.slides.push(Slide {
            title: doc.title.clone(),
            shapes,
            images: Vec::new(),
            title_slide: true,
        });
    }

    fn finish(self, doc: &Doc) -> Result<Vec<u8>, String> {
        const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
        const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
        let group = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";
        let n = self.slides.len();
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut ct = format!(
            "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"png\" ContentType=\"image/png\"/>\
<Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>\
<Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/>\
<Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>\
<Override PartName=\"/ppt/theme/theme1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>"
        );
        for k in 1..=n {
            ct.push_str(&format!("<Override PartName=\"/ppt/slides/slide{k}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"));
        }
        ct.push_str("</Types>");
        files.push(("[Content_Types].xml".into(), ct.into_bytes()));
        files.push(("_rels/.rels".into(), format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"ppt/presentation.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/></Relationships>").into_bytes()));
        files.push(("docProps/core.xml".into(), format!("{HEAD}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title>{}</cp:coreProperties>",
            esc(&doc.title), doc.author.as_deref().map(|a| format!("<dc:creator>{}</dc:creator>", esc(a))).unwrap_or_default()).into_bytes()));
        let ids: String = (1..=n)
            .map(|k| format!("<p:sldId id=\"{}\" r:id=\"rIdS{k}\"/>", 255 + k))
            .collect();
        files.push(("ppt/presentation.xml".into(), format!("{HEAD}<p:presentation {NS} saveSubsetFonts=\"1\"><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rIdM\"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"{}\" cy=\"{}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>", e(W), e(H)).into_bytes()));
        let mut prels = format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rIdM\" Type=\"{REL}/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/><Relationship Id=\"rIdT\" Type=\"{REL}/theme\" Target=\"theme/theme1.xml\"/>");
        for k in 1..=n {
            prels.push_str(&format!("<Relationship Id=\"rIdS{k}\" Type=\"{REL}/slide\" Target=\"slides/slide{k}.xml\"/>"));
        }
        prels.push_str("</Relationships>");
        files.push(("ppt/_rels/presentation.xml.rels".into(), prels.into_bytes()));
        let l = &self.look;
        files.push(("ppt/slideMasters/slideMaster1.xml".into(), format!("{HEAD}<p:sldMaster {NS}><p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree>{group}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rIdL\"/></p:sldLayoutIdLst></p:sldMaster>", l.bg).into_bytes()));
        files.push(("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rIdL\" Type=\"{REL}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/><Relationship Id=\"rIdT\" Type=\"{REL}/theme\" Target=\"../theme/theme1.xml\"/></Relationships>").into_bytes()));
        files.push(("ppt/slideLayouts/slideLayout1.xml".into(), format!("{HEAD}<p:sldLayout {NS} type=\"blank\" preserve=\"1\"><p:cSld name=\"Blank\"><p:spTree>{group}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>").into_bytes()));
        files.push(("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>").into_bytes()));
        files.push(("ppt/theme/theme1.xml".into(), theme_xml(l).into_bytes()));
        for (k, s) in self.slides.into_iter().enumerate() {
            let k = k + 1;
            files.push((format!("ppt/slides/slide{k}.xml"), format!(
                "{HEAD}<p:sld {NS}><p:cSld><p:spTree>{group}{}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>", s.shapes).into_bytes()));
            let mut rels = format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{REL}/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>");
            for (j, (name, _)) in s.images.iter().enumerate() {
                rels.push_str(&format!("<Relationship Id=\"rIdImg{}\" Type=\"{REL}/image\" Target=\"../media/{name}\"/>", j + 1));
            }
            rels.push_str("</Relationships>");
            files.push((
                format!("ppt/slides/_rels/slide{k}.xml.rels"),
                rels.into_bytes(),
            ));
            for (name, png) in s.images {
                files.push((format!("ppt/media/{name}"), png));
            }
            let _ = s.title;
        }
        zip(&files)
    }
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
            "ppt/media/image1.png",
            "ppt/theme/theme1.xml",
        ] {
            assert!(has(f), "{f}");
        }
        // title slide + Findings (with Detail and the figure) + Numbers and
        // its long table continued + the callout
        assert!(!has("ppt/slides/slide7.xml"));
    }
}
