//! Word (#1468 R7): a report as a `.docx`, from the same document the PDF
//! is typeset from ([`Doc`], `dashboard::render_dashboard_doc`): the title
//! block, a contents field, numbered parts and sections (an appendix
//! without a number), prose with its emphasis, links, lists, quotes, code
//! and tables, the charts as PNG pictures with their captions, the tables
//! as real Word tables, callouts as shaded paragraphs, the notes and
//! references as the document has them. Raw ```` ```{=typst} ```` blocks
//! are for the PDF and are left out.
//!
//! Written by hand (WordprocessingML in a zip): no new crate — the zip's
//! deflate and CRC and the charts' rasterising come with the `pdf` feature
//! already (flate2, crc32fast, resvg). The fonts are the reader's: Cambria
//! for the text, Calibri for headings, Consolas for code.

use crate::report_pdf::{Block, Doc};
use serde_json::Value;

/// The document as a `.docx` file.
pub fn docx(doc: &Doc) -> Result<Vec<u8>, String> {
    let mut w = Writer::default();
    w.title_block(doc);
    let figures = doc.figures();
    let mut fig = 0;
    let parts = doc
        .blocks
        .iter()
        .any(|b| matches!(b, Block::Part(_) | Block::Appendix(_)));
    let mut kpis: Vec<String> = Vec::new();
    let (mut n1, mut n2, mut appendix) = (0u32, 0u32, false);
    for b in &doc.blocks {
        // consecutive KPI tiles share a row (a paragraph of pictures)
        if !matches!(b, Block::Figure { kpi: true, .. }) && !kpis.is_empty() {
            w.body.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:after=\"160\"/></w:pPr>{}</w:p>",
                kpis.join("<w:r><w:t xml:space=\"preserve\">  </w:t></w:r>")
            ));
            kpis.clear();
        }
        match b {
            Block::Part(t) => {
                appendix = false;
                n1 += 1;
                n2 = 0;
                w.heading(1, &format!("{n1} {t}"));
            }
            Block::Appendix(t) => {
                appendix = true;
                w.heading(1, t);
            }
            Block::Section(t) if !parts => {
                n1 += 1;
                w.heading(1, &format!("{n1} {t}"));
            }
            Block::Section(t) if appendix => w.heading(2, t),
            Block::Section(t) => {
                n2 += 1;
                w.heading(2, &format!("{n1}.{n2} {t}"));
            }
            Block::Prose(title, nodes) => {
                if let Some(t) = title {
                    w.para("BoxTitle", "", &run(t, Fmt::default()));
                }
                w.blocks(nodes, "");
            }
            Block::Figure {
                caption, name, kpi, ..
            } => {
                let svg = figures.get(fig).cloned().unwrap_or_default();
                fig += 1;
                let max_w = if *kpi { 2.1 } else { 6.3 } * 72.0;
                let pic = w.picture(&svg, max_w, &format!("Figure {fig}"))?;
                if *kpi {
                    kpis.push(pic);
                    continue;
                }
                let (open, close) = bookmark(&mut w.marks, name.as_deref());
                w.body.push_str(&format!(
                    "<w:p><w:pPr><w:keepNext/><w:spacing w:before=\"120\" w:after=\"60\"/></w:pPr>{open}{pic}{close}</w:p>"
                ));
                if !caption.is_empty() {
                    let runs = w.inline_all(caption, Fmt::default());
                    w.para("Caption", "", &runs);
                }
            }
            Block::Table { text, name } => w.table(text, name.as_deref()),
            Block::Note(t) => w.para("Note", "", &run(t, Fmt::default())),
            Block::SpeakerNotes(_) | Block::Slide { .. } => {}
            Block::Callout { kind, title, nodes } => {
                let (bar, fill) = match kind.as_str() {
                    "warning" => ("B45309", "FDF3E7"),
                    "success" => ("15803D", "E9F5EC"),
                    _ => ("1D4ED8", "EAF0FC"),
                };
                let ppr = format!(
                    "<w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"8\" w:color=\"{bar}\"/></w:pBdr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill}\"/><w:ind w:left=\"180\" w:right=\"120\"/>"
                );
                if let Some(t) = title {
                    let r = format!(
                        "<w:r><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\"/><w:b/><w:color w:val=\"{bar}\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                        esc(t)
                    );
                    w.para("", &ppr, &r);
                }
                w.blocks(nodes, &ppr);
            }
        }
    }
    if !kpis.is_empty() {
        w.body.push_str(&format!("<w:p>{}</w:p>", kpis.join("")));
    }
    w.finish(doc)
}

/// Run formatting, inherited down the inline tree.
#[derive(Clone, Copy, Default)]
struct Fmt {
    b: bool,
    i: bool,
    strike: bool,
    sup: bool,
    sub: bool,
    code: bool,
    link: bool,
}

