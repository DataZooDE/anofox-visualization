//! `dashboard report.md deck.pptx --embed-source` (#1597): the report's
//! Markdown (with its SQL) and its `assets/` stored in the PowerPoint file,
//! so `dashboard import` gives an unchanged slide back as it was written.
//!
//! One custom XML part holds it all, base64: the source, the files it
//! names, and for each slide a fingerprint of what it shows and the part of
//! the source (the text from one heading to the next) it was made from. On
//! import a slide with its fingerprint takes its source; one edited in
//! PowerPoint is read from the slide, as from any deck.
//!
//! Only on request: whoever has the file can read the SQL. A deck used as a
//! template never hands its source on ([`strip`]).

use crate::report_docx::zip;
use crate::report_pptx::{attr, element_at, elements, resolve_part, start_tag, unzip};
use std::path::{Component, Path};

const NS: &str = "https://github.com/DataZooDE/anofox-visualization/source/1";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";

type Parts = [(String, Vec<u8>)];

/// The source stored in a deck.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Source {
    pub md: String,
    pub files: Vec<(String, Vec<u8>)>,
    /// for each slide its fingerprint and the source part it is made from
    /// (0 the front matter), `None` where that isn't known
    pub slides: Vec<(String, Option<usize>)>,
}

fn text(parts: &Parts, name: &str) -> Option<String> {
    parts
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
}

/// A part's relationships: id, target part (or address), type.
fn rels(parts: &Parts, part: &str) -> Vec<(String, String)> {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    let xml = text(parts, &format!("{dir}/_rels/{file}.rels")).unwrap_or_default();
    elements(&xml, "Relationship")
        .filter_map(|el| {
            let target = attr(el, "Target")?;
            Some((
                attr(el, "Id")?.to_string(),
                if attr(el, "TargetMode") == Some("External") {
                    target.to_string()
                } else {
                    resolve_part(dir, target)
                },
            ))
        })
        .collect()
}

/// The slides' part names in the order shown.
pub(crate) fn slide_order(parts: &Parts) -> Vec<String> {
    let pres = text(parts, "ppt/presentation.xml").unwrap_or_default();
    let rels = rels(parts, "ppt/presentation.xml");
    elements(&pres, "p:sldId")
        .filter_map(|el| {
            let id = attr(el, "r:id")?;
            rels.iter().find(|r| r.0 == id).map(|r| r.1.clone())
        })
        .collect()
}

