//! `dashboard template from deck.pptx -o brand.potx` (#1530): a deck whose
//! look is drawn slide by slide (bands, panels, logos, photo areas on
//! mostly empty layouts) as a template with real layouts.
//!
//! Each slide's look is what it shows that isn't its content: the shapes
//! without text, small pictures (logos), lines, groups without text — its
//! own and its layout's — and its background. Slides with the same look
//! share a layout; each layout gets that look, copied, and placeholders
//! where its slides hold their content: a title (in the slides' title
//! size, weight, colour and face), a subtitle on the title slide, the text
//! area, a picture where the slides show a large one, a number where
//! section slides show one. Layouts are named as PowerPoint names its own
//! (Title Slide, Section Header, Title and Content, Title Only, Picture
//! with Caption, Closing). The slides, the old layouts and whatever only
//! they used are left out; one master stays per look.

use crate::report_import::{nested_at, paras_of, xfrm, Para};
use crate::report_pptx::{attr, element_at, elements, resolve_part, start_tag, unzip};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const EMU: f64 = 914_400.0;
const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_LAYOUT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout";
const REL_MASTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster";
const CT_LAYOUT: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml";

type Rect = (f64, f64, f64, f64);

/// What `template from` made: the template, its layouts with the slides
/// each came from, and notes (slides whose look stayed their own, …).
pub struct FromTemplate {
    pub potx: Vec<u8>,
    /// (layout name, the slides on it, 1-based)
    pub layouts: Vec<(String, Vec<usize>)>,
    /// each shown slide's layout, by slide number
    pub slide_layout: BTreeMap<usize, String>,
    pub notes: Vec<String>,
}

/// A text box on a slide: where, and how its first lines are set.
#[derive(Clone, Debug, Default)]
struct TextBox {
    rect: Rect,
    size: f64,
    bold: bool,
    color: Option<String>,
    face: Option<String>,
    chars: usize,
    /// a bare number ("01", "3")
    number: bool,
    /// a date ("02/11/2026")
    date: bool,
}

/// A shape of the look: its XML, the part its relationships are in, its
/// place and what makes it the same as another slide's.
#[derive(Clone, Debug)]
struct Deco {
    xml: String,
    part: String,
    key: String,
}

#[derive(Debug, Default)]
struct Look {
    n: usize,
    layout: String,
    /// its background: (key, the part it's in, its `p:bg`)
    bg: Option<(String, String, String)>,
    deco: Vec<Deco>,
    title: Option<TextBox>,
    sub: Option<TextBox>,
    body: Vec<TextBox>,
    pics: Vec<Rect>,
}

impl Look {
    fn key(&self) -> String {
        let mut k: Vec<&str> = self.deco.iter().map(|d| d.key.as_str()).collect();
        k.sort_unstable();
        k.dedup();
        // a section slide numbers itself: never on one layout with the others
        format!(
            "{}|{}|{}",
            self.bg.as_ref().map_or("", |(x, _, _)| x.as_str()),
            k.join(";"),
            self.section()
        )
    }
    fn number(&self) -> Option<&TextBox> {
        // its size may be the placeholder's (inherited, not on the slide)
        self.body.iter().find(|t| t.number)
    }
    /// A section slide: a large title (or a big number) and little text.
    fn section(&self) -> bool {
        let text: usize = self
            .body
            .iter()
            .filter(|t| !t.number)
            .map(|t| t.chars)
            .sum();
        (self.number().is_some() && text < 300)
            || (self.title.as_ref().is_some_and(|t| t.size >= 36.0)
                && text < 160
                && self.pics.is_empty())
    }
}

struct Pkg {
    parts: Vec<(String, Vec<u8>)>,
    w: f64,
    h: f64,
}