fn run(text: &str, f: Fmt) -> String {
    let mut p = String::new();
    if f.code {
        p.push_str("<w:rStyle w:val=\"CodeChar\"/>");
    } else if f.link {
        p.push_str("<w:rStyle w:val=\"Hyperlink\"/>");
    }
    if f.b {
        p.push_str("<w:b/>");
    }
    if f.i {
        p.push_str("<w:i/>");
    }
    if f.strike {
        p.push_str("<w:strike/>");
    }
    if f.sup {
        p.push_str("<w:vertAlign w:val=\"superscript\"/>");
    } else if f.sub {
        p.push_str("<w:vertAlign w:val=\"subscript\"/>");
    }
    let rpr = if p.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{p}</w:rPr>")
    };
    format!(
        "<w:r>{rpr}<w:t xml:space=\"preserve\">{}</w:t></w:r>",
        esc(text)
    )
}

/// XML text: `& < > "` escaped, characters XML 1.0 forbids dropped.
pub(crate) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\t' | '\n' | '\r' => o.push(' '),
            c if (c as u32) < 0x20 || ('\u{FFFE}'..='\u{FFFF}').contains(&c) => {}
            c => o.push(c),
        }
    }
    o
}

/// A Word bookmark name from a `-- @name` (`fig-rev` → `fig_rev`): letters,
/// digits and `_`, starting with a letter, at most 40 characters.
fn mark_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    if !s.starts_with(|c: char| c.is_ascii_alphabetic()) {
        s.insert(0, 'm');
        s.truncate(40);
    }
    s
}

/// A bookmark around a figure or table with a name, for `@fig-x` links.
fn bookmark(marks: &mut u32, name: Option<&str>) -> (String, String) {
    match name {
        Some(n) => {
            *marks += 1;
            (
                format!(
                    "<w:bookmarkStart w:id=\"{}\" w:name=\"{}\"/>",
                    marks,
                    mark_name(n)
                ),
                format!("<w:bookmarkEnd w:id=\"{marks}\"/>"),
            )
        }
        None => (String::new(), String::new()),
    }
}

#[derive(Default)]
struct Writer {
    body: String,
    /// relationships of document.xml beyond styles/numbering/settings/footer:
    /// (id, type, target, external)
    rels: Vec<(String, &'static str, String, bool)>,
    media: Vec<(String, Vec<u8>)>,
    /// numbered lists: one `w:num` each (numbering restarts)
    nums: Vec<bool>,
    marks: u32,
    pics: u32,
    toc: bool,
}

const REL_IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
const REL_LINK: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";

impl Writer {
    fn rel(&mut self, kind: &'static str, target: String, external: bool) -> String {
        let id = format!("rIdX{}", self.rels.len() + 1);
        self.rels.push((id.clone(), kind, target, external));
        id
    }

    fn para(&mut self, style: &str, ppr: &str, runs: &str) {
        let st = if style.is_empty() {
            String::new()
        } else {
            format!("<w:pStyle w:val=\"{style}\"/>")
        };
        let ppr = if st.is_empty() && ppr.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{st}{ppr}</w:pPr>")
        };
        self.body.push_str(&format!("<w:p>{ppr}{runs}</w:p>"));
    }

    fn heading(&mut self, level: u8, text: &str) {
        self.para(&format!("Heading{level}"), "", &run(text, Fmt::default()));
    }