/// FNV-1a, 64 bit: a fingerprint, no protection.
fn hash(h: u64, b: &[u8]) -> u64 {
    b.iter().fold(h, |h, c| {
        (h ^ u64::from(*c)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// What a slide shows, as a number: its shapes' places, forms and colours,
/// its text and formats, its pictures and notes, not how the XML is written
/// (a program that opens and saves the deck writes it its own way).
pub(crate) fn fingerprint(parts: &Parts, part: &str) -> String {
    let xml = text(parts, part).unwrap_or_default();
    let rels = rels(parts, part);
    let hidden = start_tag(&xml, "p:sld").and_then(|t| attr(t, "show")) == Some("0");
    let mut h = 0xcbf2_9ce4_8422_2325 ^ u64::from(hidden);
    let start = xml.find("<p:spTree").unwrap_or(0);
    let mut at = start;
    // extension lists and fields (the slide's number) are no content
    let skip = ["p:extLst", "a:extLst", "a:fld"];
    while let Some(lt) = xml[at..].find('<').map(|i| at + i) {
        let end = xml[lt..].find('>').map_or(xml.len(), |i| lt + i + 1);
        let tag = &xml[lt..end];
        let name = tag[1..]
            .split([' ', '>', '/'])
            .next()
            .unwrap_or("")
            .to_string();
        if skip.contains(&name.as_str()) && !tag.ends_with("/>") {
            if let Some((_, b)) = element_at(&xml, &name, lt) {
                at = b;
                continue;
            }
        }
        at = end;
        let mut add = |keys: &[&str]| {
            h = hash(h, name.as_bytes());
            for k in keys {
                if let Some(v) = attr(tag, k) {
                    h = hash(h, format!("{k}={v};").as_bytes());
                }
            }
        };
        match name.as_str() {
            "p:sp" | "p:pic" | "p:cxnSp" | "p:grpSp" | "p:graphicFrame" | "a:tr" | "a:tc"
            | "a:p" | "a:br" | "a:noFill" | "a:buNone" => add(&[]),
            "a:off" => add(&["x", "y"]),
            "a:ext" => add(&["cx", "cy"]),
            "a:xfrm" => add(&["rot", "flipH", "flipV"]),
            "a:prstGeom" => add(&["prst"]),
            "a:srgbClr" | "a:schemeClr" => add(&["val"]),
            "a:srcRect" => add(&["l", "t", "r", "b"]),
            "a:pPr" => add(&["lvl", "algn"]),
            "a:buAutoNum" => add(&["type", "startAt"]),
            "a:stCxn" | "a:endCxn" => add(&["id"]),
            "a:rPr" => {
                // (off is the same as not said)
                for k in ["b", "i", "strike", "u", "sz"] {
                    if let Some(v) =
                        attr(tag, k).filter(|v| !matches!(*v, "0" | "noStrike" | "none"))
                    {
                        h = hash(h, format!("{k}={v};").as_bytes());
                    }
                }
            }
            "a:t" if !tag.ends_with("/>") => {
                let to = xml[end..].find('<').map_or(xml.len(), |i| end + i);
                h = hash(h, crate::report_import::unescape(&xml[end..to]).as_bytes());
                at = to;
            }
            // a chart is its part, and what its data says (#1604)
            "c:chart" => {
                let to = attr(tag, "r:id").and_then(|id| rels.iter().find(|r| r.0 == id));
                if let Some(xml) = to.and_then(|(_, to)| text(parts, to)) {
                    h = hash(h, crate::native_chart::print(&xml).as_bytes());
                }
            }
            "a:blip" | "a:hlinkClick" => {
                let id = attr(tag, "r:embed").or_else(|| attr(tag, "r:id"));
                let to = id.and_then(|id| rels.iter().find(|r| r.0 == id));
                if let Some((_, to)) = to {
                    let data = parts.iter().find(|p| p.0 == *to);
                    h = hash(h, data.map_or(to.as_bytes(), |d| &d.1));
                }
            }
            _ => {}
        }
    }
    if let Some((_, n)) = rels.iter().find(|r| r.1.contains("notesSlides/")) {
        let xml = text(parts, n).unwrap_or_default();
        for sp in elements(&xml, "p:sp") {
            if start_tag(sp, "p:ph").and_then(|t| attr(t, "type")) == Some("body") {
                for t in elements(sp, "a:t") {
                    h = hash(h, crate::report_import::unescape(t).as_bytes());
                }
            }
        }
    }
    format!("{h:016x}")
}

/// The source cut where its slides start: the front matter with what is
/// before the first heading, then from each `#` / `##` heading to the next.
/// The headings' texts, too. Joined, the pieces are the source.
pub(crate) fn pieces(md: &str) -> (Vec<String>, Vec<String>) {
    let (mut out, mut heads) = (vec![String::new()], Vec::new());
    let (mut fence, mut depth) = (false, 0usize);
    let mut front = md.trim_start().starts_with("---");
    let mut opened = false;
    for line in md.split_inclusive('\n') {
        let t = line.trim();
        if front {
            if t == "---" {
                front = !opened;
                opened = true;
            }
        } else if t.starts_with("```") {
            fence = !fence;
        } else if !fence && t.starts_with(":::") {
            if t.trim_start_matches(':').trim().is_empty() {
                depth = depth.saturating_sub(1);
            } else {
                depth += 1;
            }
        } else if !fence && depth == 0 {
            let h = line.strip_prefix("# ").or_else(|| line.strip_prefix("## "));
            if let Some(h) = h {
                heads.push(h.trim().split(" {").next().unwrap_or("").to_string());
                out.push(String::new());
            }
        }
        if let Some(p) = out.last_mut() {
            p.push_str(line);
        }
    }
    (out, heads)
}

/// Whether the document's headings are the source's, one for one (what the
/// compiler adds at the end, as the notes, aside).
pub(crate) fn same_heads(source: &[String], doc: &[String]) -> bool {
    let bare = |t: &str| -> String { t.chars().filter(|c| c.is_alphanumeric()).collect() };
    doc.len() >= source.len() && source.iter().zip(doc).all(|(a, b)| bare(a) == bare(b))
}

/// Whether a stored file may be written under this name: in `assets/`, or a
/// bibliography or style next to the report; never out of the folder.
fn name_ok(name: &str) -> bool {
    let p = Path::new(name);
    let plain = !name.is_empty()
        && !name.contains(['\\', ':', '\0'])
        && p.components().all(|c| matches!(c, Component::Normal(_)));
    let ext = p
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    plain
        && if name.starts_with("assets/") {
            matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp"
            )
        } else {
            p.components().count() == 1 && matches!(ext.as_str(), "bib" | "yaml" | "yml" | "csl")
        }
}

/// The files the source names, read from its folder.
pub fn files_of(md: &str, dir: &Path) -> Vec<(String, Vec<u8>)> {
    let Ok(base) = dir.canonicalize() else {
        return Vec::new();
    };
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for w in md.split(|c: char| c.is_whitespace() || "\"'()[]{}<>,=".contains(c)) {
        let w = w.trim_start_matches("./");
        if !name_ok(w) || out.iter().any(|f| f.0 == w) {
            continue;
        }
        // (a link out of the folder is not followed)
        let file = base.join(w).canonicalize().ok();
        if let Some(b) = file
            .filter(|f| f.starts_with(&base) && f.is_file())
            .and_then(|f| std::fs::read(f).ok())
        {
            out.push((w.to_string(), b));
        }
    }
    out
}

/// The deck with `md` and `files` stored; `heads` is for each slide the
/// source piece it starts with, if known.
pub fn embed(
    pptx: &[u8],
    md: &str,
    files: &[(String, Vec<u8>)],
    heads: Option<&[usize]>,
) -> Result<Vec<u8>, String> {
    let mut parts = strip(unzip(pptx)?);
    let b64 = |b: &[u8]| crate::image::base64_encode(b);
    let slides: String = slide_order(&parts)
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let piece = heads
                .and_then(|h| h.get(k))
                .map_or(String::new(), |h| format!(" piece=\"{h}\""));
            format!("<slide print=\"{}\"{piece}/>", fingerprint(&parts, p))
        })
        .collect();
    let files: String = files
        .iter()
        .map(|(n, b)| format!("<file name=\"{}\">{}</file>", b64(n.as_bytes()), b64(b)))
        .collect();
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><source xmlns=\"{NS}\"><md>{}</md>{files}{slides}</source>",
        b64(md.as_bytes())
    );
    let k = (1..)
        .find(|k| {
            let n = format!("customXml/item{k}.xml");
            !parts.iter().any(|p| p.0 == n)
        })
        .unwrap_or(1);
    let rel = parts
        .iter_mut()
        .find(|p| p.0 == "ppt/_rels/presentation.xml.rels")
        .ok_or("no presentation relationships")?;
    rel.1 = String::from_utf8_lossy(&rel.1)
        .replacen(
            "</Relationships>",
            &format!("<Relationship Id=\"rIdAnofoxSource\" Type=\"{REL}\" Target=\"../customXml/item{k}.xml\"/></Relationships>"),
            1,
        )
        .into_bytes();
    parts.push((format!("customXml/item{k}.xml"), xml.into_bytes()));
    zip(&parts)
}