impl Pkg {
    fn text(&self, name: &str) -> Option<String> {
        self.parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
    }
    fn bytes(&self, name: &str) -> Option<&[u8]> {
        self.parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| d.as_slice())
    }
    fn rels_name(part: &str) -> String {
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        format!("{dir}/_rels/{file}.rels")
    }
    /// A part's relationships: (Id, Type, resolved target, external).
    fn rels(&self, part: &str) -> Vec<(String, String, String, bool)> {
        let dir = part.rsplit_once('/').map_or("", |(d, _)| d);
        self.text(&Self::rels_name(part))
            .map(|r| {
                elements(&r, "Relationship")
                    .filter_map(|el| {
                        let ext = attr(el, "TargetMode") == Some("External");
                        let t = attr(el, "Target")?;
                        Some((
                            attr(el, "Id")?.to_string(),
                            attr(el, "Type").unwrap_or("").to_string(),
                            if ext {
                                t.to_string()
                            } else {
                                resolve_part(dir, t)
                            },
                            ext,
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    fn rel_of(&self, part: &str, ty: &str) -> Option<String> {
        self.rels(part).into_iter().find(|r| r.1 == ty).map(|r| r.2)
    }
}

/// A small, stable hash (FNV-1a) of bytes.
fn fnv(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for x in b {
        h ^= *x as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The direct children of a shape tree: (tag, element).
fn children(tree: &str) -> Vec<(&'static str, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    loop {
        let next = ["p:sp", "p:pic", "p:grpSp", "p:graphicFrame", "p:cxnSp"]
            .iter()
            .filter_map(|t| nested_at(tree, t, from).map(|(a, b)| (a, b, *t)))
            .min_by_key(|x| x.0);
        let Some((a, b, tag)) = next else { break };
        out.push((tag, &tree[a..b]));
        from = b;
    }
    out
}

/// A part's shape tree, past its own start tag.
fn tree_of(xml: &str) -> &str {
    let t = nested_at(xml, "p:spTree", 0).map_or("", |(a, b)| &xml[a..b]);
    t.find('>').map_or("", |i| &t[i + 1..])
}

/// The text of a shape (all its runs), trimmed.
fn plain(paras: &[Para]) -> String {
    paras
        .iter()
        .map(|p| p.plain.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A text box from a shape with text.
fn text_box(el: &str, rect: Rect, paras: &[Para]) -> TextBox {
    let first = paras.iter().find(|p| !p.plain.trim().is_empty());
    let size = paras.iter().map(|p| p.size).fold(0.0, f64::max);
    let t = plain(paras);
    let face = start_tag(el, "a:latin")
        .and_then(|t| attr(t, "typeface"))
        .filter(|f| !f.starts_with('+'))
        .map(str::to_string);
    TextBox {
        rect,
        size: if size > 0.0 { size } else { 18.0 },
        bold: first.is_some_and(|p| p.bold),
        color: first.and_then(|p| p.color.clone()),
        face,
        chars: t.chars().count(),
        number: !t.is_empty() && t.len() <= 3 && t.chars().all(|c| c.is_ascii_digit()),
        date: t.len() <= 12
            && t.chars().filter(|c| c.is_ascii_digit()).count() >= 4
            && t.chars().all(|c| c.is_ascii_digit() || "./- ".contains(c)),
    }
}

/// Whether a shape without text shows anything: a fill, a line, or a
/// theme style that draws one.
fn visible(el: &str) -> bool {
    let sp = element_at(el, "p:spPr", 0).map_or("", |(a, b)| &el[a..b]);
    let (fill, line) = sp.split_once("<a:ln").unwrap_or((sp, ""));
    let filled = ["<a:solidFill", "<a:gradFill", "<a:blipFill", "<a:pattFill"]
        .iter()
        .any(|f| fill.contains(f));
    let lined = !line.is_empty() && !line.contains("<a:noFill");
    filled || lined || el.contains("<p:style>")
}

/// The colour a shape is filled with, for its key.
fn fill_key(el: &str) -> String {
    let sp = element_at(el, "p:spPr", 0).map_or("", |(a, b)| &el[a..b]);
    let head = sp.split("<a:ln").next().unwrap_or(sp);
    ["a:srgbClr", "a:schemeClr"]
        .iter()
        .find_map(|t| start_tag(head, t).and_then(|x| attr(x, "val")))
        .unwrap_or("")
        .to_string()
}

impl Pkg {
    /// The look and the content of one slide.
    fn look(&self, n: usize, part: &str) -> Option<Look> {
        let xml = self.text(part)?;
        let layout = self.rel_of(part, REL_LAYOUT).unwrap_or_default();
        let mut look = Look {
            n,
            layout: layout.clone(),
            ..Default::default()
        };
        // the background: the slide's, else its layout's
        for p in [part, layout.as_str()] {
            if let Some(x) = self.text(p) {
                if let Some((a, b)) = element_at(&x, "p:bg", 0) {
                    let bg = x[a..b].to_string();
                    look.bg = Some((format!("{:x}", fnv(bg.as_bytes())), p.to_string(), bg));
                    break;
                }
            }
        }
        let area = self.w * self.h;
        // its layout's own shapes (not placeholders) are on the slide too
        if let Some(lx) = self.text(&layout) {
            for (tag, el) in children(tree_of(&lx)) {
                if start_tag(el, "p:ph").is_some() {
                    continue;
                }
                self.deco_of(tag, el, &layout, &mut look, area, true);
            }
        }
        for (tag, el) in children(tree_of(&xml)) {
            let Some(rect) = xfrm(el) else {
                continue;
            };
            match tag {
                "p:sp" => {
                    let ph = start_tag(el, "p:ph");
                    let paras = paras_of(el);
                    if plain(&paras).is_empty() {
                        if ph.is_none() {
                            self.deco_of(tag, el, part, &mut look, area, false);
                        }
                        continue;
                    }
                    let kind = ph.map(|t| attr(t, "type").unwrap_or("body"));
                    if matches!(kind, Some("sldNum" | "ftr" | "dt")) {
                        continue;
                    }
                    let tb = text_box(el, rect, &paras);
                    match kind {
                        Some("title" | "ctrTitle") if !tb.number => look.title = Some(tb),
                        Some("subTitle") if !tb.date => look.sub = Some(tb),
                        _ => look.body.push(tb),
                    }
                }
                "p:pic" => {
                    if rect.2 * rect.3 < area * 0.06 {
                        self.deco_of(tag, el, part, &mut look, area, false);
                    } else {
                        look.pics.push(rect);
                    }
                }
                "p:grpSp" => {
                    if el.contains("<a:t>") || el.contains("<a:t ") {
                        let tb = TextBox {
                            rect,
                            size: 14.0,
                            chars: 200,
                            ..Default::default()
                        };
                        look.body.push(tb);
                    } else {
                        self.deco_of(tag, el, part, &mut look, area, false);
                    }
                }
                "p:cxnSp" => self.deco_of(tag, el, part, &mut look, area, false),
                _ => look.body.push(TextBox {
                    rect,
                    size: 14.0,
                    chars: 200,
                    ..Default::default()
                }),
            }
        }
        // no title placeholder: the largest text in the slide's top half
        if look.title.is_none() {
            let top = look
                .body
                .iter()
                .enumerate()
                .filter(|(_, t)| !t.number && t.rect.1 < self.h * 0.5 && t.chars <= 120)
                .max_by(|a, b| a.1.size.partial_cmp(&b.1.size).unwrap());
            if let Some((i, _)) = top {
                look.title = Some(look.body.remove(i));
            }
        }
        Some(look)
    }

    /// A shape of the look, with its key (from its layout: kept as it is).
    fn deco_of(
        &self,
        tag: &str,
        el: &str,
        part: &str,
        look: &mut Look,
        _area: f64,
        from_layout: bool,
    ) {
        if tag == "p:sp" && !visible(el) {
            return;
        }
        let rect = xfrm(el).unwrap_or((0.0, 0.0, 0.0, 0.0));
        let r = |v: f64| (v * 10.0).round() as i64;
        let what = if tag == "p:pic" {
            // the same picture: its bytes
            let rid = start_tag(el, "a:blip").and_then(|t| attr(t, "r:embed"));
            let target = rid.and_then(|rid| {
                self.rels(part)
                    .into_iter()
                    .find(|x| x.0 == rid)
                    .map(|x| x.2)
            });
            format!("{:x}", target.and_then(|t| self.bytes(&t)).map_or(0, fnv))
        } else if tag == "p:sp" {
            let geom = start_tag(el, "a:prstGeom")
                .and_then(|t| attr(t, "prst"))
                .unwrap_or("cust");
            format!("{geom}:{}", fill_key(el))
        } else {
            format!("{:x}", fnv(el.as_bytes()))
        };
        let key = format!(
            "{}{tag}@{},{},{},{}:{what}",
            if from_layout { "L" } else { "" },
            r(rect.0),
            r(rect.1),
            r(rect.2),
            r(rect.3)
        );
        look.deco.push(Deco {
            xml: el.to_string(),
            part: part.to_string(),
            key,
        });
    }
}

/// A placeholder in a layout.
fn placeholder(
    id: usize,
    name: &str,
    ph: &str,
    rect: Rect,
    tb: Option<&TextBox>,
    prompt: &str,
    anchor: &str,
) -> String {
    let e = |v: f64| (v * EMU).round() as i64;
    let rpr = tb
        .map(|t| {
            let mut a = format!(" sz=\"{}\"", (t.size * 100.0).round() as i64);
            if t.bold {
                a.push_str(" b=\"1\"");
            }
            let fill = t
                .color
                .as_deref()
                .map(|c| format!("<a:solidFill><a:srgbClr val=\"{c}\"/></a:solidFill>"))
                .unwrap_or_default();
            let face = t
                .face
                .as_deref()
                .map(|f| format!("<a:latin typeface=\"{}\"/>", crate::format::escape_xml(f)))
                .unwrap_or_default();
            format!("<a:defRPr{a}>{fill}{face}</a:defRPr>")
        })
        .unwrap_or_default();
    // the deck's own text has no bullets where its master's body has them
    let rpr = format!("<a:lvl1pPr marL=\"0\" indent=\"0\"><a:buNone/>{rpr}</a:lvl1pPr>");
    let wrap = if name == "Number" || name == "Date" {
        " wrap=\"none\""
    } else {
        ""
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{name}\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>{ph}</p:nvPr></p:nvSpPr>\
<p:spPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm></p:spPr>\
<p:txBody><a:bodyPr anchor=\"{anchor}\"{wrap}><a:normAutofit/></a:bodyPr><a:lstStyle>{rpr}</a:lstStyle><a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{prompt}</a:t></a:r></a:p></p:txBody></p:sp>",
        e(rect.0),
        e(rect.1),
        e(rect.2),
        e(rect.3)
    )
}

/// The union of rectangles.
fn union(rs: &[Rect]) -> Option<Rect> {
    let mut it = rs.iter();
    let f = *it.next()?;
    let (mut x0, mut y0, mut x1, mut y1) = (f.0, f.1, f.0 + f.2, f.1 + f.3);
    for r in it {
        x0 = x0.min(r.0);
        y0 = y0.min(r.1);
        x1 = x1.max(r.0 + r.2);
        y1 = y1.max(r.1 + r.3);
    }
    Some((x0, y0, x1 - x0, y1 - y0))
}

/// Give every `p:cNvPr` in `xml` a new id from `next`.
fn renumber(xml: &str, next: &mut usize) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut from = 0;
    while let Some(i) = xml[from..].find("<p:cNvPr ") {
        let at = from + i;
        let end = at + xml[at..].find('>').unwrap_or(0);
        let tag = &xml[at..=end];
        out.push_str(&xml[from..at]);
        match attr(tag, "id") {
            Some(old) => {
                out.push_str(&tag.replacen(&format!("id=\"{old}\""), &format!("id=\"{next}\""), 1));
                *next += 1;
            }
            None => out.push_str(tag),
        }
        from = end + 1;
    }
    out.push_str(&xml[from..]);
    out
}

/// The `r:…="rIdN"` references of an element.
fn rel_refs(xml: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for key in ["r:embed=\"", "r:link=\"", "r:id=\"", "r:pict=\""] {
        let mut from = 0;
        while let Some(i) = xml[from..].find(key) {
            let a = from + i + key.len();
            if let Some(j) = xml[a..].find('"') {
                out.insert(xml[a..a + j].to_string());
                from = a + j;
            } else {
                break;
            }
        }
    }
    out
}

/// A part's path relative to `ppt/slideLayouts/`.
fn from_layouts(target: &str) -> String {
    match target.strip_prefix("ppt/") {
        Some(rest) => format!("../{rest}"),
        None => format!("../../{target}"),
    }
}

/// Build the template (see the module docs).
pub fn template_from(pptx: &[u8]) -> Result<FromTemplate, String> {
    // (a source stored in the deck stays there, #1597)
    let parts = crate::report_source::strip(unzip(pptx)?);
    let mut pkg = Pkg {
        parts,
        w: 10.0,
        h: 5.625,
    };
    let pres = pkg
        .text("ppt/presentation.xml")
        .ok_or("not a PowerPoint file (no ppt/presentation.xml)")?;
    if let Some(t) = start_tag(&pres, "p:sldSz") {
        let d = |k: &str| {
            attr(t, k)
                .and_then(|v| v.parse::<f64>().ok())
                .map(|v| v / EMU)
        };
        pkg.w = d("cx").unwrap_or(10.0);
        pkg.h = d("cy").unwrap_or(5.625);
    }
    let prels = pkg.rels("ppt/presentation.xml");
    let order: Vec<String> = elements(&pres, "p:sldId")
        .filter_map(|el| {
            let rid = attr(el, "r:id")?;
            prels.iter().find(|r| r.0 == rid).map(|r| r.2.clone())
        })
        .collect();
    let mut notes = Vec::new();
    let mut looks: Vec<Look> = Vec::new();
    for (k, part) in order.iter().enumerate() {
        let n = k + 1;
        let Some(x) = pkg.text(part) else { continue };
        if start_tag(&x, "p:sld").and_then(|t| attr(t, "show")) == Some("0") {
            notes.push(format!("slide {n}: hidden — left out"));
            continue;
        }
        if let Some(l) = pkg.look(n, part) {
            looks.push(l);
        }
    }
    if looks.is_empty() {
        return Err("the deck has no slides".into());
    }
    let first = looks.first().map(|l| l.n).unwrap_or(1);
    let last = looks.last().map(|l| l.n).unwrap_or(1);
    // slides with one look share a layout
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, l) in looks.iter().enumerate() {
        let k = l.key();
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, v)) => v.push(i),
            None => groups.push((k, vec![i])),
        }
    }
    // a look of its own (one slide) becomes a layout only for the title
    // slide, the closing slide or a section; the others go to the layout
    // whose look is closest
    let keep = |g: &Vec<usize>| {
        g.len() > 1
            || g.iter()
                .any(|&i| looks[i].n == first || looks[i].n == last || looks[i].section())
    };
    let kept: Vec<Vec<usize>> = groups
        .iter()
        .filter(|(_, g)| keep(g))
        .map(|(_, g)| g.clone())
        .collect();
    let mut kept = if kept.is_empty() {
        vec![(0..looks.len()).collect()]
    } else {
        kept
    };
    for (_, g) in groups.iter().filter(|(_, g)| !keep(g)) {
        for &i in g {
            let mine: BTreeSet<&str> = looks[i].deco.iter().map(|d| d.key.as_str()).collect();
            let best = kept
                .iter()
                .enumerate()
                .max_by_key(|(_, kg)| {
                    let theirs: BTreeSet<&str> =
                        looks[kg[0]].deco.iter().map(|d| d.key.as_str()).collect();
                    mine.intersection(&theirs).count()
                })
                .map(|(j, _)| j)
                .unwrap_or(0);
            notes.push(format!(
                "slide {}: a look of its own — put on the layout of slide {}",
                looks[i].n, looks[kept[best][0]].n
            ));
            kept[best].push(i);
        }
    }
    // names
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut named: Vec<(String, Vec<usize>)> = Vec::new();
    for g in &kept {
        let ls: Vec<&Look> = g.iter().map(|&i| &looks[i]).collect();
        let rep = ls[0];
        let has_pic = ls.iter().filter(|l| !l.pics.is_empty()).count() * 2 >= ls.len();
        let has_body = ls.iter().any(|l| l.body.iter().any(|t| !t.number));
        let base = if ls.iter().any(|l| l.n == first) {
            "Title Slide"
        } else if ls.len() == 1 && rep.n == last && last != first {
            "Closing"
        } else if ls.iter().filter(|l| l.section()).count() * 2 > ls.len() {
            "Section Header"
        } else if has_pic {
            "Picture with Caption"
        } else if has_body {
            "Title and Content"
        } else {
            "Title Only"
        };
        let c = used.entry(base.to_string()).or_insert(0);
        *c += 1;
        let name = if *c == 1 {
            base.to_string()
        } else {
            format!("{base} {c}")
        };
        named.push((name, g.clone()));
    }
    let potx = build(&pkg, &looks, &named, first)?;
    let mut slide_layout = BTreeMap::new();
    for (name, g) in &named {
        for &i in g {
            slide_layout.insert(looks[i].n, name.clone());
        }
    }
    Ok(FromTemplate {
        potx,
        layouts: named
            .iter()
            .map(|(n, g)| {
                let mut s: Vec<usize> = g.iter().map(|&i| looks[i].n).collect();
                s.sort_unstable();
                (n.clone(), s)
            })
            .collect(),
        slide_layout,
        notes,
    })
}

/// The package: the deck without its slides and old layouts, with the
/// layouts made from its looks.
fn build(
    pkg: &Pkg,
    looks: &[Look],
    named: &[(String, Vec<usize>)],
    first: usize,
) -> Result<Vec<u8>, String> {
    let (w, h) = (pkg.w, pkg.h);
    let mut files: BTreeMap<String, Vec<u8>> = pkg.parts.iter().cloned().collect();
    // the new layouts: (part, xml, rels, master)
    let mut new_layouts: Vec<(String, String, String, String)> = Vec::new();
    for (k, (name, g)) in named.iter().enumerate() {
        let ls: Vec<&Look> = g.iter().map(|&i| &looks[i]).collect();
        let rep = ls[0];
        let master = pkg
            .rel_of(&rep.layout, REL_MASTER)
            .unwrap_or_else(|| "ppt/slideMasters/slideMaster1.xml".into());
        let mut rels: Vec<String> = vec![format!(
            "<Relationship Id=\"rId1\" Type=\"{REL_MASTER}\" Target=\"{}\"/>",
            from_layouts(&master)
        )];
        let mut next_rel = 2;
        let mut next_id = 2;
        let mut body = String::new();
        // copy an element: its ids renumbered, its relationships brought along
        let copy = |xml: &str,
                    part: &str,
                    rels: &mut Vec<String>,
                    next_rel: &mut usize,
                    next_id: &mut usize|
         -> String {
            let mut x = renumber(xml, next_id);
            let src = pkg.rels(part);
            for rid in rel_refs(xml) {
                if let Some((_, ty, target, ext)) = src.iter().find(|r| r.0 == rid) {
                    let new = format!("rIdT{next_rel}");
                    *next_rel += 1;
                    let (t, mode) = if *ext {
                        (target.clone(), " TargetMode=\"External\"")
                    } else {
                        (from_layouts(target), "")
                    };
                    rels.push(format!(
                        "<Relationship Id=\"{new}\" Type=\"{ty}\" Target=\"{}\"{mode}/>",
                        crate::format::escape_xml(&t)
                    ));
                    for key in ["r:embed", "r:link", "r:id", "r:pict"] {
                        x = x.replace(&format!("{key}=\"{rid}\""), &format!("{key}=\"{new}\""));
                    }
                }
            }
            x
        };
        // the background
        let bg = rep
            .bg
            .as_ref()
            .map(|(_, part, xml)| copy(xml, part, &mut rels, &mut next_rel, &mut next_id));
        // the look
        let mut seen = BTreeSet::new();
        for d in &rep.deco {
            if seen.insert(d.key.clone()) {
                body.push_str(&copy(
                    &d.xml,
                    &d.part,
                    &mut rels,
                    &mut next_rel,
                    &mut next_id,
                ));
            }
        }
        // the placeholders, where its slides hold their content
        let title_slide = ls.iter().any(|l| l.n == first);
        let title = ls.iter().find_map(|l| l.title.clone());
        // tall enough for its text (a box on the slide grows with it)
        let title_rect = title
            .as_ref()
            .map_or((w * 0.07, h * 0.06, w * 0.86, h * 0.14), |t| {
                let lines = (t.chars as f64 * t.size * 0.55 / 72.0 / t.rect.2.max(0.5))
                    .ceil()
                    .max(1.0);
                (
                    t.rect.0,
                    t.rect.1,
                    t.rect.2,
                    t.rect.3.max(lines * t.size * 1.2 / 72.0),
                )
            });
        let ty = if title_slide { "ctrTitle" } else { "title" };
        body.push_str(&placeholder(
            next_id,
            "Title",
            &format!("<p:ph type=\"{ty}\"/>"),
            title_rect,
            title.as_ref(),
            "Click to edit the title",
            if title_slide { "b" } else { "t" },
        ));
        next_id += 1;
        let mut idx = 1;
        if title_slide {
            // the subtitle: its placeholder, else the text nearest below the title
            let below = |l: &Look| {
                l.body
                    .iter()
                    .filter(|t| !t.number && !t.date && t.rect.1 >= title_rect.1)
                    .min_by(|a, b| a.rect.1.partial_cmp(&b.rect.1).unwrap())
                    .cloned()
            };
            let sub = ls.iter().find_map(|l| l.sub.clone().or_else(|| below(l)));
            let r = sub.as_ref().map_or(
                (
                    title_rect.0,
                    title_rect.1 + title_rect.3 + 0.1,
                    title_rect.2,
                    h * 0.1,
                ),
                |t| t.rect,
            );
            body.push_str(&placeholder(
                next_id,
                "Subtitle",
                &format!("<p:ph type=\"subTitle\" idx=\"{idx}\"/>"),
                r,
                sub.as_ref(),
                "Click to edit the subtitle",
                "t",
            ));
            next_id += 1;
            idx += 1;
            if let Some(d) = ls
                .iter()
                .find_map(|l| l.body.iter().find(|t| t.date).cloned())
            {
                body.push_str(&placeholder(
                    next_id,
                    "Date",
                    &format!("<p:ph type=\"dt\" sz=\"half\" idx=\"{idx}\"/>"),
                    d.rect,
                    Some(&d),
                    "01/01/2026",
                    "ctr",
                ));
                next_id += 1;
                idx += 1;
            }
            if let Some(p) = ls.iter().find_map(|l| {
                l.pics
                    .iter()
                    .copied()
                    .max_by(|a, b| (a.2 * a.3).partial_cmp(&(b.2 * b.3)).unwrap())
            }) {
                body.push_str(&placeholder(
                    next_id,
                    "Picture",
                    &format!("<p:ph type=\"pic\" idx=\"{idx}\"/>"),
                    p,
                    None,
                    "Picture",
                    "ctr",
                ));
                next_id += 1;
            }
        } else {
            // a section's number
            if let Some(mut num) = ls.iter().find_map(|l| l.number().cloned()) {
                // its size inherited (not on the slide): as large as its box
                if num.size <= 18.0 {
                    num.size = (num.rect.3 * 72.0 * 0.8).clamp(28.0, 96.0);
                    num.bold = true;
                }
                body.push_str(&placeholder(
                    next_id,
                    "Number",
                    &format!("<p:ph type=\"body\" sz=\"quarter\" idx=\"{idx}\"/>"),
                    (
                        num.rect.0,
                        num.rect.1,
                        num.rect.2.max(num.size / 72.0 * 1.6),
                        num.rect.3,
                    ),
                    Some(&num),
                    "01",
                    "t",
                ));
                next_id += 1;
                idx += 1;
            }
            let texts: Vec<Rect> = ls
                .iter()
                .flat_map(|l| l.body.iter().filter(|t| !t.number).map(|t| t.rect))
                .collect();
            if let Some(mut r) = union(&texts) {
                // the text area: below the title, on the slide
                let top = title_rect.1 + title_rect.3 + 0.1;
                if r.1 < top {
                    let bottom = (r.1 + r.3).max(top + 0.5);
                    r.1 = top;
                    r.3 = bottom - top;
                }
                r.0 = r.0.max(0.0);
                r.2 = r.2.min(w - r.0);
                r.3 = r.3.min(h - r.1);
                let tb = ls
                    .iter()
                    .find_map(|l| l.body.iter().find(|t| !t.number && t.chars < 200).cloned());
                body.push_str(&placeholder(
                    next_id,
                    "Text",
                    &format!("<p:ph idx=\"{idx}\"/>"),
                    r,
                    tb.as_ref(),
                    "Click to edit the text",
                    "t",
                ));
                next_id += 1;
                idx += 1;
            }
            if let Some(p) = ls.iter().find_map(|l| {
                l.pics
                    .iter()
                    .copied()
                    .max_by(|a, b| (a.2 * a.3).partial_cmp(&(b.2 * b.3)).unwrap())
            }) {
                body.push_str(&placeholder(
                    next_id,
                    "Picture",
                    &format!("<p:ph type=\"pic\" idx=\"{idx}\"/>"),
                    p,
                    None,
                    "Picture",
                    "ctr",
                ));
                next_id += 1;
            }
        }
        let _ = next_id;
        let xml = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<p:sldLayout xmlns:a=\"{A_NS}\" xmlns:r=\"{R_NS}\" xmlns:p=\"{P_NS}\" preserve=\"1\" userDrawn=\"1\">\
<p:cSld name=\"{}\">{}<p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
<p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>{body}</p:spTree></p:cSld>\
<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>",
            crate::format::escape_xml(name),
            bg.unwrap_or_default()
        );
        let rels = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}</Relationships>",
            rels.join("")
        );
        new_layouts.push((
            format!("ppt/slideLayouts/anofoxLayout{}.xml", k + 1),
            xml,
            rels,
            master,
        ));
    }
    // out: the slides, the notes, the old layouts
    files.retain(|n, _| {
        !(n.starts_with("ppt/slides/")
            || n.starts_with("ppt/notesSlides/")
            || n.starts_with("ppt/slideLayouts/")
            || n.starts_with("ppt/comments/"))
    });
    for (part, xml, rels, _) in &new_layouts {
        files.insert(part.clone(), xml.clone().into_bytes());
        files.insert(Pkg::rels_name(part), rels.clone().into_bytes());
    }
    // the masters: those the layouts use, each listing its new layouts
    let masters: BTreeSet<String> = new_layouts.iter().map(|l| l.3.clone()).collect();
    let pres = pkg.text("ppt/presentation.xml").unwrap_or_default();
    let mut max_id: u64 = 2_147_483_648;
    for t in ["p:sldMasterId", "p:sldLayoutId"] {
        for x in pkg.parts.iter().filter(|(n, _)| n.ends_with(".xml")) {
            let s = String::from_utf8_lossy(&x.1);
            for el in elements(&s, t) {
                if let Some(v) = attr(el, "id").and_then(|v| v.parse::<u64>().ok()) {
                    max_id = max_id.max(v);
                }
            }
        }
    }
    let mut next_layout_id = max_id + 1;
    for m in &masters {
        let mut xml = pkg.text(m).unwrap_or_default();
        let mine: Vec<&(String, String, String, String)> =
            new_layouts.iter().filter(|l| &l.3 == m).collect();
        let list: String = mine
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let id = next_layout_id;
                next_layout_id += 1;
                format!("<p:sldLayoutId id=\"{id}\" r:id=\"rIdAnofoxL{}\"/>", i + 1)
            })
            .collect();
        let list = format!("<p:sldLayoutIdLst>{list}</p:sldLayoutIdLst>");
        xml = match element_at(&xml, "p:sldLayoutIdLst", 0) {
            Some((a, b)) => format!("{}{list}{}", &xml[..a], &xml[b..]),
            None => match xml.find("</p:cSld>") {
                Some(i) => format!("{}{list}{}", &xml[..i + 9], &xml[i + 9..]),
                None => xml,
            },
        };
        files.insert(m.clone(), xml.into_bytes());
        let rname = Pkg::rels_name(m);
        let rels = pkg.text(&rname).unwrap_or_default();
        let mut rels = crate::report_pptx::retain(&rels, "Relationship", |el| {
            attr(el, "Type") != Some(REL_LAYOUT)
        });
        let add: String = mine
            .iter()
            .enumerate()
            .map(|(i, l)| {
                format!(
                    "<Relationship Id=\"rIdAnofoxL{}\" Type=\"{REL_LAYOUT}\" Target=\"../slideLayouts/{}\"/>",
                    i + 1,
                    l.0.rsplit('/').next().unwrap_or("")
                )
            })
            .collect();
        if let Some(i) = rels.rfind("</Relationships>") {
            rels.insert_str(i, &add);
        }
        files.insert(rname, rels.into_bytes());
    }
    // the presentation: no slides, only the masters in use
    let prels_name = "ppt/_rels/presentation.xml.rels".to_string();
    let prels = pkg.rels("ppt/presentation.xml");
    let gone: BTreeSet<&str> = prels
        .iter()
        .filter(|r| {
            r.2.starts_with("ppt/slides/")
                || (r.2.starts_with("ppt/slideMasters/") && !masters.contains(&r.2))
        })
        .map(|r| r.0.as_str())
        .collect();
    let mut p = crate::report_pptx::retain(&pres, "p:sldId", |_| false);
    p = crate::report_pptx::retain(&p, "p:sldMasterId", |el| {
        attr(el, "r:id").is_none_or(|r| !gone.contains(r))
    });
    p = crate::report_pptx::retain(&p, "p:custShowLst", |_| false);
    // sections list the slides
    p = crate::report_pptx::retain(&p, "p:ext", |el| !el.contains("sectionLst"));
    files.insert("ppt/presentation.xml".into(), p.into_bytes());
    let pr = pkg.text(&prels_name).unwrap_or_default();
    let pr = crate::report_pptx::retain(&pr, "Relationship", |el| {
        attr(el, "Id").is_none_or(|i| !gone.contains(i))
    });
    files.insert(prels_name, pr.into_bytes());
    // what is still reachable from the package's root
    let mut reach: BTreeSet<String> = BTreeSet::new();
    let mut todo = vec!["".to_string()];
    while let Some(part) = todo.pop() {
        let rname = if part.is_empty() {
            "_rels/.rels".to_string()
        } else {
            Pkg::rels_name(&part)
        };
        let Some(r) = files
            .get(&rname)
            .map(|b| String::from_utf8_lossy(b).into_owned())
        else {
            continue;
        };
        let dir = part.rsplit_once('/').map_or("", |(d, _)| d);
        for el in elements(&r, "Relationship") {
            if attr(el, "TargetMode") == Some("External") {
                continue;
            }
            let Some(t) = attr(el, "Target") else {
                continue;
            };
            let t = if part.is_empty() {
                t.trim_start_matches('/').to_string()
            } else {
                resolve_part(dir, t)
            };
            if files.contains_key(&t) && reach.insert(t.clone()) {
                todo.push(t);
            }
        }
    }
    files.retain(|n, _| {
        n == "[Content_Types].xml"
            || n == "_rels/.rels"
            || reach.contains(n)
            || (n.contains("/_rels/") && {
                let owner = n.replace("/_rels/", "/");
                reach.contains(owner.trim_end_matches(".rels"))
            })
    });
    // content types: the parts that are left, the new layouts, a template
    let ct = pkg.text("[Content_Types].xml").unwrap_or_default();
    let mut ct = crate::report_pptx::retain(&ct, "Override", |el| {
        attr(el, "PartName").is_some_and(|p| files.contains_key(p.trim_start_matches('/')))
    })
    .replace(
        "presentationml.presentation.main+xml",
        "presentationml.template.main+xml",
    );
    let add: String = new_layouts
        .iter()
        .map(|l| {
            format!(
                "<Override PartName=\"/{}\" ContentType=\"{CT_LAYOUT}\"/>",
                l.0
            )
        })
        .collect();
    if let Some(i) = ct.rfind("</Types>") {
        ct.insert_str(i, &add);
    }
    files.insert("[Content_Types].xml".into(), ct.into_bytes());
    let _ = h;
    let mut out: Vec<(String, Vec<u8>)> = Vec::with_capacity(files.len());
    if let Some(c) = files.remove("[Content_Types].xml") {
        out.push(("[Content_Types].xml".into(), c));
    }
    out.extend(files);
    crate::report_docx::zip(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report_pdf::{html_nodes, Block, Doc};

    /// A deck as our own export writes it: a title slide, then three
    /// slides with a band (an empty filled box: the look) under their title,
    /// and one without.
    fn deck() -> Vec<u8> {
        let band =
            "::: {#band .box .absolute left=0 top=0 width=100% height=1in fill=warning}\n:::\n";
        let c = crate::report::md_to_dashboard(band);
        let at = c.sql.find("```{=shapes}").unwrap();
        let fence = c.sql[at..c.sql[at..].find("'::MARKDOWN").unwrap() + at].replace("''", "'");
        let mut image = |_: &str| None;
        let mut o = crate::markdown_html::Opts {
            breaks: false,
            tex_text: true,
            image: &mut image,
        };
        let with_band = html_nodes(&crate::markdown_html::render(
            &format!("{fence}\n\nSome text."),
            &mut o,
        ));
        let plain = html_nodes("<p>Other text.</p>");
        let mut blocks = Vec::new();
        for (t, nodes) in [
            ("One", &with_band),
            ("Two", &with_band),
            ("Three", &with_band),
            ("Four", &plain),
        ] {
            blocks.push(Block::Part(t.into()));
            blocks.push(Block::Prose(None, nodes.clone()));
        }
        let doc = Doc {
            title: "Deck".into(),
            slides: true,
            blocks,
            ..Default::default()
        };
        crate::report_pptx::pptx(&doc).unwrap()
    }

    #[test]
    fn a_layout_per_look() {
        let t = template_from(&deck()).unwrap();
        // the title slide, the three with the band, the one without
        let names: Vec<&str> = t.layouts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names[0], "Title Slide", "{:?}", t.layouts);
        let banded = t
            .layouts
            .iter()
            .find(|(_, s)| s == &vec![2, 3, 4])
            .expect("one layout for slides 2–4");
        assert_eq!(t.slide_layout.get(&3), Some(&banded.0));
        assert_ne!(t.slide_layout.get(&5), Some(&banded.0));
        // the package: a template, no slides, the band in its layout
        let files = unzip(&t.potx).unwrap();
        let text = |n: &str| {
            files
                .iter()
                .find(|(f, _)| f == n)
                .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
        };
        assert!(
            !files.iter().any(|(n, _)| n.starts_with("ppt/slides/")),
            "no slides"
        );
        assert!(text("[Content_Types].xml")
            .unwrap()
            .contains("presentationml.template.main+xml"));
        let layout = files
            .iter()
            .filter(|(n, _)| {
                n.starts_with("ppt/slideLayouts/") && n.ends_with(".xml") && !n.contains("_rels")
            })
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
            .find(|x| x.contains(&format!("name=\"{}\"", banded.0)))
            .unwrap();
        assert!(layout.contains("<p:ph type=\"title\"/>"), "{layout}");
        assert!(layout.contains("<a:solidFill>"), "the band: {layout}");
        // it reads as a template
        let check = crate::report_pptx::template_check(&t.potx).unwrap();
        assert!(check.contains(&banded.0), "{check}");
    }
}