    fn title_block(&mut self, doc: &Doc) {
        self.para("Title", "", &run(&doc.title, Fmt::default()));
        if let Some(d) = doc.description.as_deref().filter(|d| !d.trim().is_empty()) {
            self.para("Subtitle", "", &run(d, Fmt::default()));
        }
        let by: Vec<&str> = [&doc.author, &doc.date]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if !by.is_empty() {
            self.para("Byline", "", &run(&by.join(" · "), Fmt::default()));
        }
        if let Some(a) = doc.r#abstract.as_deref() {
            for p in a.trim().split("\n\n").filter(|p| !p.trim().is_empty()) {
                self.para("Abstract", "", &run(p.trim(), Fmt::default()));
            }
        }
        let parts = doc
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Part(_) | Block::Appendix(_)))
            .count();
        if parts >= 2 {
            // Word fills the field in when the file opens (settings.xml asks)
            self.toc = true;
            self.para("TOCHeading", "", &run("Contents", Fmt::default()));
            self.body.push_str(
                "<w:p><w:r><w:fldChar w:fldCharType=\"begin\" w:dirty=\"true\"/></w:r>\
<w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"1-2\" \\h \\z \\u </w:instrText></w:r>\
<w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>\
<w:r><w:rPr><w:i/></w:rPr><w:t>The contents are filled in when the document is opened (or: right-click → Update Field).</w:t></w:r>\
<w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>",
            );
        }
    }

    /// A list's items at `level` (0 the outermost), the lists in an item
    /// one level deeper (#1597).
    fn list(&mut self, items: &[Value], ordered: bool, level: usize, ppr: &str) {
        self.nums.push(ordered);
        // 1 is the shared bullet list
        let num = if ordered { self.nums.len() + 1 } else { 1 };
        for li in items.iter().filter(|x| x.is_object()) {
            let lc: &[Value] = li.get("c").and_then(Value::as_array).map_or(&[], |a| a);
            let kind = |x: &Value| {
                x.get("t")
                    .and_then(Value::as_str)
                    .filter(|t| matches!(*t, "ul" | "ol"))
                    .map(|t| t == "ol")
            };
            let text: Vec<Value> = lc.iter().filter(|x| kind(x).is_none()).cloned().collect();
            let r = self.inline_all(&text, Fmt::default());
            self.para(
                "ListParagraph",
                &format!(
                    "<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{num}\"/></w:numPr>{ppr}"
                ),
                &r,
            );
            for x in lc {
                if let Some(ordered) = kind(x) {
                    let c: &[Value] = x.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                    self.list(c, ordered, (level + 1).min(8), ppr);
                }
            }
        }
    }

    /// Inline nodes as runs.
    fn inline(&mut self, nodes: &[Value], f: Fmt) -> String {
        let mut out = String::new();
        for n in nodes {
            match n {
                Value::String(s) => out.push_str(&run(s, f)),
                Value::Object(m) => {
                    let c: &[Value] = m.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                    let t = m.get("t").and_then(Value::as_str).unwrap_or("");
                    match t {
                        "b" => out.push_str(&self.inline(c, Fmt { b: true, ..f })),
                        "i" => out.push_str(&self.inline(c, Fmt { i: true, ..f })),
                        "del" => out.push_str(&self.inline(c, Fmt { strike: true, ..f })),
                        "sup" => out.push_str(&self.inline(c, Fmt { sup: true, ..f })),
                        "sub" => out.push_str(&self.inline(c, Fmt { sub: true, ..f })),
                        "code" => out.push_str(&self.inline(c, Fmt { code: true, ..f })),
                        "br" => out.push_str("<w:r><w:br/></w:r>"),
                        "img" => {
                            let alt = m.get("alt").and_then(Value::as_str).unwrap_or("");
                            out.push_str(&run(alt, Fmt { i: true, ..f }));
                        }
                        "a" => {
                            let href = m.get("href").and_then(Value::as_str).unwrap_or("");
                            let runs = self.inline(c, Fmt { link: true, ..f });
                            if let Some(anchor) = href.strip_prefix('#') {
                                if anchor.starts_with("fig-") || anchor.starts_with("tbl-") {
                                    out.push_str(&format!(
                                        "<w:hyperlink w:anchor=\"{}\">{runs}</w:hyperlink>",
                                        mark_name(anchor)
                                    ));
                                } else {
                                    out.push_str(&self.inline(c, f));
                                }
                            } else if href.starts_with("http://")
                                || href.starts_with("https://")
                                || href.starts_with("mailto:")
                            {
                                let id = self.rel(REL_LINK, href.to_string(), true);
                                out.push_str(&format!(
                                    "<w:hyperlink r:id=\"{id}\">{runs}</w:hyperlink>"
                                ));
                            } else {
                                out.push_str(&self.inline(c, f));
                            }
                        }
                        // a block inside inline content (a list item's <p>)
                        _ => out.push_str(&self.inline(c, f)),
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Nodes that may be blocks (a caption's `<p>`s): their inline runs in
    /// one paragraph, paragraphs apart by a line break.
    fn inline_all(&mut self, nodes: &[Value], f: Fmt) -> String {
        let parts: Vec<String> = nodes
            .iter()
            .map(|n| self.inline(std::slice::from_ref(n), f))
            .filter(|r| !r.is_empty())
            .collect();
        parts.join("<w:r><w:br/></w:r>")
    }

    /// Block nodes as paragraphs, `ppr` added to each (a callout's shading).
    fn blocks(&mut self, nodes: &[Value], ppr: &str) {
        for n in nodes {
            let m = match n {
                Value::String(s) => {
                    if !s.trim().is_empty() {
                        self.para("", ppr, &run(s.trim(), Fmt::default()));
                    }
                    continue;
                }
                Value::Object(m) => m,
                _ => continue,
            };
            let c: &[Value] = m.get("c").and_then(Value::as_array).map_or(&[], |a| a);
            match m.get("t").and_then(Value::as_str).unwrap_or("") {
                "p" => {
                    let r = self.inline(c, Fmt::default());
                    self.para("", ppr, &r);
                }
                "h" => {
                    let r = self.inline(c, Fmt::default());
                    self.para("Heading3", ppr, &r);
                }
                t @ ("ul" | "ol") => {
                    self.list(c, t == "ol", 0, ppr);
                }
                "blockquote" => {
                    let r = self.inline_all(c, Fmt::default());
                    self.para("Quote", ppr, &r);
                }
                "pre" => {
                    // ```{=typst}: for the PDF only; ```{=shapes}: slides (#1516)
                    if m.get("raw").is_some() {
                        continue;
                    }
                    let code = text_of(c);
                    for line in code.trim_end_matches('\n').split('\n') {
                        self.para("CodeBlock", ppr, &run(line, Fmt::default()));
                    }
                }
                "hr" => self.para(
                    "",
                    &format!("<w:pBdr><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"1\" w:color=\"BBBBBB\"/></w:pBdr>{ppr}"),
                    "",
                ),
                "table" => self.md_table(c),
                _ => {
                    let r = self.inline(c, Fmt::default());
                    if !r.is_empty() {
                        self.para("", ppr, &r);
                    }
                }
            }
        }
    }

    /// A Markdown table (`thead`/`tbody` of `tr` of `th`/`td`).
    fn md_table(&mut self, parts: &[Value]) {
        let mut rows: Vec<&Value> = Vec::new();
        for p in parts {
            if p.get("t").and_then(Value::as_str) == Some("tr") {
                rows.push(p);
            }
            for r in p.get("c").and_then(Value::as_array).into_iter().flatten() {
                if r.get("t").and_then(Value::as_str) == Some("tr") {
                    rows.push(r);
                }
            }
        }
        let mut xml = String::from(TABLE_OPEN);
        for r in rows {
            xml.push_str("<w:tr>");
            for cell in r.get("c").and_then(Value::as_array).into_iter().flatten() {
                let Some(t) = cell.get("t").and_then(Value::as_str) else {
                    continue;
                };
                let head = t == "th";
                let align = cell.get("align").and_then(Value::as_str).unwrap_or("left");
                let cc: &[Value] = cell.get("c").and_then(Value::as_array).map_or(&[], |a| a);
                let runs = self.inline(
                    cc,
                    Fmt {
                        b: head,
                        ..Fmt::default()
                    },
                );
                xml.push_str(&cell_xml(&runs, align, head, false));
            }
            xml.push_str("</w:tr>");
        }
        xml.push_str("</w:tbl>");
        self.body.push_str(&xml);
        self.para("", "<w:spacing w:after=\"60\"/>", "");
    }

    /// A data table: a header row repeated on each page, numbers right, the
    /// totals bold under a rule.
    fn table(&mut self, t: &crate::dashboard::TableText, name: Option<&str>) {
        let (open, close) = bookmark(&mut self.marks, name);
        if !open.is_empty() {
            self.body.push_str(&format!(
                "<w:p><w:pPr><w:spacing w:after=\"0\"/></w:pPr>{open}{close}</w:p>"
            ));
        }
        let align = |k: usize| {
            if t.numeric.get(k) == Some(&true) {
                "right"
            } else {
                "left"
            }
        };
        let mut xml = String::from(TABLE_OPEN);
        xml.push_str("<w:tr><w:trPr><w:tblHeader/></w:trPr>");
        for (k, h) in t.heads.iter().enumerate() {
            xml.push_str(&cell_xml(
                &run(
                    h,
                    Fmt {
                        b: true,
                        ..Fmt::default()
                    },
                ),
                align(k),
                true,
                false,
            ));
        }
        xml.push_str("</w:tr>");
        for r in &t.rows {
            xml.push_str("<w:tr><w:trPr><w:cantSplit/></w:trPr>");
            for (k, v) in r.iter().enumerate() {
                xml.push_str(&cell_xml(&run(v, Fmt::default()), align(k), false, false));
            }
            xml.push_str("</w:tr>");
        }
        if let Some(tot) = &t.totals {
            xml.push_str("<w:tr>");
            for (k, v) in tot.iter().enumerate() {
                xml.push_str(&cell_xml(
                    &run(
                        v,
                        Fmt {
                            b: true,
                            ..Fmt::default()
                        },
                    ),
                    align(k),
                    false,
                    true,
                ));
            }
            xml.push_str("</w:tr>");
        }
        xml.push_str("</w:tbl>");
        self.body.push_str(&xml);
        self.para("", "<w:spacing w:after=\"60\"/>", "");
    }

    /// A chart as an inline PNG picture at most `max_w` points wide.
    fn picture(&mut self, svg: &str, max_w: f64, alt: &str) -> Result<String, String> {
        let (png, w_px, h_px) = rasterize(svg)?;
        self.pics += 1;
        let n = self.pics;
        let name = format!("fig{n}.png");
        self.media.push((name.clone(), png));
        let id = self.rel(REL_IMAGE, format!("media/{name}"), false);
        // SVG px → pt (0.75), capped, → EMU (12700 a point)
        let w_pt = (w_px * 0.75).min(max_w);
        let h_pt = w_pt * h_px / w_px.max(1.0);
        let (cx, cy) = ((w_pt * 12700.0) as u64, (h_pt * 12700.0) as u64);
        Ok(format!(
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/>\
<wp:docPr id=\"{n}\" name=\"{alt}\" descr=\"{alt}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic>\
<pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"{name}\"/><pic:cNvPicPr/></pic:nvPicPr>\
<pic:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
<pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr>\
</pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>",
            alt = esc(alt)
        ))
    }

    fn finish(mut self, doc: &Doc) -> Result<Vec<u8>, String> {
        // page size (twips) by the paper; margins 2 cm; page numbers below
        let (pw, ph) = match doc.paper.as_str() {
            "us-letter" => (12240, 15840),
            "us-legal" => (12240, 20160),
            "a5" => (8391, 11906),
            _ => (11906, 16838),
        };
        let footer = self.rel(
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer",
            "footer1.xml".into(),
            false,
        );
        let document = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><w:body>{}\
<w:sectPr><w:footerReference w:type=\"default\" r:id=\"{footer}\"/><w:pgSz w:w=\"{pw}\" w:h=\"{ph}\"/>\
<w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" w:header=\"567\" w:footer=\"567\" w:gutter=\"0\"/></w:sectPr>\
</w:body></w:document>",
            self.body
        );
        let mut rels = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rIdStyles\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
<Relationship Id=\"rIdNumbering\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>\
<Relationship Id=\"rIdSettings\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings\" Target=\"settings.xml\"/>",
        );
        for (id, kind, target, external) in &self.rels {
            rels.push_str(&format!(
                "<Relationship Id=\"{id}\" Type=\"{kind}\" Target=\"{}\"{}/>",
                esc(target),
                if *external {
                    " TargetMode=\"External\""
                } else {
                    ""
                }
            ));
        }
        rels.push_str("</Relationships>");
        let core = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title>{}</cp:coreProperties>",
            esc(&doc.title),
            doc.author
                .as_deref()
                .map(|a| format!("<dc:creator>{}</dc:creator>", esc(a)))
                .unwrap_or_default()
        );
        let lang = if doc.lang.is_empty() { "en" } else { &doc.lang };
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (
                "[Content_Types].xml".into(),
                CONTENT_TYPES.as_bytes().to_vec(),
            ),
            ("_rels/.rels".into(), ROOT_RELS.as_bytes().to_vec()),
            ("docProps/core.xml".into(), core.into_bytes()),
            ("word/document.xml".into(), document.into_bytes()),
            ("word/_rels/document.xml.rels".into(), rels.into_bytes()),
            ("word/styles.xml".into(), styles(lang).into_bytes()),
            (
                "word/numbering.xml".into(),
                numbering(&self.nums).into_bytes(),
            ),
            ("word/settings.xml".into(), settings(self.toc).into_bytes()),
            ("word/footer1.xml".into(), FOOTER.as_bytes().to_vec()),
        ];
        for (name, png) in std::mem::take(&mut self.media) {
            files.push((format!("word/media/{name}"), png));
        }
        zip(&files)
    }
}

/// The text of nodes (a code block's).
fn text_of(nodes: &[Value]) -> String {
    let mut s = String::new();
    for n in nodes {
        match n {
            Value::String(t) => s.push_str(t),
            Value::Object(m) => {
                if let Some(c) = m.get("c").and_then(Value::as_array) {
                    s.push_str(&text_of(c));
                }
            }
            _ => {}
        }
    }
    s
}

const TABLE_OPEN: &str = "<w:tbl><w:tblPr><w:tblStyle w:val=\"ReportTable\"/><w:tblW w:w=\"0\" w:type=\"auto\"/>\
<w:tblLook w:val=\"04A0\" w:firstRow=\"1\" w:lastRow=\"0\" w:firstColumn=\"0\" w:lastColumn=\"0\" w:noHBand=\"1\" w:noVBand=\"1\"/></w:tblPr>";

fn cell_xml(runs: &str, align: &str, head: bool, total: bool) -> String {
    let jc = match align {
        "right" => "right",
        "center" => "center",
        _ => "left",
    };
    let border = if head {
        "<w:tcBorders><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"0\" w:color=\"555555\"/></w:tcBorders>"
    } else if total {
        "<w:tcBorders><w:top w:val=\"single\" w:sz=\"6\" w:space=\"0\" w:color=\"555555\"/></w:tcBorders>"
    } else {
        ""
    };
    format!(
        "<w:tc><w:tcPr>{border}</w:tcPr><w:p><w:pPr><w:pStyle w:val=\"TableText\"/><w:jc w:val=\"{jc}\"/></w:pPr>{runs}</w:p></w:tc>"
    )
}

/// A chart's SVG as PNG at twice its size, with the PDF's fonts; and its
/// size in SVG pixels.
pub(crate) fn rasterize(svg: &str) -> Result<(Vec<u8>, f64, f64), String> {
    use resvg::{tiny_skia, usvg};
    use std::sync::{Arc, OnceLock};
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fontdb = DB
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            for f in crate::report_pdf::FONTS {
                db.load_font_data(f.to_vec());
            }
            db.set_sans_serif_family("Hanken Grotesk");
            db.set_serif_family("Hanken Grotesk");
            Arc::new(db)
        })
        .clone();
    let opt = usvg::Options {
        font_family: "Hanken Grotesk".into(),
        fontdb,
        // only data: images, never a file
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| format!("a chart: {e}"))?;
    let (w, h) = (tree.size().width() as f64, tree.size().height() as f64);
    let scale = 2.0f32;
    let size = tree
        .size()
        .to_int_size()
        .scale_by(scale)
        .ok_or("a chart is empty")?;
    if size.width() as u64 * size.height() as u64 > 40_000_000 {
        return Err("a chart is too large to draw".into());
    }
    let mut pm = tiny_skia::Pixmap::new(size.width(), size.height()).ok_or("a chart is empty")?;
    pm.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pm.as_mut(),
    );
    let png = pm.encode_png().map_err(|e| e.to_string())?;
    Ok((png, w, h))
}