fn is_source(part: &(String, Vec<u8>)) -> bool {
    part.0.starts_with("customXml/")
        && part.0.ends_with(".xml")
        && part.1.windows(NS.len()).any(|w| w == NS.as_bytes())
}

/// The source stored in a deck, if any.
pub fn find(parts: &Parts) -> Option<Source> {
    let part = parts.iter().find(|p| is_source(p))?;
    let xml = String::from_utf8_lossy(&part.1).into_owned();
    // a program may have given the namespace a prefix of its own
    let xml = match xml.find(NS).and_then(|i| {
        let p = xml[..i].rsplit("xmlns").next()?;
        Some(p.strip_prefix(':')?.split('=').next()?.to_string())
    }) {
        Some(p) => xml
            .replace(&format!("<{p}:"), "<")
            .replace(&format!("</{p}:"), "</"),
        None => xml,
    };
    let inner = |el: &str| -> Option<Vec<u8>> {
        let a = el.find('>')? + 1;
        let b = el.rfind("</")?;
        crate::image::base64_decode(el.get(a..b)?)
    };
    let md = elements(&xml, "md").next().and_then(inner)?;
    Some(Source {
        md: String::from_utf8(md).ok()?,
        files: elements(&xml, "file")
            .filter_map(|el| {
                let n = crate::image::base64_decode(attr(el, "name")?)?;
                let n = String::from_utf8(n).ok().filter(|n| name_ok(n))?;
                Some((n, inner(el)?))
            })
            .collect(),
        slides: elements(&xml, "slide")
            .filter_map(|el| {
                Some((
                    attr(el, "print")?.to_string(),
                    attr(el, "piece").and_then(|p| p.parse().ok()),
                ))
            })
            .collect(),
    })
}