/// A zip of `files` (deflated), as Word reads it.
#[doc(hidden)]
pub fn zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(data).map_err(|e| e.to_string())?;
        let packed = enc.finish().map_err(|e| e.to_string())?;
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        let head = |sig: u32, central: bool| {
            let mut h = Vec::new();
            h.extend(sig.to_le_bytes());
            if central {
                h.extend(20u16.to_le_bytes()); // made by
            }
            h.extend(20u16.to_le_bytes()); // needed
            h.extend(0x0800u16.to_le_bytes()); // UTF-8 names
            h.extend(8u16.to_le_bytes()); // deflate
            h.extend(0u16.to_le_bytes()); // time
            h.extend(0x0021u16.to_le_bytes()); // 1980-01-01
            h.extend(crc.to_le_bytes());
            h.extend((packed.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes()); // extra
            if central {
                h.extend(0u16.to_le_bytes()); // comment
                h.extend(0u16.to_le_bytes()); // disk
                h.extend(0u16.to_le_bytes()); // internal attrs
                h.extend(0u32.to_le_bytes()); // external attrs
                h.extend(offset.to_le_bytes());
            }
            h.extend(name.as_bytes());
            h
        };
        out.extend(head(0x0403_4b50, false));
        out.extend(&packed);
        central.extend(head(0x0201_4b50, true));
    }
    let at = out.len() as u32;
    let size = central.len() as u32;
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]); // disks
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend(size.to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Ok(out)
}

const CONTENT_TYPES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Default Extension=\"png\" ContentType=\"image/png\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
<Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
<Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/>\
<Override PartName=\"/word/settings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml\"/>\
<Override PartName=\"/word/footer1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml\"/>\
<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
</Types>";

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
</Relationships>";

const FOOTER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:ftr xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr>\
<w:r><w:rPr><w:sz w:val=\"16\"/><w:color w:val=\"777777\"/></w:rPr><w:fldChar w:fldCharType=\"begin\"/></w:r>\
<w:r><w:rPr><w:sz w:val=\"16\"/><w:color w:val=\"777777\"/></w:rPr><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r>\
<w:r><w:rPr><w:sz w:val=\"16\"/><w:color w:val=\"777777\"/></w:rPr><w:fldChar w:fldCharType=\"separate\"/></w:r>\
<w:r><w:rPr><w:sz w:val=\"16\"/><w:color w:val=\"777777\"/></w:rPr><w:t>1</w:t></w:r>\
<w:r><w:rPr><w:sz w:val=\"16\"/><w:color w:val=\"777777\"/></w:rPr><w:fldChar w:fldCharType=\"end\"/></w:r></w:p></w:ftr>";

fn settings(update_fields: bool) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">{}<w:defaultTabStop w:val=\"720\"/></w:settings>",
        if update_fields { "<w:updateFields w:val=\"true\"/>" } else { "" }
    )
}