/// A deck's parts without a stored source: a template hands none on.
pub(crate) fn strip(parts: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    let mut gone: Vec<String> = Vec::new();
    for p in parts.iter().filter(|p| is_source(p)) {
        gone.push(p.0.clone());
        // PowerPoint puts a properties part beside it
        gone.extend(rels(&parts, &p.0).into_iter().map(|r| r.1));
        gone.push(p.0.replace("customXml/", "customXml/_rels/") + ".rels");
    }
    if gone.is_empty() {
        return parts;
    }
    parts
        .into_iter()
        .filter(|p| !gone.contains(&p.0))
        .map(|(n, d)| {
            let d = if n == "ppt/_rels/presentation.xml.rels" {
                let x = String::from_utf8_lossy(&d).into_owned();
                crate::report_pptx::retain(&x, "Relationship", |el| {
                    !attr(el, "Target").is_some_and(|t| gone.contains(&resolve_part("ppt", t)))
                })
                .into_bytes()
            } else if n == "[Content_Types].xml" {
                let x = String::from_utf8_lossy(&d).into_owned();
                crate::report_pptx::retain(&x, "Override", |el| {
                    !attr(el, "PartName")
                        .is_some_and(|t| gone.iter().any(|g| t.trim_start_matches('/') == g))
                })
                .into_bytes()
            } else {
                d
            };
            (n, d)
        })
        .collect()
}

/// For the deck's slides (their fingerprints, in order) the source piece
/// each run of slides gives back: (first slide, how many, piece). A piece
/// comes back only when all its slides are there, unchanged and together.
pub(crate) fn unchanged(src: &Source, now: &[String]) -> Vec<(usize, usize, usize)> {
    let mut runs: Vec<(usize, Vec<&str>)> = Vec::new();
    for (print, piece) in &src.slides {
        let Some(p) = piece else { return Vec::new() };
        match runs.last_mut() {
            Some((q, v)) if q == p => v.push(print),
            _ => runs.push((*p, vec![print])),
        }
    }
    let (mut out, mut k) = (Vec::new(), 0);
    let mut used = vec![false; runs.len()];
    while k < now.len() {
        let hit = runs.iter().enumerate().find(|(r, (_, v))| {
            !used[*r] && now.len() >= k + v.len() && v.iter().zip(&now[k..]).all(|(a, b)| a == b)
        });
        match hit {
            Some((r, (p, v))) => {
                used[r] = true;
                out.push((k, v.len(), *p));
                k += v.len();
            }
            None => k += 1,
        }
    }
    out
}