/// Bullets (numId 1) and one restarting decimal list per `ol` (numId 2…).
fn numbering(nums: &[bool]) -> String {
    // nine levels, each a step further in (#1597)
    let levels = |f: &dyn Fn(usize) -> String| (0..9).map(f).collect::<String>();
    let lvl = |fmt: &str, text: &dyn Fn(usize) -> String| {
        levels(&|k| {
            format!(
                "<w:lvl w:ilvl=\"{k}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{fmt}\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/>\
<w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>",
                text(k),
                720 * (k + 1)
            )
        })
    };
    let mut x = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:numbering xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:abstractNum w:abstractNumId=\"0\"><w:multiLevelType w:val=\"multilevel\"/>{}</w:abstractNum>\
<w:abstractNum w:abstractNumId=\"1\"><w:multiLevelType w:val=\"multilevel\"/>{}</w:abstractNum>\
<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>",
        lvl("bullet", &|_| "•".into()),
        lvl("decimal", &|k| format!("%{}.", k + 1))
    );
    let restart = levels(&|k| {
        format!("<w:lvlOverride w:ilvl=\"{k}\"><w:startOverride w:val=\"1\"/></w:lvlOverride>")
    });
    for (k, _) in nums.iter().enumerate() {
        x.push_str(&format!(
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"1\"/>{restart}</w:num>",
            k + 2
        ));
    }
    x.push_str("</w:numbering>");
    x
}