/// The template a report names (`reference-doc:` in its front matter).
pub(crate) fn reference_doc(front: &str) -> Option<String> {
    let v = front
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("reference-doc:"))?;
    let v = v.trim().trim_matches(['"', '\'']).to_string();
    (!v.is_empty()).then_some(v)
}

/// The source's front matter (and what is before the first heading) with
/// the title slide's lines as they are now.
pub(crate) fn new_front(piece: &str, lines: &str) -> String {
    let key = |l: &str| l.split_once(':').map(|(k, _)| k.to_string());
    let new: Vec<String> = lines.lines().filter_map(key).collect();
    let mut out = String::new();
    let mut fences = 0;
    for l in piece.split_inclusive('\n') {
        if l.trim() == "---" {
            fences += 1;
            out.push_str(l);
            if fences == 1 {
                out.push_str(lines);
            }
        } else if fences == 1 && key(l).is_some_and(|k| new.contains(&k)) {
            // the slide's own says it
        } else {
            out.push_str(l);
        }
    }
    if fences == 0 {
        return format!("---\n{lines}---\n\n{piece}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_is_cut_at_its_slides() {
        let md = "---\ntitle: T\n---\n\nIntro\n\n# One {layout=\"X\"}\n\n```{sql}\n# no heading\n```\n\n::: {.card}\n# no slide\n:::\n\n## Two\n\ntext\n### Three\n";
        let (p, h) = pieces(md);
        assert_eq!(h, ["One", "Two"]);
        assert_eq!(p.len(), 3);
        assert_eq!(p.concat(), md);
        assert!(same_heads(
            &h,
            &["One".into(), "Two".into(), "Notes".into()]
        ));
        assert!(!same_heads(&h, &["Two".into(), "One".into()]));
    }

    #[test]
    fn stored_names_stay_in_the_folder() {
        for bad in [
            "../x.png",
            "assets/../../x.png",
            "/etc/x.png",
            "assets/x.sh",
            "C:x.bib",
            "assets\\..\\x.png",
            ".bashrc",
            "deck.md",
            "",
        ] {
            assert!(!name_ok(bad), "{bad}");
        }
        assert!(name_ok("assets/a/b.png") && name_ok("refs.bib"));
    }

    #[test]
    fn pieces_come_back_whole_or_not_at_all() {
        let s = |v: &[(&str, usize)]| Source {
            slides: v.iter().map(|(a, b)| (a.to_string(), Some(*b))).collect(),
            ..Default::default()
        };
        let now = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let src = s(&[("t", 0), ("a", 1), ("b", 1), ("c", 2)]);
        assert_eq!(
            unchanged(&src, &now(&["t", "a", "b", "c"])),
            [(0, 1, 0), (1, 2, 1), (3, 1, 2)]
        );
        // moved, one of two edited, one new
        assert_eq!(
            unchanged(&src, &now(&["t", "c", "a", "x"])),
            [(0, 1, 0), (1, 1, 2)]
        );
    }

    /// A report stored in its deck: back as written, then with one slide
    /// edited, one deleted, and as the template of another deck.
    #[test]
    fn a_stored_report_comes_back() {
        use crate::report_pdf::{Block, Doc};
        let text = |t: &str| Block::Prose(None, vec![serde_json::json!({"t": "p", "c": [t]})]);
        let md = "---\ntitle: T\nparams: {r: [a, b]}\nformat: slides\n---\n\n```{sql}\n#| include: false\nCREATE TABLE secret_t AS SELECT 1 AS a;\n```\n\n# One\n\nAlpha\n\n```{sql}\nSELECT 1\n```\n\n# Two\n\nBeta\n\n# Three\n\n![P](assets/p.png)\n";
        let doc = Doc {
            title: "T".into(),
            slides: true,
            blocks: vec![
                Block::Part("One".into()),
                text("Alpha"),
                Block::Part("Two".into()),
                text("Beta"),
                Block::Part("Three".into()),
                text("Gamma"),
            ],
            ..Default::default()
        };
        let (deck, heads) = crate::report_pptx::pptx_with_heads(&doc, None).unwrap();
        assert_eq!(heads, [0, 1, 2, 3]);
        let files = vec![("assets/p.png".to_string(), vec![1, 2, 3, 4])];
        let deck = embed(&deck, md, &files, Some(&heads)).unwrap();
        let import = |b: &[u8]| crate::report_import::import_with_source(b, "template.pptx");
        let i = import(&deck).unwrap();
        assert_eq!((i.md.as_str(), &i.assets), (md, &files));
        assert!(i.stored && i.source.is_none() && i.template.is_none());

        // slide 3 edited: its text from the slide, the rest from the source
        let change = |part: &str, a: &str, b: &str| {
            let mut parts = unzip(&deck).unwrap();
            let p = parts.iter_mut().find(|p| p.0 == part).unwrap();
            let x = String::from_utf8(p.1.clone()).unwrap();
            assert!(x.contains(a), "{x}");
            p.1 = x.replacen(a, b, 1).into_bytes();
            zip(&parts).unwrap()
        };
        let i = import(&change("ppt/slides/slide3.xml", ">Beta<", ">Edited<")).unwrap();
        assert!(
            i.md.contains("\n# Two") && i.md.contains("Edited"),
            "{}",
            i.md
        );
        assert!(
            !i.md.contains("Beta") && !i.md.contains("layout="),
            "{}",
            i.md
        );
        assert!(
            i.md.starts_with("---\ntitle: T\nparams:")
                && i.md.contains("include: false")
                && i.md.contains("```{sql}\nSELECT 1\n```")
                && i.md.contains("![P](assets/p.png)"),
            "{}",
            i.md
        );
        assert_eq!(i.source.as_deref(), Some(md));
        assert!(
            i.report[0].starts_with("slide 3: new or changed"),
            "{:?}",
            i.report
        );

        // the title edited: the other front matter lines stay
        let i = import(&change("ppt/slides/slide1.xml", ">T<", ">New<")).unwrap();
        assert!(
            i.md.contains("title: \"New\"") && i.md.contains("params: {r: [a, b]}"),
            "{}",
            i.md
        );
        assert!(!i.md.contains("title: T\n"), "{}", i.md);

        // a slide deleted: only its piece goes
        let pres = String::from_utf8(
            unzip(&deck)
                .unwrap()
                .into_iter()
                .find(|p| p.0 == "ppt/presentation.xml")
                .unwrap()
                .1,
        )
        .unwrap();
        let second = elements(&pres, "p:sldId").nth(2).unwrap().to_string();
        let i = import(&change("ppt/presentation.xml", &second, "")).unwrap();
        assert!(
            !i.md.contains("# Two") && i.md.contains("# Three"),
            "{}",
            i.md
        );

        // as a template it hands nothing on, in the built-in look or another
        let brand = include_bytes!("../tests/fixtures/report/brand.potx");
        let branded = crate::report_pptx::pptx_with(&doc, Some(brand)).unwrap();
        let branded = embed(&branded, md, &files, Some(&heads)).unwrap();
        for t in [&deck, &branded] {
            assert!(find(&unzip(t).unwrap()).is_some());
            let next = crate::report_pptx::pptx_with(&doc, Some(t)).unwrap();
            let parts = unzip(&next).unwrap();
            assert!(find(&parts).is_none());
            assert!(!parts.iter().any(|p| p.0.starts_with("customXml/")));
            assert!(!text_of_rels(&parts).contains("customXml"));
        }
    }

    fn text_of_rels(parts: &Parts) -> String {
        super::text(parts, "ppt/_rels/presentation.xml.rels").unwrap()
    }
}