fn styles(lang: &str) -> String {
    let p = |id: &str, name: &str, ppr: &str, rpr: &str| {
        format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/>\
<w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:style>"
        )
    };
    let sans = "<w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/>";
    let mono = "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Consolas\"/>";
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Cambria\" w:hAnsi=\"Cambria\" w:cs=\"Cambria\" w:eastAsia=\"Cambria\"/>\
<w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"{}\"/></w:rPr></w:rPrDefault>\
<w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults>\
<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>",
        esc(lang)
    );
    s.push_str(&p(
        "Title",
        "Title",
        "<w:spacing w:after=\"60\"/>",
        &format!("{sans}<w:b/><w:sz w:val=\"44\"/>"),
    ));
    s.push_str(&p(
        "Subtitle",
        "Subtitle",
        "<w:spacing w:after=\"120\"/>",
        &format!("{sans}<w:color w:val=\"555555\"/><w:sz w:val=\"26\"/>"),
    ));
    s.push_str(&p(
        "Byline",
        "Byline",
        "<w:spacing w:after=\"200\"/>",
        &format!("{sans}<w:b/><w:sz w:val=\"19\"/>"),
    ));
    s.push_str(&p(
        "Abstract",
        "Abstract",
        "<w:pBdr><w:left w:val=\"single\" w:sz=\"12\" w:space=\"8\" w:color=\"BBBBBB\"/></w:pBdr><w:ind w:left=\"200\"/>",
        "<w:sz w:val=\"20\"/>",
    ));
    s.push_str(&p(
        "Heading1",
        "heading 1",
        "<w:keepNext/><w:spacing w:before=\"360\" w:after=\"120\"/><w:outlineLvl w:val=\"0\"/>",
        &format!("{sans}<w:b/><w:sz w:val=\"30\"/>"),
    ));
    s.push_str(&p(
        "Heading2",
        "heading 2",
        "<w:keepNext/><w:spacing w:before=\"240\" w:after=\"80\"/><w:outlineLvl w:val=\"1\"/>",
        &format!("{sans}<w:b/><w:sz w:val=\"24\"/>"),
    ));
    s.push_str(&p(
        "Heading3",
        "heading 3",
        "<w:keepNext/><w:spacing w:before=\"160\" w:after=\"60\"/><w:outlineLvl w:val=\"2\"/>",
        &format!("{sans}<w:b/><w:sz w:val=\"22\"/>"),
    ));
    s.push_str(&p(
        "BoxTitle",
        "Box Title",
        "<w:keepNext/><w:spacing w:after=\"60\"/>",
        &format!("{sans}<w:b/>"),
    ));
    s.push_str(&p(
        "TOCHeading",
        "TOC Heading",
        "<w:spacing w:before=\"120\" w:after=\"60\"/>",
        &format!("{sans}<w:b/><w:sz w:val=\"20\"/>"),
    ));
    s.push_str(&p(
        "Caption",
        "caption",
        "<w:spacing w:after=\"200\"/>",
        &format!("{sans}<w:color w:val=\"555555\"/><w:sz w:val=\"17\"/>"),
    ));
    s.push_str(&p(
        "Note",
        "Note",
        "",
        "<w:i/><w:color w:val=\"666666\"/><w:sz w:val=\"17\"/>",
    ));
    s.push_str(&p(
        "Quote",
        "Quote",
        "<w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"8\" w:color=\"1D4ED8\"/></w:pBdr><w:ind w:left=\"220\"/>",
        &format!("{sans}<w:sz w:val=\"24\"/>"),
    ));
    s.push_str(&p(
        "CodeBlock",
        "Code Block",
        "<w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F4F4F4\"/>",
        &format!("{mono}<w:sz w:val=\"18\"/>"),
    ));
    s.push_str(&p(
        "ListParagraph",
        "List Paragraph",
        "<w:spacing w:after=\"40\"/><w:ind w:left=\"720\"/>",
        "",
    ));
    s.push_str(&p(
        "TableText",
        "Table Text",
        "<w:spacing w:after=\"0\"/>",
        "<w:sz w:val=\"19\"/>",
    ));
    s.push_str(&format!(
        "<w:style w:type=\"character\" w:styleId=\"CodeChar\"><w:name w:val=\"Code\"/><w:rPr>{mono}<w:sz w:val=\"19\"/></w:rPr></w:style>\
<w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:rPr><w:color w:val=\"1D4ED8\"/><w:u w:val=\"single\"/></w:rPr></w:style>\
<w:style w:type=\"table\" w:styleId=\"ReportTable\"><w:name w:val=\"Report Table\"/><w:tblPr><w:tblCellMar><w:left w:w=\"90\" w:type=\"dxa\"/><w:right w:w=\"90\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>"
    ));
    s.push_str("</w:styles>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::TableText;
    use crate::report_pdf::html_nodes;

    /// The entries of a zip, as `zip` wrote them: (name, inflated data).
    fn unzip(b: &[u8]) -> Vec<(String, Vec<u8>)> {
        use std::io::Read;
        let mut out = Vec::new();
        let mut i = 0;
        while i + 30 <= b.len() && b[i..i + 4] == 0x0403_4b50u32.to_le_bytes() {
            let u16_at = |k: usize| u16::from_le_bytes([b[k], b[k + 1]]) as usize;
            let u32_at = |k: usize| u32::from_le_bytes(b[k..k + 4].try_into().unwrap()) as usize;
            let (packed, n, extra) = (u32_at(i + 18), u16_at(i + 26), u16_at(i + 28));
            let name = String::from_utf8(b[i + 30..i + 30 + n].to_vec()).unwrap();
            let start = i + 30 + n + extra;
            let mut data = Vec::new();
            flate2::read::DeflateDecoder::new(&b[start..start + packed])
                .read_to_end(&mut data)
                .unwrap();
            assert_eq!(crc32fast::hash(&data), u32_at(i + 14) as u32, "{name}");
            out.push((name, data));
            i = start + packed;
        }
        out
    }

    #[test]
    fn writes_a_word_document() {
        let chart = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"26\"><text x=\"4\" y=\"18\">Title</text></svg><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"600\" height=\"200\"><rect width=\"100\" height=\"50\" fill=\"#123456\"/></svg>";
        let doc = Doc {
            title: "Churn <review> & more".into(),
            author: Some("Ana".into()),
            date: Some("2026-12-06".into()),
            r#abstract: Some("Short.".into()),
            paper: "us-letter".into(),
            blocks: vec![
                Block::Part("Results".into()),
                Block::Prose(
                    None,
                    html_nodes("<p>See <a href=\"#fig-a\">Figure 1</a>, <a href=\"https://example.com/x?a=1&amp;b=2\">a link</a> and <strong>bold <em>both</em></strong>.</p><ul><li>one</li><li>two</li></ul><ol><li>first</li></ol><pre data-raw=\"typst\" hidden><code>#pagebreak()</code></pre><pre><code>SELECT 1;\nSELECT 2;</code></pre>"),
                ),
                Block::Figure { svg: chart.into(), caption: html_nodes("<p><strong>Figure 1.</strong> Cap</p>"), name: Some("fig-a".into()), kpi: false },
                Block::Figure { svg: chart.into(), caption: vec![], name: None, kpi: true },
                Block::Figure { svg: chart.into(), caption: vec![], name: None, kpi: true },
                Block::Section("Numbers".into()),
                Block::Table {
                    text: TableText { heads: vec!["Row".into(), "N".into()], numeric: vec![false, true], rows: vec![vec!["a".into(), "1".into()]], totals: Some(vec!["".into(), "1".into()]) },
                    name: Some("tbl-n".into()),
                },
                Block::Callout { kind: "warning".into(), title: Some("Mind".into()), nodes: html_nodes("<p>Careful.</p>") },
                Block::Appendix("Appendix A: Data".into()),
                Block::Section("Sources".into()),
                Block::Note("Region: EU".into()),
            ],
            ..Default::default()
        };
        let bytes = docx(&doc).expect("a docx");
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let files = unzip(&bytes);
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        for want in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/document.xml",
            "word/_rels/document.xml.rels",
            "word/styles.xml",
            "word/numbering.xml",
            "word/media/fig1.png",
            "word/media/fig3.png",
        ] {
            assert!(names.contains(&want), "{want} in {names:?}");
        }
        let get = |n: &str| {
            String::from_utf8(files.iter().find(|(f, _)| f == n).unwrap().1.clone()).unwrap()
        };
        let d = get("word/document.xml");
        assert!(d.contains("Churn &lt;review&gt; &amp; more"));
        assert!(
            d.contains(">1 Results<") && d.contains(">1.1 Numbers<"),
            "numbered"
        );
        assert!(
            d.contains(">Appendix A: Data<")
                && d.contains(">Sources<")
                && !d.contains("1.2 Sources")
        );
        assert!(
            d.contains("w:anchor=\"fig_a\"")
                && d.contains("w:name=\"fig_a\"")
                && d.contains("w:name=\"tbl_n\"")
        );
        assert!(d.contains("<w:b/><w:i/>") && d.contains("SELECT 2;") && !d.contains("pagebreak"));
        assert!(d.contains("w:fill=\"FDF3E7\"") && d.contains(">Mind<"));
        assert!(d.contains("<w:tblHeader/>") && d.contains("<w:jc w:val=\"right\"/>"));
        assert!(d.contains("<w:pgSz w:w=\"12240\" w:h=\"15840\"/>"));
        // a well-formed document (the tags balance)
        assert_eq!(
            d.matches("<w:p>").count() + d.matches("<w:p ").count(),
            d.matches("</w:p>").count()
        );
        let rels = get("word/_rels/document.xml.rels");
        assert!(
            rels.contains("Target=\"https://example.com/x?a=1&amp;b=2\" TargetMode=\"External\"")
        );
        assert!(rels.contains("Target=\"media/fig1.png\""));
        assert_eq!(
            &files
                .iter()
                .find(|(n, _)| n == "word/media/fig1.png")
                .unwrap()
                .1[..4],
            b"\x89PNG"
        );
        assert!(get("word/numbering.xml").contains("w:numId=\"2\""));
        // a part and an appendix: a contents field, which Word fills in
        assert!(get("word/settings.xml").contains("updateFields") && d.contains(" TOC \\o"));
    }
}
