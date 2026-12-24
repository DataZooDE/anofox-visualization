//! `dashboard import deck.pptx` (#1530): a PowerPoint deck as a Markdown
//! deck — a `#` heading per slide on its layout (`{layout="…"}`), its title,
//! subtitle and text, groups of a box with text as `.card`s, tables as
//! Markdown tables, pictures in `assets/` cropped as on the slide: one
//! covering the slide as `background-image=`, a large one on the right as
//! `picture=`, the others in the text. The deck itself is the template
//! (`reference-doc:`). What it can't map is listed in a report.

use crate::report_pptx::{attr, element_at, elements, resolve_part, start_tag, unzip};

const EMU: f64 = 914_400.0;

/// The import: the Markdown, the pictures (`assets/…`) and what was left
/// out, slide by slide.
pub struct Import {
    pub md: String,
    pub assets: Vec<(String, Vec<u8>)>,
    pub report: Vec<String>,
    /// the template its front matter names, `None` for the built-in look
    pub template: Option<String>,
    /// the source stored in the deck (`--embed-source`), when not every
    /// slide could take it: for `source.md`
    pub source: Option<String>,
    /// whether any of it is from a stored source
    pub stored: bool,
}

/// A paragraph: its text as Markdown (bold kept), whether it is a bullet,
/// and its largest type size (points).
#[derive(Clone, Debug, Default)]
pub(crate) struct Para {
    md: String,
    pub(crate) plain: String,
    bullet: bool,
    pub(crate) size: f64,
    pub(crate) bold: bool,
    /// its first run's colour (RRGGBB), if set
    pub(crate) color: Option<String>,
    /// its list level (0 the first) and whether the list counts
    level: usize,
    numbered: bool,
    /// bullets switched off here (`<a:buNone/>`)
    no_bullet: bool,
    /// the number it starts its list at, if not one
    start: Option<usize>,
    /// it has italic, struck or code text, or a link
    marked: bool,
}

/// What a slide holds, in reading order.
#[derive(Debug)]
enum Item {
    Text {
        rect: (f64, f64, f64, f64),
        ph: Option<String>,
        idx: Option<String>,
        paras: Vec<Para>,
        /// the shape it is drawn on (a box), not a bare text box
        look: Option<BoxLook>,
        /// its number on the slide, for the connectors glued to it
        sid: String,
    },
    Picture {
        rect: (f64, f64, f64, f64),
        file: String,
        /// its alternative text
        alt: String,
    },
    Card {
        rect: (f64, f64, f64, f64),
        number: Option<String>,
        title: Option<String>,
        text: Vec<Para>,
        picture: Option<String>,
        title_color: Option<String>,
        icon: Option<String>,
        /// its box's number on the slide
        sid: String,
    },
    /// A native chart (#1604): its chunk, its description.
    Chart {
        rect: (f64, f64, f64, f64),
        sql: String,
        alt: String,
        caption: Option<String>,
    },
    Table {
        rect: (f64, f64, f64, f64),
        md: String,
    },
    /// a filled shape without text: a box drawn behind text boxes (a callout)
    Box { rect: (f64, f64, f64, f64) },
}

/// A drawn shape's look, in the words of a `::: {.box}` (#1597).
#[derive(Clone, Debug, Default)]
struct BoxLook {
    /// its name, when it can be the box's id
    name: Option<String>,
    kind: &'static str,
    /// a colour, or `none`
    fill: String,
    line: Option<String>,
    color: Option<String>,
    align: &'static str,
    icon: Option<String>,
    /// its place in the drawing order
    z: usize,
    /// a callout of ours, by its bar: `note`, `warning`, `tip`
    callout: Option<&'static str>,
}

/// A shape an arrow can join: its number on the slide, its id, its place.
type Known = (String, String, (f64, f64, f64, f64));

/// A connector: the shapes it is glued to (their numbers), else its ends.
#[derive(Clone, Debug)]
struct Connector {
    from: Option<String>,
    to: Option<String>,
    start: (f64, f64),
    end: (f64, f64),
    color: Option<String>,
    dashed: bool,
    /// a head at its start, at its end
    heads: (bool, bool),
}

impl Item {
    fn rect(&self) -> (f64, f64, f64, f64) {
        match self {
            Item::Text { rect, .. }
            | Item::Picture { rect, .. }
            | Item::Card { rect, .. }
            | Item::Table { rect, .. }
            | Item::Chart { rect, .. }
            | Item::Box { rect } => *rect,
        }
    }
}

struct Deck {
    parts: Vec<(String, Vec<u8>)>,
    w: f64,
    h: f64,
    assets: Vec<(String, Vec<u8>)>,
    report: Vec<String>,
    /// what was left out (#1597): kind, slide, how often
    lost: Vec<(Loss, usize, usize)>,
    /// the current slide's connectors, and its shapes so far
    connectors: Vec<Connector>,
    /// asset names a stored source has
    taken: Vec<String>,
    drawn: usize,
    /// the box ids given so far (one deck, one name each)
    ids: Vec<String>,
}

/// Something a slide has that the Markdown deck does not (#1597): one, many,
/// and what became of it. Every place that drops something names it here.
type Loss = (&'static str, &'static str, &'static str);
const LINE: Loss = (
    "line or arrow",
    "lines or arrows",
    "left out (joined to no box); join boxes with []{.arrow from=a to=b}",
);
const HEADS: Loss = (
    "line without one arrow head",
    "lines without one arrow head",
    "drawn as an arrow from its start to its end",
);
const FORM: Loss = (
    "shape of another form",
    "shapes of another form",
    "drawn as the nearest of rect, round, ellipse and diamond",
);
const PAINT: Loss = (
    "gradient, pattern or picture fill",
    "gradient, pattern or picture fills",
    "one colour instead",
);
const SHAPE: Loss = (
    "shape without text",
    "shapes without text",
    "left out; draw it as a ::: {.box}, or put it in the layout",
);
const BOX: Loss = (
    "box as large as the slide",
    "boxes as large as the slide",
    "the text is kept, not the shape or colour",
);
const CARD: Loss = (
    "group of a box and text",
    "groups of a box and text",
    "a card, in the template's look",
);
const PLACE: Loss = (
    "text box with its own place",
    "text boxes with their own place",
    "the text is kept, in reading order",
);
const ROTATED: Loss = ("rotated shape", "rotated shapes", "kept upright");
const MERGED: Loss = (
    "merged table cell",
    "merged table cells",
    "split: the text is in the first cell",
);
const FORMULA: Loss = ("formula", "formulas", "left out; write it as $…$ or $$…$$");
const UNDERLINE: Loss = (
    "underlined or highlighted text",
    "underlined or highlighted texts",
    "kept as plain text",
);
const COUNTS_ON: Loss = (
    "numbered list that counts on from an earlier one",
    "numbered lists that count on from an earlier one",
    "each starts at 1 again",
);
const HEADING: Loss = (
    "title or subtitle with italic, struck or code text, or a link",
    "titles or subtitles with italic, struck or code text, or a link",
    "kept as plain text",
);
const FIELD: Loss = (
    "field (a date or number PowerPoint fills in)",
    "fields (dates or numbers PowerPoint fills in)",
    "left out",
);
const ANIMATION: Loss = (
    "slide with animations",
    "slides with animations",
    "everything shows at once",
);
const TRANSITION: Loss = ("slide transition", "slide transitions", "left out");
const BACKGROUND: Loss = (
    "slide with its own background",
    "slides with their own background",
    "the layout's is used; {background-image=\"…\"} sets a picture",
);
const MEDIA: Loss = (
    "video or sound",
    "videos or sounds",
    "left out; its still picture is kept",
);
const INK: Loss = ("ink drawing", "ink drawings", "left out");
const COMMENT: Loss = (
    "slide with comments",
    "slides with comments",
    "the comments are left out",
);
const FOOTER: Loss = (
    "footer or date",
    "footers or dates",
    "left out; the template sets its own",
);
const NUMBER: Loss = (
    "number on its own",
    "numbers on their own",
    "left out (a section or page number?)",
);
const ALT: Loss = (
    "alternative text of a layout or background picture",
    "alternative texts of layout or background pictures",
    "left out",
);
const PICTURE: Loss = (
    "picture that can't be read",
    "pictures that can't be read",
    "left out",
);

/// The losses as report lines: one a kind, with its slides.
fn loss_lines(lost: &[(Loss, usize, usize)]) -> Vec<String> {
    let mut kinds: Vec<Loss> = Vec::new();
    for (k, ..) in lost {
        if !kinds.contains(k) {
            kinds.push(*k);
        }
    }
    kinds
        .iter()
        .map(|k| {
            let mut slides: Vec<usize> = Vec::new();
            let mut count = 0;
            for (_, n, c) in lost.iter().filter(|(x, ..)| x == k) {
                count += c;
                if !slides.contains(n) {
                    slides.push(*n);
                }
            }
            slides.sort_unstable();
            let list: Vec<String> = slides.iter().map(usize::to_string).collect();
            format!(
                "slide{} {}: {count} {} — {}",
                if slides.len() == 1 { "" } else { "s" },
                list.join(", "),
                if count == 1 { k.0 } else { k.1 },
                k.2
            )
        })
        .collect()
}

/// `map`: layout names to put the slides on instead (`Old = New`, one a
/// line — the layouts of another template); `template` the file name the
/// deck names as its `reference-doc`.
pub fn import(pptx: &[u8], map: &[(String, String)], template: &str) -> Result<Import, String> {
    import_from(unzip(pptx)?, map, template, None)
}

/// [`import`], but a slide unchanged since `--embed-source` stored its source
/// comes back as it was written (#1597).
pub fn import_with_source(pptx: &[u8], template: &str) -> Result<Import, String> {
    let parts = unzip(pptx)?;
    let src = crate::report_source::find(&parts);
    let Some(src) = src else {
        return import_from(parts, &[], template, None);
    };
    let now: Vec<String> = crate::report_source::slide_order(&parts)
        .iter()
        .map(|p| crate::report_source::fingerprint(&parts, p))
        .collect();
    if now.iter().eq(src.slides.iter().map(|s| &s.0)) {
        return Ok(Import {
            template: crate::report_source::reference_doc(
                &crate::report_source::pieces(&src.md).0[0],
            ),
            md: src.md,
            assets: src.files,
            report: vec!["no slide has changed: the report as it was written".into()],
            source: None,
            stored: true,
        });
    }
    import_from(parts, &[], template, Some((src, now)))
}

/// A slide's Markdown without its heading's `layout=`: the built-in look has
/// no layouts to choose from.
fn without_layout(b: &str) -> String {
    let (head, rest) = b.split_once('\n').unwrap_or((b, ""));
    let Some(a) = head.find("layout=\"") else {
        return b.to_string();
    };
    let end = head[a + 8..].find('"').map_or(head.len(), |e| a + 9 + e);
    let head = format!("{}{}", &head[..a], head[end..].trim_start());
    let head = head.replace(" {}", "");
    format!("{head}\n{rest}")
}

fn import_from(
    parts: Vec<(String, Vec<u8>)>,
    map: &[(String, String)],
    template: &str,
    src: Option<(crate::report_source::Source, Vec<String>)>,
) -> Result<Import, String> {
    let text = |name: &str| {
        parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
    };
    let pres =
        text("ppt/presentation.xml").ok_or("not a PowerPoint file (no ppt/presentation.xml)")?;
    let size = start_tag(&pres, "p:sldSz");
    let dim = |k: &str| {
        size.and_then(|t| attr(t, k))
            .and_then(|v| v.parse::<f64>().ok())
            .map_or(10.0, |v| v / EMU)
    };
    let (w, h) = (dim("cx"), dim("cy"));
    // the slides in order: presentation.xml's sldIdLst through its rels
    let prels = text("ppt/_rels/presentation.xml.rels").unwrap_or_default();
    let order: Vec<String> = elements(&pres, "p:sldId")
        .filter_map(|el| {
            let rid = attr(el, "r:id")?;
            elements(&prels, "Relationship")
                .find(|r| attr(r, "Id") == Some(rid))
                .and_then(|r| attr(r, "Target"))
                .map(|t| resolve_part("ppt", t))
        })
        .collect();
    let mut d = Deck {
        parts: parts.clone(),
        taken: src
            .iter()
            .flat_map(|(s, _)| s.files.iter().map(|f| f.0.clone()))
            .collect(),
        w,
        h,
        assets: Vec::new(),
        report: Vec::new(),
        lost: Vec::new(),
        connectors: Vec::new(),
        drawn: 0,
        ids: Vec::new(),
    };
    let mut md = String::new();
    let mut front: Option<String> = None;
    let mut n_shown = 0;
    // the slides that take their stored source, and the pieces of it
    let runs = src.as_ref().map_or(Vec::new(), |(s, now)| {
        crate::report_source::unchanged(s, now)
    });
    let pieces = src
        .as_ref()
        .map_or(Vec::new(), |(s, _)| crate::report_source::pieces(&s.md).0);
    let kept_look = pieces
        .first()
        .map(|p| crate::report_source::reference_doc(p));
    let mut read: Vec<usize> = Vec::new();
    let mut skip = 0;
    for (k, part) in order.iter().enumerate() {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if let Some((_, len, piece)) = runs.iter().find(|r| r.0 == k) {
            n_shown += len;
            skip = len - 1;
            if let Some(p) = pieces.get(*piece).filter(|_| *piece > 0) {
                md.push_str(p.trim_end());
                md.push_str("\n\n");
            }
            continue;
        }
        if src.is_some() {
            read.push(k + 1);
        }
        let Some(xml) = text(part) else { continue };
        let n = k + 1;
        if start_tag(&xml, "p:sld").and_then(|t| attr(t, "show")) == Some("0") {
            d.report.push(format!("slide {n}: hidden — left out"));
            continue;
        }
        n_shown += 1;
        let layout = d.layout_name(part);
        let layout = map
            .iter()
            .find(|(from, _)| from.trim().eq_ignore_ascii_case(layout.trim()))
            .map_or(layout, |(_, to)| to.trim().to_string());
        d.slide_losses(&xml, part, n);
        d.connectors.clear();
        d.drawn = 0;
        let items = without_captions(d.items(&xml, part, n));
        // #1537: a large title alone (and a lead line) is a section slide
        // a slide named in the map (`#3 = Section Header`, as `--lift`
        // writes it) goes on that layout, whatever it looks like
        let own = map
            .iter()
            .find(|(from, _)| from.trim() == format!("#{n}"))
            .map(|(_, to)| to.trim().to_string());
        let layout = if let Some(l) = own {
            l
        } else if n_shown > 1 && is_section(&items) {
            map.iter()
                .find(|(from, _)| from.trim().eq_ignore_ascii_case("Section Header"))
                .map_or("Section Header".to_string(), |(_, to)| {
                    to.trim().to_string()
                })
        } else {
            layout
        };
        let slide = d.slide_md(n, n_shown == 1, &layout, items);
        match slide {
            SlideMd::Front(f) => front = Some(f),
            SlideMd::Body(b) if kept_look == Some(None) => {
                let b = without_layout(&b);
                match continued(&md, &b) {
                    Some(joined) => md = joined,
                    None => {
                        md.push_str(&b);
                        md.push('\n');
                    }
                }
            }
            SlideMd::Body(b) => match continued(&md, &b) {
                // a slide this program split goes back in one piece
                Some(joined) => {
                    md = joined;
                    d.lost.retain(|(k, at, _)| !(*k == COUNTS_ON && *at == n));
                }
                None => {
                    md.push_str(&b);
                    md.push('\n');
                }
            },
        }
        if let Some(t) = d.notes(part) {
            md.push_str(&format!("::: notes\n{t}\n:::\n\n"));
        }
    }
    if let (Some((src, _)), Some(first)) = (src, pieces.first()) {
        let first = front.map_or(first.clone(), |f| {
            crate::report_source::new_front(first, &f)
        });
        let slides: Vec<String> = read.iter().map(usize::to_string).collect();
        let mut report = d.report;
        if !read.is_empty() {
            report.insert(
                0,
                format!(
                    "{} {}: new or changed in PowerPoint — read from the slide, a chart as a picture or, an editable one, with its numbers; the report as it was is in source.md",
                    if read.len() == 1 { "slide" } else { "slides" },
                    slides.join(", ")
                ),
            );
        }
        report.extend(loss_lines(&d.lost));
        let mut assets = src.files;
        assets.extend(d.assets);
        return Ok(Import {
            md: format!("{}\n\n{md}", first.trim_end()),
            assets,
            report,
            template: kept_look.flatten(),
            source: Some(src.md),
            stored: true,
        });
    }
    let front = front.unwrap_or_else(|| "title: Imported deck\n".into());
    Ok(Import {
        template: Some(template.to_string()),
        source: None,
        stored: false,
        md: format!("---\n{front}format: slides\nreference-doc: {template}\n---\n\n{md}"),
        assets: d.assets,
        report: d.report.into_iter().chain(loss_lines(&d.lost)).collect(),
    })
}

enum SlideMd {
    /// the title slide: front matter lines
    Front(String),
    Body(String),
}

impl Deck {
    fn text(&self, name: &str) -> Option<String> {
        self.parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, d)| String::from_utf8_lossy(d).into_owned())
    }

    /// A part's relationships: rId → part name.
    fn rels(&self, part: &str) -> Vec<(String, String)> {
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        self.text(&format!("{dir}/_rels/{file}.rels"))
            .map(|r| {
                elements(&r, "Relationship")
                    .filter_map(|el| {
                        let target = attr(el, "Target")?;
                        Some((
                            attr(el, "Id")?.to_string(),
                            // a link's address is no part of the file
                            if attr(el, "TargetMode") == Some("External") {
                                target.to_string()
                            } else {
                                resolve_part(dir, target)
                            },
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The chunk of a graphic frame's native chart (#1606); what can't come
    /// back is reported.
    fn chart(&mut self, el: &str, part: &str, n: usize) -> Option<String> {
        let id = start_tag(el, "c:chart").and_then(|t| attr(t, "r:id"))?;
        let file = self.rels(part).into_iter().find(|r| r.0 == id)?.1;
        let Some(xml) = self.text(&file) else {
            self.report.push(format!(
                "slide {n}: a chart — left out: its part is missing"
            ));
            return None;
        };
        let colours = self.theme(part);
        let accent = |s: &str| colours.iter().find(|c| c.0 == s).map(|c| c.1.clone());
        match crate::native_chart::from_xml(&xml, &accent) {
            Ok(c) => {
                if !c.lost.is_empty() {
                    self.report.push(format!(
                        "slide {n}: a chart came back without {}",
                        c.lost.join(", ")
                    ));
                }
                Some(c.sql)
            }
            Err(why) => {
                self.report.push(format!(
                    "slide {n}: {why} — left out; make it a chart from data"
                ));
                None
            }
        }
    }

    /// Notes that slide `n` lost `count` of `kind`.
    fn lose(&mut self, kind: Loss, n: usize, count: usize) {
        if count > 0 {
            self.lost.push((kind, n, count));
        }
    }

    /// What the slide as a whole has that a Markdown deck does not.
    fn slide_losses(&mut self, xml: &str, part: &str, n: usize) {
        let has = |t: &str| start_tag(xml, t).is_some();
        let rels = self.rels(part);
        for (kind, count) in [
            (ANIMATION, usize::from(xml.contains("presetClass="))),
            (TRANSITION, usize::from(has("p:transition"))),
            (BACKGROUND, usize::from(has("p:bg"))),
            (INK, xml.matches("<p:contentPart").count()),
            (
                MEDIA,
                xml.matches("<a:videoFile").count() + xml.matches("<a:audioFile").count(),
            ),
            (
                COMMENT,
                usize::from(rels.iter().any(|(_, p)| p.contains("/comments/"))),
            ),
        ] {
            self.lose(kind, n, count);
        }
    }

    /// The slide's speaker notes, one line a paragraph.
    fn notes(&self, slide: &str) -> Option<String> {
        let (_, part) = self
            .rels(slide)
            .into_iter()
            .find(|(_, p)| p.contains("notesSlides/"))?;
        let xml = self.text(&part)?;
        let body = elements(&xml, "p:sp")
            .find(|sp| start_tag(sp, "p:ph").is_some_and(|t| attr(t, "type") == Some("body")))?;
        let t = paras_of(body)
            .iter()
            .map(|p| p.plain.trim().to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let t = t.trim().to_string();
        (!t.is_empty()).then_some(t)
    }

    /// What a placeholder inherits: its shape in the slide's layout, then
    /// the one in the master (by idx, else by type).
    fn inherited(&self, slide: &str, ph: &str) -> Vec<String> {
        let find = |xml: &str, by_idx: bool| {
            let kind = |t: &str| match attr(t, "type") {
                Some("ctrTitle") => "title".to_string(),
                None | Some("obj") => "body".into(),
                Some(t) => t.to_string(),
            };
            elements(xml, "p:sp")
                .find(|sp| {
                    start_tag(sp, "p:ph").is_some_and(|t| {
                        if by_idx && attr(ph, "idx").is_some() {
                            attr(t, "idx") == attr(ph, "idx")
                        } else {
                            kind(t) == kind(ph)
                        }
                    })
                })
                .map(str::to_string)
        };
        let of = |part: &str, dir: &str| {
            self.rels(part)
                .into_iter()
                .map(|(_, p)| p)
                .find(|p| p.contains(dir))
        };
        let Some(layout) = of(slide, "slideLayouts/") else {
            return Vec::new();
        };
        let mut out: Vec<String> = self
            .text(&layout)
            .and_then(|x| find(&x, true))
            .into_iter()
            .collect();
        if let Some(x) = of(&layout, "slideMasters/").and_then(|m| self.text(&m)) {
            out.extend(find(&x, false));
            // the master's body text style comes last
            if let Some((a, b)) = element_at(&x, "p:bodyStyle", 0) {
                out.push(x[a..b].to_string());
            }
        }
        out
    }

    /// The theme's colours by name (`accent1` → RRGGBB), of the slide's
    /// master.
    fn theme(&self, slide: &str) -> Vec<(String, String)> {
        let of = |part: &str, dir: &str| {
            self.rels(part)
                .into_iter()
                .map(|(_, p)| p)
                .find(|p| p.contains(dir))
        };
        let xml = of(slide, "slideLayouts/")
            .and_then(|l| of(&l, "slideMasters/"))
            .and_then(|m| of(&m, "theme/"))
            .and_then(|t| self.text(&t))
            .unwrap_or_default();
        let scheme = element_at(&xml, "a:clrScheme", 0).map_or("", |(a, b)| &xml[a..b]);
        // this program's own look: its other names, too
        let ours = scheme.starts_with("<a:clrScheme name=\"Report\"");
        let own = [("card", "lt2"), ("muted", "accent2"), ("heading", "dk2")];
        [
            ("tx1", "dk1"),
            ("bg1", "lt1"),
            ("tx2", "dk2"),
            ("bg2", "lt2"),
            ("accent1", "accent1"),
            ("accent2", "accent2"),
            ("accent3", "accent3"),
            ("accent4", "accent4"),
            ("accent5", "accent5"),
            ("accent6", "accent6"),
        ]
        .iter()
        .chain(own.iter().filter(|_| ours))
        .filter_map(|(name, tag)| {
            let (a, b) = element_at(scheme, &format!("a:{tag}"), 0)?;
            let el = &scheme[a..b];
            let v = start_tag(el, "a:srgbClr")
                .and_then(|t| attr(t, "val"))
                .or_else(|| start_tag(el, "a:sysClr").and_then(|t| attr(t, "lastClr")))?;
            Some((name.to_string(), v.to_ascii_uppercase()))
        })
        .collect()
    }

    /// The look of a shape with text, `None` for a bare text box.
    fn box_look(
        &mut self,
        el: &str,
        sp_pr: &str,
        theme: &[(String, String)],
        n: usize,
    ) -> Option<BoxLook> {
        let ln = element_at(sp_pr, "a:ln", 0);
        let own = ln.map_or(sp_pr, |(a, _)| &sp_pr[..a]);
        let ln = ln.map_or("", |(a, b)| &sp_pr[a..b]);
        let style = element_at(el, "p:style", 0).map_or("", |(a, b)| &el[a..b]);
        // a style's part, when it is on (idx 0 is none)
        let styled = |tag: &str| {
            let (a, b) = element_at(style, tag, 0)?;
            let x = &style[a..b];
            (attr(start_tag(x, tag)?, "idx") != Some("0"))
                .then(|| colour_of(x, theme))
                .flatten()
        };
        let solid = |x: &str| {
            let (a, b) = element_at(x, "a:solidFill", 0)?;
            colour_of(&x[a..b], theme)
        };
        let paint = ["<a:gradFill", "<a:blipFill", "<a:pattFill"]
            .iter()
            .find_map(|t| own.find(t));
        let fill = if own.contains("<a:noFill") {
            None
        } else if let Some(at) = paint {
            self.lose(PAINT, n, 1);
            colour_of(&own[at..], theme).or_else(|| Some("card".into()))
        } else {
            solid(own).or_else(|| styled("a:fillRef"))
        };
        let line = if ln.contains("<a:noFill") {
            None
        } else {
            solid(ln).or_else(|| styled("a:lnRef"))
        };
        let geom = start_tag(sp_pr, "a:prstGeom")
            .and_then(|t| attr(t, "prst"))
            .unwrap_or(if sp_pr.contains("<a:custGeom") {
                "custom"
            } else {
                "rect"
            });
        let kind = match geom {
            "rect" | "flowChartProcess" => "rect",
            "roundRect" | "flowChartAlternateProcess" | "flowChartTerminator" => "round",
            "ellipse" | "flowChartConnector" => "ellipse",
            "diamond" | "flowChartDecision" => "diamond",
            _ => "",
        };
        if fill.is_none() && line.is_none() {
            // without a paint its form can't be seen
            return None;
        }
        if kind.is_empty() {
            self.lose(FORM, n, 1);
        }
        let kind = match kind {
            "" if geom.starts_with("round") || geom.starts_with("snip") => "round",
            "" => "rect",
            k => k,
        };
        let run = element_at(el, "a:rPr", 0).map_or("", |(a, b)| &el[a..b]);
        let name = start_tag(el, "p:cNvPr")
            .and_then(|t| attr(t, "name"))
            .filter(|n| {
                n.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                    && n.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
            })
            .map(str::to_string);
        Some(BoxLook {
            name,
            kind,
            fill: fill.unwrap_or_else(|| "none".into()),
            line,
            color: solid(run).or_else(|| {
                let (a, b) = element_at(style, "a:fontRef", 0)?;
                colour_of(&style[a..b], theme)
            }),
            align: align_of(el),
            icon: None,
            z: self.drawn,
            callout: None,
        })
    }

    /// A connector's ends, colour, dash and heads.
    fn connector(el: &str, rect: (f64, f64, f64, f64), theme: &[(String, String)]) -> Connector {
        let glued = |tag: &str| {
            start_tag(el, tag)
                .and_then(|t| attr(t, "id"))
                .map(str::to_string)
        };
        let flip = |k: &str| {
            start_tag(el, "a:xfrm")
                .and_then(|t| attr(t, k))
                .is_some_and(|v| v == "1" || v == "true")
        };
        let (x, y, w, h) = rect;
        let xs = if flip("flipH") {
            (x + w, x)
        } else {
            (x, x + w)
        };
        let ys = if flip("flipV") {
            (y + h, y)
        } else {
            (y, y + h)
        };
        let ln = element_at(el, "a:ln", 0).map_or("", |(a, b)| &el[a..b]);
        let head = |tag: &str| {
            start_tag(ln, tag)
                .and_then(|t| attr(t, "type"))
                .is_some_and(|t| t != "none")
        };
        Connector {
            from: glued("a:stCxn"),
            to: glued("a:endCxn"),
            start: (xs.0, ys.0),
            end: (xs.1, ys.1),
            color: element_at(ln, "a:solidFill", 0).and_then(|(a, b)| colour_of(&ln[a..b], theme)),
            dashed: start_tag(ln, "a:prstDash")
                .and_then(|t| attr(t, "val"))
                .is_some_and(|v| v != "solid"),
            heads: (head("a:headEnd"), head("a:tailEnd")),
        }
    }

    fn layout_name(&self, slide: &str) -> String {
        self.rels(slide)
            .into_iter()
            .find(|(_, p)| p.contains("slideLayouts/"))
            .and_then(|(_, p)| self.text(&p))
            .and_then(|x| {
                start_tag(&x, "p:cSld")
                    .and_then(|t| attr(t, "name"))
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }

    /// The items of a shape tree (a slide's, or a group's with its child
    /// offset mapped back to the slide).
    fn items(&mut self, xml: &str, part: &str, n: usize) -> Vec<Item> {
        let tree = element_at(xml, "p:spTree", 0).map_or("", |(a, b)| &xml[a..b]);
        // the tree's children (past its own start tag)
        let tree = tree.find('>').map_or("", |i| &tree[i + 1..]);
        let mut out = self.tree_items(tree, part, n, None);
        // reading order: top to bottom, then left to right (rows of 0.2 in)
        out.sort_by(|a, b| {
            let (ra, rb) = (a.rect(), b.rect());
            ((ra.1 * 5.0).round(), ra.0)
                .partial_cmp(&((rb.1 * 5.0).round(), rb.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    }

    /// The direct children of `tree` (an spTree or a grpSp's inside);
    /// `map` turns a group's child coordinates into the slide's.
    fn tree_items(&mut self, tree: &str, part: &str, n: usize, map: Option<GroupMap>) -> Vec<Item> {
        let mut out = Vec::new();
        let mut from = 0;
        let theme = self.theme(part);
        loop {
            // the next direct child: sp, pic, grpSp or graphicFrame
            let next = ["p:sp", "p:pic", "p:grpSp", "p:graphicFrame", "p:cxnSp"]
                .iter()
                .filter_map(|t| nested_at(tree, t, from).map(|(a, b)| (a, b, *t)))
                .min_by_key(|x| x.0);
            let Some((a, b, tag)) = next else { break };
            from = b;
            let el = &tree[a..b];
            self.drawn += 1;
            let ph = (tag == "p:sp" || tag == "p:pic")
                .then(|| start_tag(el, "p:ph"))
                .flatten();
            let inherited = ph.map_or(Vec::new(), |ph| self.inherited(part, ph));
            // (its properties: the first few, before any text)
            if tag != "p:grpSp"
                && start_tag(el, "a:xfrm")
                    .and_then(|t| attr(t, "rot"))
                    .is_some_and(|r| r != "0")
            {
                self.lose(ROTATED, n, 1);
            }
            let rect = xfrm(el)
                .map(|r| map.map_or(r, |m| m.apply(r)))
                .or_else(|| inherited.iter().find_map(|x| xfrm(x)));
            match tag {
                "p:sp" => {
                    let rels = self.rels(part);
                    let mut paras = paras_with(el, &rels);
                    self.lose(FORMULA, n, el.matches("<m:oMath>").count());
                    let sp_pr = element_at(el, "p:spPr", 0).map_or("", |(a, b)| &el[a..b]);
                    // without a place of its own: as wide as the slide
                    let rect = rect.unwrap_or((0.0, 0.0, self.w, 0.0));
                    if paras.iter().all(|p| p.plain.trim().is_empty()) {
                        // a shape without text is the look, but a filled box
                        // other text may sit on (wide, not a background)
                        let filled = sp_pr.contains("<a:solidFill>");
                        if ph.is_none()
                            && filled
                            && rect.2 >= self.w * 0.3
                            && rect.3 >= 0.4
                            && rect.2 * rect.3 < self.w * self.h * 0.5
                        {
                            out.push(Item::Box { rect });
                        } else if ph.is_none() && !el.contains("<m:oMath>") && !is_our_rule(el) {
                            self.lose(SHAPE, n, 1);
                        }
                        continue;
                    }
                    let kind = ph.map(|t| attr(t, "type").unwrap_or("body").to_string());
                    if kind.as_deref() == Some("sldNum") {
                        continue;
                    }
                    if kind.as_deref() == Some("ftr") {
                        self.lose(FOOTER, n, 1);
                        continue;
                    }
                    // a page number written as text ("3 / 11"): the deck numbers its own
                    let plain: String = paras
                        .iter()
                        .map(|p| p.plain.trim())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if is_page_number(&plain) {
                        continue;
                    }
                    // text on a shape: a box
                    let mut look = match ph {
                        None => self.box_look(el, sp_pr, &theme, n),
                        Some(_) => None,
                    };
                    if look.is_some() && rect.2 * rect.3 > self.w * self.h * 0.7 {
                        self.lose(BOX, n, 1);
                        look = None;
                    }
                    // a callout of ours: a tinted text box, then its bar
                    if let Some(l) = look.as_mut().filter(|_| el.contains("txBox=\"1\"")) {
                        let next = nested_at(tree, "p:sp", from).map(|(a, b)| &tree[a..b]);
                        if let Some(bar) = next.filter(|x| {
                            start_tag(x, "p:cNvPr")
                                .and_then(|t| attr(t, "name"))
                                .is_some_and(|t| t.starts_with("Bar ") && is_our_rule(x))
                        }) {
                            l.callout = Some(if bar.contains("\"B45309\"") {
                                "warning"
                            } else if bar.contains("\"15803D\"") {
                                "tip"
                            } else {
                                "note"
                            });
                        }
                    }
                    let rpr = |k: &str| el.matches(k).count();
                    self.lose(
                        UNDERLINE,
                        n,
                        rpr(" u=\"") - rpr(" u=\"none\"") + rpr("<a:highlight>"),
                    );
                    self.lose(FIELD, n, rpr("<a:fld "));
                    self.lose(
                        COUNTS_ON,
                        n,
                        usize::from(paras.iter().any(|p| p.start.is_some())),
                    );
                    // a body placeholder's bullets come from its layout
                    if kind.as_deref().is_some_and(|k| k == "body" || k == "obj")
                        && inherited
                            .iter()
                            .find_map(|x| {
                                let (a, b) = element_at(x, "a:lvl1pPr", 0)?;
                                let l = &x[a..b];
                                if l.contains("<a:buNone") {
                                    Some(false)
                                } else {
                                    (l.contains("<a:buChar") || l.contains("<a:buAutoNum"))
                                        .then_some(true)
                                }
                            })
                            .unwrap_or(false)
                    {
                        for p in paras.iter_mut().filter(|p| !p.no_bullet) {
                            p.bullet = true;
                        }
                    }
                    out.push(Item::Text {
                        rect,
                        ph: kind,
                        idx: ph.and_then(|t| attr(t, "idx")).map(str::to_string),
                        paras,
                        look,
                        sid: shape_id(el),
                    });
                }
                "p:pic" => {
                    let rect = rect.unwrap_or((0.0, self.h * 0.3, self.w * 0.5, self.h * 0.5));
                    let said = self.report.len();
                    let alt = start_tag(el, "p:cNvPr")
                        .and_then(|t| attr(t, "descr"))
                        .map(unescape)
                        .unwrap_or_default();
                    match self.picture(el, part, n) {
                        Some(file) => out.push(Item::Picture { rect, file, alt }),
                        None if self.report.len() == said => self.lose(PICTURE, n, 1),
                        None => {}
                    }
                }
                "p:graphicFrame" => {
                    let rect = rect.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    if el.contains("<a:tbl>") {
                        self.lose(
                            MERGED,
                            n,
                            elements(el, "a:tc")
                                .filter(|c| {
                                    let t = c.split('>').next().unwrap_or("");
                                    t.contains("gridSpan=") || t.contains("rowSpan=")
                                })
                                .count(),
                        );
                        out.push(Item::Table {
                            rect,
                            md: table_md(el),
                        });
                    } else if let Some(c) = self.chart(el, part, n) {
                        let alt = start_tag(el, "p:cNvPr")
                            .and_then(|t| attr(t, "descr"))
                            .map(unescape)
                            .unwrap_or_default();
                        out.push(Item::Chart {
                            rect,
                            sql: c,
                            alt,
                            caption: None,
                        });
                    } else if !el.contains("<c:chart ") {
                        self.report.push(format!(
                            "slide {n}: a chart or diagram (graphic frame) — left out; make it a chart from data"
                        ));
                    }
                }
                "p:grpSp" => {
                    // the group's children: past its own properties
                    let inner = el.find("</p:grpSpPr>").map(|i| &el[i + 12..]);
                    let gm = group_map(el).map(|g| match map {
                        Some(m) => g.then(m),
                        None => g,
                    });
                    let Some(inner) = inner else { continue };
                    let before = self.lost.len();
                    let mut children = self.tree_items(inner, part, n, gm.or(map));
                    let card_rect = rect.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    // an icon of ours: its name says which
                    let icon = elements(inner, "p:cNvPr")
                        .filter_map(|t| attr(t, "name")?.strip_prefix("Icon "))
                        .filter_map(|t| t.split(' ').next())
                        .find(|t| crate::icons::path(t).is_some())
                        .map(str::to_string);
                    match card_of(el, &children, card_rect) {
                        Some(mut card) => {
                            // its box, rule and badge are the card's look
                            let mut k = 0;
                            self.lost.retain(|(l, ..)| {
                                k += 1;
                                k <= before || !(*l == SHAPE || *l == HEADS)
                            });
                            let ours = start_tag(el, "p:cNvPr")
                                .and_then(|t| attr(t, "name"))
                                .is_some_and(|t| t.starts_with("Card "));
                            if !ours {
                                self.lose(CARD, n, 1);
                            }
                            if let Item::Card { icon: i, .. } = &mut card {
                                *i = icon;
                            }
                            out.push(card);
                        }
                        None => {
                            if let (Some(i), [Item::Text { look: Some(l), .. }]) =
                                (icon, children.as_mut_slice())
                            {
                                l.icon = Some(i);
                                if let Some(at) = self.lost.iter().rposition(|(l, ..)| *l == SHAPE)
                                {
                                    self.lost.remove(at);
                                }
                            }
                            out.extend(children);
                        }
                    }
                }
                // a connector
                _ => {
                    let r = rect.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    self.connectors.push(Self::connector(el, r, &theme));
                }
            }
        }
        out
    }

    /// The slide's boxes and arrows as Markdown (#1597): the texts `at` on
    /// drawn shapes, then an arrow for each connector that joins two of them
    /// (or a card), with the short text at its middle as its label. `texts`
    /// are the bare ones left, for the labels; returns those used so.
    fn boxes_md(
        &mut self,
        n: usize,
        items: &[Item],
        at: &[usize],
        cards: &[Known],
        texts: &[usize],
    ) -> (String, Vec<usize>) {
        let (w, h) = (self.w, self.h);
        let mut out: Vec<String> = Vec::new();
        // (shape number, id, place)
        let mut known: Vec<Known> = cards.to_vec();
        let mut order: Vec<usize> = at.to_vec();
        order.sort_by_key(|i| match &items[*i] {
            Item::Text { look: Some(l), .. } => l.z,
            _ => 0,
        });
        for i in order {
            let Item::Text {
                rect,
                paras,
                look: Some(l),
                sid,
                ..
            } = &items[i]
            else {
                continue;
            };
            let id = self.box_id(n, l.name.as_deref(), sid);
            // inches on the 13.333 × 7.5 slide the format measures on
            let len = |v: f64, of: f64, full: f64| {
                let t = format!("{:.2}", v / of * full);
                format!("{}in", t.trim_end_matches('0').trim_end_matches('.'))
            };
            let mut a = format!(
                "#{id} .box left={} top={} width={} height={}",
                len(rect.0, w, crate::shapes::SLIDE_W),
                len(rect.1, h, crate::shapes::SLIDE_H),
                len(rect.2, w, crate::shapes::SLIDE_W),
                len(rect.3, h, crate::shapes::SLIDE_H),
            );
            if l.kind != "rect" {
                a.push_str(&format!(" shape={}", l.kind));
            }
            a.push_str(&format!(" fill={}", l.fill));
            if let Some(c) = &l.line {
                a.push_str(&format!(" line={c}"));
            }
            if let Some(c) = l.color.as_ref().filter(|c| *c != "ink") {
                a.push_str(&format!(" color={c}"));
            }
            let size = paras.iter().map(|p| p.size).fold(0.0, f64::max);
            if (size - 16.0).abs() > 0.05 {
                a.push_str(&format!(" size={size}"));
            }
            if l.align != "center" {
                a.push_str(&format!(" align={}", l.align));
            }
            if let Some(i) = &l.icon {
                a.push_str(&format!(" icon={i}"));
            }
            out.push(format!("::: {{{a}}}\n{}\n:::", paras_md(paras)));
            known.push((sid.clone(), id, *rect));
        }
        let mut used = Vec::new();
        for c in std::mem::take(&mut self.connectors) {
            // glued to a shape, else ending at one's edge
            let find = |glue: &Option<String>, p: (f64, f64)| {
                glue.as_ref()
                    .and_then(|g| known.iter().find(|k| k.0 == *g))
                    .or_else(|| {
                        known
                            .iter()
                            .map(|k| (edge_distance(k.2, p), k))
                            .filter(|(d, _)| *d < 0.15)
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, k)| k)
                    })
            };
            let (Some(from), Some(to)) = (find(&c.from, c.start), find(&c.to, c.end)) else {
                self.lose(LINE, n, 1);
                continue;
            };
            if from.1 == to.1 {
                self.lose(LINE, n, 1);
                continue;
            }
            let (mut from, mut to) = (from.1.clone(), to.1.clone());
            match c.heads {
                (false, true) => {}
                (true, false) => std::mem::swap(&mut from, &mut to),
                _ => self.lose(HEADS, n, 1),
            }
            let mid = ((c.start.0 + c.end.0) / 2.0, (c.start.1 + c.end.1) / 2.0);
            let label = texts
                .iter()
                .filter(|i| !used.contains(*i))
                .filter_map(|i| match &items[*i] {
                    Item::Text {
                        rect,
                        paras,
                        ph: None,
                        look: None,
                        ..
                    } => {
                        let t: Vec<&str> = paras
                            .iter()
                            .map(|p| p.plain.trim())
                            .filter(|t| !t.is_empty())
                            .collect();
                        let (dx, dy) =
                            (rect.0 + rect.2 / 2.0 - mid.0, rect.1 + rect.3 / 2.0 - mid.1);
                        let d = dx.hypot(dy);
                        (t.len() == 1 && t[0].chars().count() <= 40 && d < 0.45)
                            .then(|| (d, *i, t[0].to_string()))
                    }
                    _ => None,
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let text = label.map_or(String::new(), |(_, i, t)| {
                used.push(i);
                t.replace(['[', ']'], " ")
            });
            let mut a = format!(".arrow from={from} to={to}");
            if c.dashed {
                a.push_str(" .dashed");
            }
            if let Some(col) = c.color.filter(|c| c != "muted") {
                a.push_str(&format!(" color={col}"));
            }
            out.push(format!("[{text}]{{{a}}}"));
        }
        (out.join("\n"), used)
    }

    /// A box's id: its name when it has one of its own, else the slide's and
    /// the shape's number.
    fn box_id(&mut self, n: usize, name: Option<&str>, sid: &str) -> String {
        let mut id = name.map_or_else(|| format!("s{n}-{sid}"), str::to_string);
        if self.ids.contains(&id) {
            id = format!("s{n}-{id}");
        }
        while self.ids.contains(&id) {
            id.push('x');
        }
        self.ids.push(id.clone());
        id
    }

    /// A picture's file as an asset, cropped as on the slide; small ones at
    /// the slide's edge (logos) and pictures that can't be read are left out.
    fn picture(&mut self, el: &str, part: &str, n: usize) -> Option<String> {
        let rid = start_tag(el, "a:blip").and_then(|t| attr(t, "r:embed"))?;
        let target = self.rels(part).into_iter().find(|(i, _)| i == rid)?.1;
        let bytes = self.parts.iter().find(|(p, _)| *p == target)?.1.clone();
        let crop = start_tag(el, "a:srcRect")
            .map(|t| {
                ["l", "t", "r", "b"].map(|k| {
                    attr(t, k)
                        .and_then(|v| v.parse::<f64>().ok())
                        .map_or(0.0, |v| (v / 100_000.0).max(0.0))
                })
            })
            .unwrap_or([0.0; 4]);
        let ext = target
            .rsplit('.')
            .next()
            .unwrap_or("png")
            .to_ascii_lowercase();
        let (bytes, ext) = match crop_picture(&bytes, &ext, crop) {
            Some(b) => b,
            None if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif") => (bytes, ext),
            None => {
                self.report.push(format!(
                    "slide {n}: a picture in a format the deck can't show ({ext}) — left out"
                ));
                return None;
            }
        };
        // the same picture twice is one asset
        if let Some((name, _)) = self.assets.iter().find(|(_, b)| *b == bytes) {
            return Some(name.clone());
        }
        let of = |stem: &str| format!("assets/{stem}{n}-");
        let theirs = self.taken.iter().any(|a| a.starts_with(&of("s")));
        let stem = of(if theirs { "new-s" } else { "s" });
        let name = format!(
            "{stem}{}.{ext}",
            self.assets
                .iter()
                .filter(|(a, _)| a.starts_with(&stem))
                .count()
                + 1
        );
        self.assets.push((name.clone(), bytes));
        Some(name)
    }

    /// The slide as Markdown: the title slide as front matter, the others a
    /// heading with its layout and pictures, then the text.
    fn slide_md(&mut self, n: usize, first: bool, layout: &str, items: Vec<Item>) -> SlideMd {
        let (w, h) = (self.w, self.h);
        let area = |r: (f64, f64, f64, f64)| (r.2 * r.3) / (w * h);
        // the title: a title placeholder (not a bare number), else the
        // largest text near the top
        let is_number = |p: &[Para]| {
            p.len() == 1 && {
                let t = p[0].plain.trim();
                !t.is_empty() && t.len() <= 3 && t.chars().all(|c| c.is_ascii_digit())
            }
        };
        let mut title_at: Option<usize> = None;
        for (i, it) in items.iter().enumerate() {
            if let Item::Text {
                ph: Some(k), paras, ..
            } = it
            {
                if matches!(k.as_str(), "title" | "ctrTitle") && !is_number(paras) {
                    title_at = Some(i);
                    break;
                }
            }
        }
        // a title slide whose subtitle is set much larger than its title
        // (the title placeholder holding a brand line): the subtitle is the title
        if first {
            let size_of = |kind: &str| {
                items.iter().enumerate().find_map(|(i, it)| match it {
                    Item::Text {
                        ph: Some(k), paras, ..
                    } if k == kind => Some((i, paras.iter().map(|p| p.size).fold(0.0, f64::max))),
                    _ => None,
                })
            };
            let title = title_at.and_then(|i| match &items[i] {
                Item::Text { paras, .. } => Some(paras.iter().map(|p| p.size).fold(0.0, f64::max)),
                _ => None,
            });
            if let (Some(t), Some((si, ss))) = (title, size_of("subTitle")) {
                if ss > t * 1.3 {
                    title_at = Some(si);
                }
            }
        }
        if title_at.is_none() {
            title_at = items
                .iter()
                .enumerate()
                .filter_map(|(i, it)| match it {
                    Item::Text { rect, paras, .. }
                        if rect.1 < h * 0.35
                            && !is_number(paras)
                            && paras.iter().any(|p| !p.plain.trim().is_empty()) =>
                    {
                        let size = paras.iter().map(|p| p.size).fold(0.0, f64::max);
                        let bold = paras.iter().any(|p| p.bold);
                        Some((i, size + if bold { 2.0 } else { 0.0 }))
                    }
                    _ => None,
                })
                .filter(|(_, s)| *s >= 14.0)
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i);
        }
        // a closing line low on the slide: the largest bold text anywhere
        if title_at.is_none() {
            title_at = items
                .iter()
                .enumerate()
                .filter_map(|(i, it)| match it {
                    Item::Text { paras, .. }
                        if !is_number(paras) && paras.iter().any(|p| p.bold && p.size >= 14.0) =>
                    {
                        Some((i, paras.iter().map(|p| p.size).fold(0.0, f64::max)))
                    }
                    _ => None,
                })
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(i, _)| i);
        }
        let (mut title, mut subtitle) = (String::new(), None::<String>);
        if let Some(Item::Text { paras, .. }) = title_at.map(|i| &items[i]) {
            // the title's lines up to a smaller one; the rest its subtitle
            let lead = paras.first().map_or(0.0, |p| p.size);
            let (t, rest): (Vec<&Para>, Vec<&Para>) = paras
                .iter()
                .filter(|p| !p.plain.trim().is_empty())
                .partition(|p| p.size >= lead - 0.5);
            title = t
                .iter()
                .map(|p| p.plain.trim())
                .collect::<Vec<_>>()
                .join(" ");
            let r: Vec<&str> = rest.iter().map(|p| p.plain.trim()).collect();
            if !r.is_empty() {
                subtitle = Some(r.join(" "));
            }
        }
        // a subtitle placeholder (or a body one right of a section number)
        let mut used: Vec<usize> = title_at.into_iter().collect();
        if subtitle.is_none() {
            if let Some((i, p)) = items.iter().enumerate().find_map(|(i, it)| match it {
                Item::Text {
                    ph: Some(k),
                    paras,
                    idx,
                    ..
                } if Some(i) != title_at
                    && (k == "subTitle"
                        || (k == "title" && idx.as_deref() != Some("0") && !is_number(paras))) =>
                {
                    Some((i, paras))
                }
                _ => None,
            }) {
                subtitle = Some(
                    p.iter()
                        .map(|p| p.plain.trim())
                        .filter(|t| !t.is_empty())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
                used.push(i);
            }
        }
        let beside = (!first).then(|| beside(&items, w, h)).flatten();
        // a short, smaller line right under the title (its own text box)
        if subtitle.is_none() {
            if let Some(Item::Text {
                rect: tr,
                paras: tp,
                ..
            }) = title_at.map(|i| &items[i])
            {
                let tsize = tp.iter().map(|p| p.size).fold(0.0, f64::max);
                let below = items.iter().enumerate().find_map(|(i, it)| match it {
                    Item::Text {
                        rect, paras, look, ..
                    } if !used.contains(&i)
                            && beside.is_none_or(|b| b.0 != i)
                            // (a subtitle is plain text, of one weight)
                            && look.is_none()
                            && !paras.iter().any(|p| {
                                p.marked || p.bullet || (!p.bold && p.md.contains("**"))
                            })
                            && rect.1 >= tr.1 + tr.3 * 0.5
                            && rect.1 <= tr.1 + tr.3 + 0.45
                            && (rect.0 - tr.0).abs() < 0.3
                            && paras.iter().filter(|p| !p.plain.trim().is_empty()).count() == 1
                            && paras.iter().map(|p| p.size).fold(0.0, f64::max) < tsize =>
                    {
                        Some((
                            i,
                            paras
                                .iter()
                                .map(|p| p.plain.trim())
                                .collect::<Vec<_>>()
                                .join(" "),
                        ))
                    }
                    _ => None,
                });
                if let Some((i, t)) = below {
                    subtitle = Some(t);
                    used.push(i);
                }
            }
        }
        // a text and a picture side by side (#1597)
        let mut side_by_side = None;
        if let Some((ti, pi, share)) = beside.filter(|b| !used.contains(&b.0)) {
            if let (Item::Text { paras, .. }, Item::Picture { file, alt, rect }) =
                (&items[ti], &items[pi])
            {
                let column = |share: f64, md: &str| {
                    format!("::: {{.column width=\"{share}%\"}}\n{md}\n:::\n")
                };
                let t = column(share, &paras_md(paras));
                let p = column(100.0 - share, &format!("![{}]({file})", alt_text(alt)));
                let text_first = matches!(&items[ti], Item::Text { rect: r, .. } if r.0 < rect.0);
                let (a, b) = if text_first { (t, p) } else { (p, t) };
                side_by_side = Some(format!(":::: {{.columns}}\n{a}{b}::::"));
            }
        }
        // (so far `used` holds the title and the subtitle)
        let marked = used.iter().any(
            |i| matches!(&items[*i], Item::Text { paras, .. } if paras.iter().any(|p| p.marked)),
        );
        self.lose(HEADING, n, usize::from(marked));
        if let Some((ti, pi, _)) = beside.filter(|_| side_by_side.is_some()) {
            used.extend([ti, pi]);
        }
        // a column of three or more numbers, each with its lines beside it:
        // a numbered list (an agenda)
        let numbers: Vec<(usize, (f64, f64, f64, f64))> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| match it {
                Item::Text {
                    rect,
                    paras,
                    ph: None,
                    ..
                } if is_number(paras) => Some((i, *rect)),
                _ => None,
            })
            .collect();
        let mut agenda = None;
        if numbers.len() >= 3 {
            let mut lines = Vec::new();
            for (k, (ni, nr)) in numbers.iter().enumerate() {
                used.push(*ni);
                let next_y = numbers.get(k + 1).map_or(f64::MAX, |(_, r)| r.1 - 0.05);
                let beside: Vec<(usize, &Vec<Para>)> = items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, it)| match it {
                        Item::Text { rect, paras, .. }
                            if !used.contains(&i)
                                && rect.0 > nr.0 + nr.2 * 0.5
                                && rect.1 >= nr.1 - 0.15
                                && rect.1 < next_y =>
                        {
                            Some((i, paras))
                        }
                        _ => None,
                    })
                    .collect();
                let mut head = String::new();
                let mut rest = Vec::new();
                for (i, ps) in beside {
                    used.push(i);
                    for p in ps.iter().filter(|p| !p.plain.trim().is_empty()) {
                        if head.is_empty() {
                            head = p.plain.trim().to_string();
                        } else {
                            rest.push(p.plain.trim().to_string());
                        }
                    }
                }
                if !head.is_empty() {
                    lines.push(
                        format!(
                            "{}. **{}** {}",
                            k + 1,
                            md_escape(&head),
                            md_escape(&rest.join(" "))
                        )
                        .trim_end()
                        .to_string(),
                    );
                }
            }
            agenda = Some(lines.join("\n"));
        }
        // section numbers and dates in placeholders: the deck sets its own
        for (i, it) in items.iter().enumerate() {
            if let Item::Text { ph, paras, .. } = it {
                let date = ph.as_deref() == Some("dt");
                let boxed = matches!(it, Item::Text { look: Some(_), .. });
                if used.contains(&i) || boxed || !(is_number(paras) || date) {
                    continue;
                }
                used.push(i);
                if !date {
                    self.lose(NUMBER, n, 1);
                } else if !first {
                    self.lose(FOOTER, n, 1);
                }
            }
        }
        if first {
            let mut f = format!(
                "title: {}\n",
                yaml(&if title.is_empty() {
                    "Imported deck".into()
                } else {
                    title
                })
            );
            // a date at the subtitle's end is the date
            let mut date = None;
            if let Some((rest, last)) = subtitle.as_deref().and_then(|s| s.rsplit_once(' ')) {
                let p = Para {
                    md: String::new(),
                    plain: last.to_string(),
                    ..Default::default()
                };
                if looks_like_date(&[p]) {
                    date = Some(last.to_string());
                    subtitle = Some(rest.trim_end().to_string());
                }
            }
            if let Some(s) = subtitle.filter(|s| !s.is_empty()) {
                f.push_str(&format!("subtitle: {}\n", yaml(&s)));
            }
            if let Some(dt) = date.or_else(|| {
                items.iter().find_map(|it| match it {
                    Item::Text {
                        ph: Some(k), paras, ..
                    } if k == "dt" || (k == "subTitle" && looks_like_date(paras)) => {
                        paras.first().map(|p| p.plain.trim().to_string())
                    }
                    _ => None,
                })
            }) {
                f.push_str(&format!("date: {}\n", yaml(&dt)));
            }
            // the front matter holds no more than this: the rest by name
            for (i, it) in items.iter().enumerate() {
                if used.contains(&i) {
                    continue;
                }
                let what = match it {
                    Item::Text { ph, paras, .. } => {
                        if ph.as_deref() == Some("subTitle") && looks_like_date(paras) {
                            continue;
                        }
                        let t: Vec<&str> = paras.iter().map(|p| p.plain.trim()).collect();
                        let t = t.join(" ");
                        let t = t.trim();
                        let cut: String = t.chars().take(60).collect();
                        let more = if cut.len() < t.len() { "…" } else { "" };
                        format!("“{cut}{more}”")
                    }
                    Item::Picture { .. } => "a picture".into(),
                    Item::Table { .. } => "a table".into(),
                    Item::Chart { .. } => "a chart".into(),
                    Item::Card { .. } => "a card".into(),
                    Item::Box { .. } => "a filled box".into(),
                };
                self.report.push(format!(
                    "slide {n}: {what} — left out: the title slide holds a title, subtitle, author and date"
                ));
            }
            return SlideMd::Front(f);
        }
        // pictures: covering the slide → background, large on the right →
        // the layout's picture, small at the edge → a logo (left out)
        let mut attrs = vec![format!("layout=\"{}\"", attr_text(layout))];
        if let Some(s) = subtitle.as_ref().filter(|s| !s.is_empty()) {
            attrs.push(format!("subtitle=\"{}\"", attr_text(s)));
        }
        let mut body: Vec<String> = agenda.into_iter().collect();
        // the slide's text size: the size most of its characters are set in
        let body_pt = {
            let mut by: Vec<(f64, usize)> = Vec::new();
            for (i, it) in items.iter().enumerate() {
                let Item::Text { paras, .. } = it else {
                    continue;
                };
                if used.contains(&i) {
                    continue;
                }
                for p in paras.iter().filter(|p| p.size > 0.0) {
                    let n = p.plain.chars().count();
                    match by.iter_mut().find(|(s, _)| (*s - p.size).abs() < 0.01) {
                        Some(e) => e.1 += n,
                        None => by.push((p.size, n)),
                    }
                }
            }
            by.into_iter().max_by_key(|x| x.1).map_or(0.0, |x| x.0)
        };
        // #1597: text on drawn shapes, joined by the slide's connectors; a
        // bare text beside them keeps its place as a box without a look
        let mut boxes: Vec<usize> = Vec::new();
        for (i, it) in items.iter().enumerate() {
            if let Item::Text { look: Some(l), .. } = it {
                if !used.contains(&i) && l.callout.is_none() {
                    boxes.push(i);
                }
            }
        }
        let mut items = items;
        let mut cards: Vec<Known> = Vec::new();
        for it in &items {
            if let Item::Card { sid, rect, .. } = it {
                let joined = self
                    .connectors
                    .iter()
                    .any(|c| [&c.from, &c.to].contains(&&Some(sid.clone())));
                if joined {
                    cards.push((sid.clone(), self.box_id(n, None, sid), *rect));
                }
            }
        }
        let free: Vec<usize> = (0..items.len())
            .filter(|i| {
                !used.contains(i)
                    && matches!(
                        &items[*i],
                        Item::Text {
                            ph: None,
                            look: None,
                            ..
                        }
                    )
            })
            .collect();
        let mut drawing = String::new();
        if !boxes.is_empty() || !cards.is_empty() {
            // the labels first: the other bare texts are placed
            let kept = self.connectors.clone();
            let (ids, lost) = (self.ids.clone(), self.lost.len());
            let (_, labels) = self.boxes_md(n, &items, &boxes, &cards, &free);
            self.connectors = kept;
            self.ids = ids;
            self.lost.truncate(lost);
            for i in free.iter().filter(|i| !labels.contains(i)) {
                if let Item::Text { rect, look, .. } = &mut items[*i] {
                    if !boxes.is_empty() && rect.2 < w * 0.7 {
                        *look = Some(BoxLook {
                            kind: "rect",
                            fill: "none".into(),
                            line: None,
                            align: "left",
                            z: usize::MAX,
                            ..Default::default()
                        });
                        boxes.push(*i);
                    }
                }
            }
            let (md, _) = self.boxes_md(n, &items, &boxes, &cards, &labels);
            drawing = md;
            used.extend(&boxes);
            used.extend(labels);
        } else {
            let lines = std::mem::take(&mut self.connectors).len();
            self.lose(LINE, n, lines);
        }
        let items = items;
        // a filled box with text on it: a callout, its short first line the title
        let mut callouts: std::collections::HashMap<usize, String> =
            std::collections::HashMap::new();
        for (b, it) in items.iter().enumerate() {
            let Item::Box { rect: br } = it else { continue };
            let inside = |r: &(f64, f64, f64, f64)| {
                r.0 >= br.0 - 0.05
                    && r.1 >= br.1 - 0.05
                    && r.0 + r.2 <= br.0 + br.2 + 0.05
                    && r.1 + r.3 <= br.1 + br.3 + 0.05
            };
            let on: Vec<usize> = items
                .iter()
                .enumerate()
                .filter(|(i, t)| {
                    !used.contains(i)
                        && matches!(t, Item::Text { rect, look: None, .. } if inside(rect))
                })
                .map(|(i, _)| i)
                .collect();
            let mut paras: Vec<Para> = on
                .iter()
                .flat_map(|i| match &items[*i] {
                    Item::Text { paras, .. } => paras.clone(),
                    _ => Vec::new(),
                })
                .filter(|p| !p.plain.trim().is_empty())
                .collect();
            if paras.is_empty() {
                continue;
            }
            used.extend(on);
            let first = &paras[0];
            let label = paras.len() > 1
                && first.plain.split_whitespace().count() <= 6
                && (first.bold || first.plain.chars().all(|c| !c.is_lowercase()));
            let title = label.then(|| paras.remove(0).plain.trim().to_string());
            let mut c = match title {
                Some(t) => format!("::: {{.callout-note title=\"{}\"}}\n", attr_text(&t)),
                None => "::: {.callout-note}\n".to_string(),
            };
            c.push_str(&paras_md(&paras));
            c.push_str("\n:::");
            callouts.insert(b, c);
        }
        // #1537: narrow text side by side, at clearly different left edges and
        // overlapping in height, is columns
        let narrow: Vec<(usize, (f64, f64, f64, f64))> = items
            .iter()
            .enumerate()
            .filter_map(|(i, it)| match it {
                Item::Text { rect, .. } if !used.contains(&i) && rect.2 < w * 0.45 => {
                    Some((i, *rect))
                }
                _ => None,
            })
            .collect();
        let mut lefts: Vec<f64> = Vec::new();
        for (_, r) in &narrow {
            if !lefts.iter().any(|l| (l - r.0).abs() < 0.4) {
                lefts.push(r.0);
            }
        }
        lefts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut col_of: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        if lefts.len() >= 2 {
            let span = |k: usize| {
                let rs: Vec<&(f64, f64, f64, f64)> = narrow
                    .iter()
                    .filter(|(_, r)| (r.0 - lefts[k]).abs() < 0.4)
                    .map(|(_, r)| r)
                    .collect();
                (
                    rs.iter().map(|r| r.1).fold(f64::MAX, f64::min),
                    rs.iter().map(|r| r.1 + r.3).fold(0.0, f64::max),
                )
            };
            let (a0, a1) = span(0);
            if (1..lefts.len()).all(|k| {
                let (b0, b1) = span(k);
                b0 < a1 && a0 < b1
            }) {
                for (i, r) in &narrow {
                    if let Some(k) = lefts.iter().position(|l| (l - r.0).abs() < 0.4) {
                        col_of.insert(*i, k);
                    }
                }
            }
        }
        let mut cols: Vec<Vec<String>> = vec![Vec::new(); lefts.len()];
        let mut cols_at: Option<usize> = None;
        let mut pictures_in_text = Vec::new();
        for (i, it) in items.iter().enumerate() {
            if used.contains(&i) {
                continue;
            }
            match it {
                Item::Picture { rect, file, alt } => {
                    let a = area(*rect);
                    let named = attrs.len();
                    let edge = rect.1 + rect.3 > h * 0.85 || rect.1 < h * 0.1;
                    // a background covers the slide; a large picture that
                    // leaves a strip is the layout's picture
                    if rect.2 >= w * 0.85 && rect.3 >= h * 0.95 {
                        attrs.push(format!("background-image=\"{file}\""));
                    } else if a >= 0.5 && !attrs.iter().any(|a| a.starts_with("picture=")) {
                        attrs.push(format!("picture=\"{file}\""));
                    } else if a < 0.04 && edge {
                        self.report.push(format!("slide {n}: a small picture at the edge (a logo?) — left out; put it in the layout"));
                    } else if rect.0 > w * 0.4
                        && rect.3 > h * 0.75
                        && !attrs.iter().any(|a| a.starts_with("picture="))
                    {
                        attrs.push(format!("picture=\"{file}\""));
                    } else {
                        pictures_in_text.push((alt_text(alt), file.clone()));
                    }
                    if attrs.len() > named && !alt.trim().is_empty() {
                        self.lose(ALT, n, 1);
                    }
                }
                Item::Text {
                    paras,
                    look:
                        Some(BoxLook {
                            callout: Some(kind),
                            ..
                        }),
                    ..
                } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    let mut rest: Vec<Para> = paras
                        .iter()
                        .filter(|p| !p.plain.trim().is_empty())
                        .cloned()
                        .collect();
                    let titled = rest.len() > 1 && rest[0].bold;
                    let head = if titled {
                        let t = rest.remove(0);
                        format!(" title=\"{}\"", attr_text(t.plain.trim()))
                    } else {
                        String::new()
                    };
                    body.push(format!(
                        "::: {{.callout-{kind}{head}}}\n{}\n:::",
                        paras_md(&rest)
                    ));
                }
                Item::Text {
                    paras, rect, ph, ..
                } => {
                    if ph.is_none() && rect.2 < w * 0.45 && !col_of.contains_key(&i) {
                        self.lose(PLACE, n, 1);
                    }
                    flush_pictures(&mut body, &mut pictures_in_text);
                    if let Some(k) = col_of.get(&i) {
                        cols_at.get_or_insert(body.len());
                        cols[*k].push(paras_md_at(paras, body_pt));
                    } else {
                        body.push(paras_md_at(paras, body_pt));
                    }
                }
                Item::Chart { sql, caption, .. } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    let cap = caption
                        .as_ref()
                        .map(|c| format!("#| fig-cap: {c}\n"))
                        .unwrap_or_default();
                    body.push(format!("```{{sql}}\n#| editable: true\n{cap}{sql}\n```"));
                }
                Item::Table { md, .. } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    body.push(md.clone());
                }
                Item::Box { .. } => {
                    if let Some(c) = callouts.remove(&i) {
                        flush_pictures(&mut body, &mut pictures_in_text);
                        body.push(c);
                    } else {
                        self.lose(SHAPE, n, 1);
                    }
                }
                Item::Card {
                    number,
                    title,
                    text,
                    picture,
                    rect,
                    title_color,
                    icon,
                    sid,
                } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    // its height as on the slide (box lengths are measured on
                    // a 13.333-inch slide)
                    let id = cards
                        .iter()
                        .find(|c| c.0 == *sid)
                        .map_or(String::new(), |c| format!("#{} ", c.1));
                    let mut a = format!("{id}.card height={:.2}in", rect.3 * 13.333 / w);
                    if let Some(i) = icon {
                        a.push_str(&format!(" icon={i}"));
                    }
                    if let Some(nb) = number {
                        a.push_str(&format!(" number={nb}"));
                    }
                    if let Some(c) = title_color {
                        a.push_str(&format!(" title-color={c}"));
                    }
                    if let Some(p) = picture {
                        a.push_str(&format!(" picture=\"{p}\""));
                    }
                    let mut c = format!("::: {{{a}}}\n");
                    if let Some(t) = title {
                        c.push_str(&format!("### {t}\n"));
                    }
                    let t = paras_md(text);
                    if !t.is_empty() {
                        c.push_str(&t);
                        c.push('\n');
                    }
                    c.push_str(":::");
                    body.push(c);
                }
            }
        }
        flush_pictures(&mut body, &mut pictures_in_text);
        if let Some(at) = cols_at {
            let block = cols
                .iter()
                .filter(|c| !c.is_empty())
                .map(|c| format!("::: {{.column}}\n{}\n:::", c.join("\n\n")))
                .collect::<Vec<_>>()
                .join("\n");
            body.insert(
                at.min(body.len()),
                format!(":::: {{.columns}}\n{block}\n::::"),
            );
        }
        if let Some(c) = side_by_side {
            body.push(c);
        }
        if !drawing.is_empty() {
            body.push(drawing);
        }
        let heading = if title.is_empty() {
            self.report
                .push(format!("slide {n}: no title found — named “Slide {n}”"));
            format!("Slide {n}")
        } else {
            title
        };
        SlideMd::Body(format!(
            "# {} {{{}}}\n{}{}",
            heading_text(&heading),
            attrs.join(" "),
            body.join("\n\n"),
            if body.is_empty() { "" } else { "\n" }
        ))
    }
}

/// The deck so far with the slide `next` joined to its last one, when `next`
/// is that slide's continuation ("Title (cont.)", as a long text is split on
/// export); a table goes on under its own header, so it stays apart.
fn continued(md: &str, next: &str) -> Option<String> {
    let title = |l: &str| Some(l.strip_prefix("# ")?.split(" {").next()?.trim().to_string());
    let (head, body) = next.split_once('\n')?;
    let base = title(head)?.strip_suffix(" (cont.)")?.to_string();
    let last = md
        .lines()
        .rev()
        .find(|l| l.starts_with("# "))
        .and_then(title)?;
    if last != base || body.trim().is_empty() || body.trim_start().starts_with('|') {
        return None;
    }
    let item = |l: Option<&str>| {
        l.is_some_and(|l| {
            let l = l.trim_start();
            l.starts_with("- ")
                || l.split_once(". ")
                    .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        })
    };
    let so_far = md.trim_end();
    let gap = if item(so_far.lines().last()) && item(body.lines().next()) {
        "\n"
    } else {
        "\n\n"
    };
    Some(format!("{so_far}{gap}{body}\n"))
}

/// The items without the lines that only repeat the description of the
/// picture they stand under: its caption, which `![…](…)` writes again.
fn without_captions(items: Vec<Item>) -> Vec<Item> {
    let same = |t: &Item| {
        let Item::Text {
            rect: r,
            paras,
            look: None,
            ..
        } = t
        else {
            return false;
        };
        let mut said = paras
            .iter()
            .map(|p| p.plain.trim())
            .filter(|t| !t.is_empty());
        let (Some(line), None) = (said.next(), said.next()) else {
            return false;
        };
        items.iter().any(|p| {
            matches!(p, Item::Picture { rect, alt, .. } | Item::Chart { rect, alt, .. }
                if alt.trim() == line
                    && (r.1 - rect.1 - rect.3).abs() < 0.3
                    && r.0 < rect.0 + rect.2
                    && rect.0 < r.0 + r.2)
        })
    };
    let keep: Vec<bool> = items.iter().map(|i| !same(i)).collect();
    // (a chart's caption is no alt text: its chunk says it)
    let said: Vec<String> = items
        .iter()
        .zip(&keep)
        .filter(|(_, k)| !**k)
        .filter_map(|(i, _)| match i {
            Item::Text { paras, .. } => {
                paras.iter().map(|p| p.plain.trim()).find(|t| !t.is_empty())
            }
            _ => None,
        })
        .map(str::to_string)
        .collect();
    let mut keep = keep.into_iter();
    items
        .into_iter()
        .filter(|_| keep.next().unwrap_or(true))
        .map(|i| match i {
            Item::Chart { rect, sql, alt, .. } => Item::Chart {
                caption: said.contains(&alt.trim().to_string()).then(|| alt.clone()),
                rect,
                sql,
                alt,
            },
            i => i,
        })
        .collect()
}

/// One text and one picture side by side, their tops level: two columns.
/// The text, the picture, and the text's share of the width (percent).
fn beside(items: &[Item], w: f64, h: f64) -> Option<(usize, usize, f64)> {
    let mut texts = items.iter().enumerate().filter_map(|(i, t)| match t {
        Item::Text {
            rect,
            ph,
            look: None,
            paras,
            ..
        } if !matches!(
            ph.as_deref(),
            Some("title" | "ctrTitle" | "subTitle" | "dt")
        ) && paras.iter().any(|p| !p.plain.trim().is_empty()) =>
        {
            Some((i, *rect))
        }
        _ => None,
    });
    let mut pictures = items.iter().enumerate().filter_map(|(i, t)| match t {
        Item::Picture { rect, .. } => Some((i, *rect)),
        _ => None,
    });
    let (Some((ti, t)), None) = (texts.next(), texts.next()) else {
        return None;
    };
    let (Some((pi, p)), None) = (pictures.next(), pictures.next()) else {
        return None;
    };
    // (a picture as tall as the slide is the layout's)
    let left = t.0 + t.2 <= p.0 + 0.1;
    let right = p.0 + p.2 <= t.0 + 0.1;
    if !(left || right) || (t.1 - p.1).abs() > 0.5 || p.3 > h * 0.75 || p.2 * p.3 < w * h * 0.04 {
        return None;
    }
    let margin = if left { t.0 } else { w - t.0 - t.2 };
    let share = t.2 / (w - 2.0 * margin - 0.3).max(1.0) * 100.0;
    (15.0..=85.0)
        .contains(&share)
        .then_some((ti, pi, share.round()))
}

/// A shape's number on its slide.
fn shape_id(el: &str) -> String {
    start_tag(el, "p:cNvPr")
        .and_then(|t| attr(t, "id"))
        .unwrap_or_default()
        .to_string()
}

/// A shape's text alignment: its first paragraph's.
fn align_of(el: &str) -> &'static str {
    match start_tag(el, "a:pPr").and_then(|t| attr(t, "algn")) {
        Some("ctr") => "center",
        Some("r") => "right",
        _ => "left",
    }
}

/// How far a point is from a rectangle's outline.
fn edge_distance(r: (f64, f64, f64, f64), p: (f64, f64)) -> f64 {
    let out = |v: f64, a: f64, b: f64| (a - v).max(v - b).max(0.0);
    let (dx, dy) = (out(p.0, r.0, r.0 + r.2), out(p.1, r.1, r.1 + r.3));
    if dx > 0.0 || dy > 0.0 {
        return dx.hypot(dy);
    }
    (p.0 - r.0)
        .min(r.0 + r.2 - p.0)
        .min(p.1 - r.1)
        .min(r.1 + r.3 - p.1)
}

/// The first colour in `x` as a box names it: a theme name where the deck
/// uses the theme (so it follows the template), else `#RRGGBB`.
fn colour_of(x: &str, theme: &[(String, String)]) -> Option<String> {
    let at = |t: &str| x.find(&format!("<a:{t} "));
    let direct = match (at("srgbClr"), at("schemeClr")) {
        (Some(a), Some(b)) => a < b,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        (None, None) => {
            let v = start_tag(x, "a:sysClr").and_then(|t| attr(t, "lastClr"))?;
            return Some(format!("#{}", v.to_ascii_uppercase()));
        }
    };
    if direct {
        let v = attr(start_tag(x, "a:srgbClr")?, "val")?.to_ascii_uppercase();
        let name = [
            ("accent1", "accent"),
            ("tx1", "ink"),
            ("bg1", "bg"),
            ("card", "card"),
            ("muted", "muted"),
            ("heading", "heading"),
        ]
        .iter()
        .find(|(k, _)| theme.iter().any(|(n, c)| n == k && *c == v))
        .map(|(_, n)| n.to_string());
        return Some(name.unwrap_or(format!("#{v}")));
    }
    let (a, b) = element_at(x, "a:schemeClr", 0)?;
    let el = &x[a..b];
    let name = match attr(start_tag(el, "a:schemeClr")?, "val")? {
        "dk1" => "tx1",
        "lt1" => "bg1",
        "dk2" => "tx2",
        "lt2" => "bg2",
        n => n,
    };
    let part = |t: &str| {
        start_tag(el, t)
            .and_then(|t| attr(t, "val"))
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| v / 100_000.0)
    };
    let (lum, off) = (part("a:lumMod"), part("a:lumOff"));
    let (shade, tint) = (part("a:shade"), part("a:tint"));
    let pct = |v: Option<f64>| v.map(|v| (v * 100.0).round() as i64);
    // the names a box has for theme colours (as the export writes them)
    if shade.is_none() && tint.is_none() {
        let known = match (name, pct(lum), pct(off)) {
            ("accent1", None, None) => "accent",
            ("tx1", None, None) => "ink",
            ("bg1", None, None) => "bg",
            ("tx2", None, None) => "heading",
            ("accent1", Some(15), Some(85)) => "card",
            ("tx1", Some(65), Some(35)) => "muted",
            ("tx1", Some(25), Some(75)) => "line",
            _ => "",
        };
        if !known.is_empty() {
            return Some(known.into());
        }
    }
    let hex = &theme.iter().find(|(n, _)| n == name)?.1;
    let ch = |k: usize| {
        u8::from_str_radix(hex.get(k..k + 2)?, 16)
            .ok()
            .map(f64::from)
    };
    let mut rgb = [ch(0)? / 255.0, ch(2)? / 255.0, ch(4)? / 255.0];
    // lighter or darker: the lightness scaled and moved (HSL, the hue and
    // saturation kept); shade towards black, tint towards white
    if lum.is_some() || off.is_some() {
        let (hi, lo) = (
            rgb.iter().copied().fold(0.0, f64::max),
            rgb.iter().copied().fold(1.0, f64::min),
        );
        let l = (hi + lo) / 2.0;
        let l2 = (l * lum.unwrap_or(1.0) + off.unwrap_or(0.0)).clamp(0.0, 1.0);
        let room = |l: f64| 1.0 - (2.0 * l - 1.0).abs();
        let k = if room(l) > 1e-6 {
            room(l2) / room(l)
        } else {
            0.0
        };
        rgb = rgb.map(|c| ((c - l) * k + l2).clamp(0.0, 1.0));
    }
    if let Some(s) = shade {
        rgb = rgb.map(|c| c * s);
    }
    if let Some(t) = tint {
        rgb = rgb.map(|c| c * t + 1.0 - t);
    }
    let b = rgb.map(|c| (c * 255.0).round() as u8);
    Some(format!("#{:02X}{:02X}{:02X}", b[0], b[1], b[2]))
}

/// A line or bar this program draws itself (the rule under a title, a
/// callout's bar): drawn again, not lost.
fn is_our_rule(sp: &str) -> bool {
    start_tag(sp, "p:cNvPr")
        .and_then(|t| Some((attr(t, "name")?, attr(t, "id")?)))
        .is_some_and(|(name, id)| {
            ["Rule", "Bar", "Accent"]
                .iter()
                .any(|k| name == format!("{k} {id}"))
        })
}

/// Alternative text as it can stand in `![…](file)`.
fn alt_text(t: &str) -> String {
    t.replace(['[', ']', '\n', '\r'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// "3 / 11", "3/11": a page number as text.
fn is_page_number(t: &str) -> bool {
    let parts: Vec<&str> = t.split('/').map(str::trim).collect();
    parts.len() == 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
}

/// A section slide (#1537): text only — one line in type of 36 pt and up,
/// at most one more short line — no pictures, cards or tables.
fn is_section(items: &[Item]) -> bool {
    let mut big = 0;
    let mut other = 0;
    for it in items {
        match it {
            Item::Text { paras, .. } => {
                let lines: Vec<&Para> = paras
                    .iter()
                    .filter(|p| !p.plain.trim().is_empty())
                    .collect();
                if lines.iter().any(|p| p.size >= 36.0) {
                    big += 1;
                } else if lines.iter().map(|p| p.plain.len()).sum::<usize>() < 120 {
                    other += 1;
                } else {
                    return false;
                }
            }
            _ => return false,
        }
    }
    big == 1 && other <= 1
}

/// The pictures waiting for the text: one paragraph, side by side.
fn flush_pictures(body: &mut Vec<String>, pics: &mut Vec<(String, String)>) {
    if pics.is_empty() {
        return;
    }
    body.push(
        pics.drain(..)
            .map(|(alt, f)| format!("![{alt}]({f})"))
            .collect::<Vec<_>>()
            .join(" "),
    );
}

/// A layout map's lines: `Old name = New name` (`#` starts a comment).
pub fn parse_map(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(|l| l.split('#').next().unwrap_or(""))
        .filter_map(|l| {
            let (a, b) = l.rsplit_once('=')?;
            let (a, b) = (a.trim(), b.trim());
            (!a.is_empty() && !b.is_empty()).then(|| (a.to_string(), b.to_string()))
        })
        .collect()
}

/// The next `tag` element at or after `from`, its end past nested ones of
/// the same name (groups in groups).
pub(crate) fn nested_at(xml: &str, tag: &str, from: usize) -> Option<(usize, usize)> {
    let (at, first_end) = element_at(xml, tag, from)?;
    let start = &xml[at..];
    if start.find('>').is_some_and(|i| start[..i].ends_with('/')) {
        return Some((at, first_end));
    }
    let close = format!("</{tag}>");
    let mut depth = 0usize;
    let mut i = at;
    while i < xml.len() {
        let rest = &xml[i..];
        let next_open = element_at(xml, tag, i).map(|(a, _)| a).filter(|a| *a >= i);
        let next_close = rest.find(&close).map(|c| i + c)?;
        match next_open {
            Some(o) if o < next_close => {
                depth += 1;
                i = o + tag.len() + 1;
            }
            _ => {
                depth = depth.saturating_sub(1);
                i = next_close + close.len();
                if depth == 0 {
                    return Some((at, i));
                }
            }
        }
    }
    None
}

/// A card: a group holding one filled box, text, and maybe a number and a
/// picture.
fn card_of(el: &str, children: &[Item], rect: (f64, f64, f64, f64)) -> Option<Item> {
    // a filled shape (box) without text among the group's own shapes
    // (an icon is a filled shape too, but no box)
    let boxed = elements(el, "p:sp").any(|sp| {
        !start_tag(sp, "p:cNvPr")
            .and_then(|t| attr(t, "name"))
            .is_some_and(|n| n.starts_with("Icon "))
            && paras_of(sp).iter().all(|p| p.plain.trim().is_empty())
            && (sp.contains("<a:solidFill>") && sp.contains("<p:spPr>")
                || sp.contains("prst=\"roundRect\""))
    });
    let texts: Vec<&Vec<Para>> = children
        .iter()
        .filter_map(|c| match c {
            Item::Text { paras, .. } => Some(paras),
            _ => None,
        })
        .collect();
    // a label (a small box with a line in it) is text, not a card
    let small = rect.2 * rect.3 < 1.2;
    if !boxed
        || small
        || texts.is_empty()
        || children.iter().any(|c| {
            matches!(
                c,
                Item::Card { .. } | Item::Table { .. } | Item::Chart { .. }
            )
        })
    {
        return None;
    }
    let mut number = None;
    let mut title = None;
    let mut title_color = None;
    // a colour other than black or grey: the title's own
    let own = |c: &Option<String>| {
        c.clone().filter(|c| {
            let v = |k: usize| {
                u8::from_str_radix(c.get(k..k + 2).unwrap_or("00"), 16).unwrap_or(0) as i32
            };
            let (r, g, b) = (v(0), v(2), v(4));
            (r - g).abs().max((g - b).abs()).max((r - b).abs()) > 40
        })
    };
    let mut text = Vec::new();
    for t in texts {
        let plain = t
            .iter()
            .map(|p| p.plain.trim())
            .collect::<Vec<_>>()
            .join(" ");
        if number.is_none()
            && plain.len() <= 3
            && !plain.is_empty()
            && plain.chars().all(|c| c.is_ascii_digit())
        {
            number = Some(plain);
        } else if title.is_none() && t.len() == 1 && t[0].bold && plain.len() < 80 {
            title = Some(plain);
            title_color = own(&t[0].color);
        } else if title.is_none() && t.len() > 1 && t[0].bold && t[0].plain.len() < 80 {
            // a bold first line over its text, in one box
            title = Some(t[0].plain.trim().to_string());
            title_color = own(&t[0].color);
            text.extend(t[1..].iter().cloned());
        } else {
            text.extend(t.iter().cloned());
        }
    }
    let picture = children
        .iter()
        .filter_map(|c| match c {
            Item::Picture { rect, file, .. } => Some((rect.2 * rect.3, file.clone())),
            _ => None,
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, f)| f);
    // the box's own number (what a connector is glued to)
    let sid = elements(el, "p:sp")
        .find(|sp| paras_of(sp).iter().all(|p| p.plain.trim().is_empty()))
        .map(shape_id)
        .unwrap_or_default();
    Some(Item::Card {
        icon: None,
        sid,
        title_color,
        rect,
        number,
        title,
        text,
        picture,
    })
}

/// A group's mapping of its children's coordinates onto its own place.
#[derive(Clone, Copy, Debug)]
struct GroupMap {
    off: (f64, f64),
    ext: (f64, f64),
    ch_off: (f64, f64),
    ch_ext: (f64, f64),
}

impl GroupMap {
    fn apply(&self, r: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        let sx = if self.ch_ext.0 > 0.0 {
            self.ext.0 / self.ch_ext.0
        } else {
            1.0
        };
        let sy = if self.ch_ext.1 > 0.0 {
            self.ext.1 / self.ch_ext.1
        } else {
            1.0
        };
        (
            self.off.0 + (r.0 - self.ch_off.0) * sx,
            self.off.1 + (r.1 - self.ch_off.1) * sy,
            r.2 * sx,
            r.3 * sy,
        )
    }
    /// This group inside `outer`: the two mappings in one.
    fn then(self, outer: GroupMap) -> GroupMap {
        let (x, y, w, h) = outer.apply((self.off.0, self.off.1, self.ext.0, self.ext.1));
        GroupMap {
            off: (x, y),
            ext: (w, h),
            ch_off: self.ch_off,
            ch_ext: self.ch_ext,
        }
    }
}

fn group_map(el: &str) -> Option<GroupMap> {
    let (a, b) = element_at(el, "p:grpSpPr", 0)?;
    let x = &el[a..b];
    let pair = |t: &str, k1: &str, k2: &str| -> Option<(f64, f64)> {
        let t = start_tag(x, t)?;
        Some((
            attr(t, k1)?.parse::<f64>().ok()? / EMU,
            attr(t, k2)?.parse::<f64>().ok()? / EMU,
        ))
    };
    let (off, ext) = (pair("a:off", "x", "y")?, pair("a:ext", "cx", "cy")?);
    // without its own child space, the children are in the group's place
    Some(GroupMap {
        off,
        ext,
        ch_off: pair("a:chOff", "x", "y").unwrap_or(off),
        ch_ext: pair("a:chExt", "cx", "cy").unwrap_or(ext),
    })
}

/// An element's own place (its first `a:xfrm`), inches.
pub(crate) fn xfrm(el: &str) -> Option<(f64, f64, f64, f64)> {
    let (a, b) = element_at(el, "a:xfrm", 0).or_else(|| element_at(el, "p:xfrm", 0))?;
    let x = &el[a..b];
    let n = |t: Option<&str>, k: &str| Some(attr(t?, k)?.parse::<f64>().ok()? / EMU);
    let (off, ext) = (start_tag(x, "a:off"), start_tag(x, "a:ext"));
    Some((n(off, "x")?, n(off, "y")?, n(ext, "cx")?, n(ext, "cy")?))
}

/// A shape's paragraphs.
pub(crate) fn paras_of(sp: &str) -> Vec<Para> {
    paras_with(sp, &[])
}

/// A run's marks: bold, italic, struck, code, and its link.
type Marks = (bool, bool, bool, bool, Option<String>);

/// Runs of text as Markdown; neighbours with the same marks are one.
fn runs_md(runs: &[(String, Marks)]) -> String {
    let mut joined: Vec<(String, Marks)> = Vec::new();
    for (t, m) in runs {
        match joined.last_mut() {
            // a space between two marked words takes the marks of the first
            Some((s, k)) if k == m || (t.trim().is_empty() && k.4.is_none()) => s.push_str(t),
            _ => joined.push((t.clone(), m.clone())),
        }
    }
    let mut md = String::new();
    for (t, (bold, italic, struck, code, link)) in &joined {
        let core = t.trim();
        if core.is_empty() {
            md.push_str(t);
            continue;
        }
        let lead = &t[..t.len() - t.trim_start().len()];
        let trail = &t[t.trim_end().len()..];
        md.push_str(lead);
        let mut x = if *code && !core.contains('`') {
            format!("`{core}`")
        } else {
            md_escape(core)
        };
        // (marks that would touch the ones before can't be told apart)
        let touching = md.ends_with('*');
        x = match (bold, italic) {
            _ if touching => x,
            (true, true) => format!("*__{x}__*"),
            (true, false) => format!("**{x}**"),
            (false, true) => format!("*{x}*"),
            _ => x,
        };
        if *struck {
            x = format!("~~{x}~~");
        }
        if let Some(url) = link {
            x = format!("[{x}]({url})");
        }
        md.push_str(&x);
        md.push_str(trail);
    }
    md
}

/// A shape's paragraphs, its links through the slide's relationships.
fn paras_with(sp: &str, rels: &[(String, String)]) -> Vec<Para> {
    let Some((a, b)) = element_at(sp, "p:txBody", 0) else {
        return Vec::new();
    };
    let body = &sp[a..b];
    elements(body, "a:p")
        .map(|p| {
            let mut runs: Vec<(String, Marks)> = Vec::new();
            let mut plain = String::new();
            let mut size: f64 = 0.0;
            let mut all_bold = true;
            let mut any = false;
            let mut color: Option<String> = None;
            let mut from = 0;
            while let Some((ra, rb)) = ["a:r", "a:br"]
                .iter()
                .filter_map(|t| element_at(p, t, from))
                .min_by_key(|x| x.0)
            {
                from = rb;
                let r = &p[ra..rb];
                if r.starts_with("<a:br") {
                    runs.push((" ".into(), Marks::default()));
                    plain.push(' ');
                    continue;
                }
                let t: String = elements(r, "a:t")
                    .map(|t| {
                        let inner = t
                            .find('>')
                            .map_or("", |i| &t[i + 1..t.len().saturating_sub(6)]);
                        unescape(inner)
                    })
                    .collect();
                if t.is_empty() {
                    continue;
                }
                let rpr = start_tag(r, "a:rPr");
                let props = element_at(r, "a:rPr", 0).map_or("", |(a, b)| &r[a..b]);
                if color.is_none() {
                    color = start_tag(props, "a:srgbClr")
                        .and_then(|t| attr(t, "val"))
                        .map(str::to_ascii_uppercase);
                }
                let on = |k: &str| rpr.and_then(|t| attr(t, k)) == Some("1");
                let bold = on("b");
                let struck = rpr
                    .and_then(|t| attr(t, "strike"))
                    .is_some_and(|v| v != "noStrike");
                let code = start_tag(props, "a:latin")
                    .and_then(|t| attr(t, "typeface"))
                    .is_some_and(|f| {
                        let f = f.to_ascii_lowercase();
                        ["consolas", "courier", "mono", "menlo"]
                            .iter()
                            .any(|m| f.contains(m))
                    });
                let link = start_tag(props, "a:hlinkClick")
                    .and_then(|t| attr(t, "r:id"))
                    .and_then(|id| rels.iter().find(|(i, _)| i == id))
                    .and_then(|(_, target)| web_link(target));
                if let Some(sz) = rpr
                    .and_then(|t| attr(t, "sz"))
                    .and_then(|v| v.parse::<f64>().ok())
                {
                    size = size.max(sz / 100.0);
                }
                any |= !t.trim().is_empty();
                if !t.trim().is_empty() && !bold {
                    all_bold = false;
                }
                plain.push_str(&t);
                runs.push((t, (bold, on("i"), struck, code, link)));
            }
            let ppr = start_tag(p, "a:pPr");
            let level = ppr
                .and_then(|t| attr(t, "lvl"))
                .and_then(|l| l.parse::<usize>().ok())
                .unwrap_or(0);
            let numbered = p.contains("<a:buAutoNum");
            let no_bullet = p.contains("<a:buNone");
            Para {
                md: runs_md(&runs),
                plain,
                bullet: p.contains("<a:buChar") || numbered || level > 0 && !no_bullet,
                size: if size == 0.0 { 18.0 } else { size },
                bold: any && all_bold,
                color,
                level,
                numbered,
                no_bullet,
                start: start_tag(p, "a:buAutoNum")
                    .and_then(|t| attr(t, "startAt"))
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 1),
                marked: runs.iter().any(|(t, (_, i, s, c, l))| {
                    !t.trim().is_empty() && (*i || *s || *c || l.is_some())
                }),
            }
        })
        .collect()
}

/// A relationship's target as a link of the deck: a web or mail address, as
/// it can stand in `[…](url)`.
fn web_link(target: &str) -> Option<String> {
    let t = unescape(target);
    let at = ["https://", "http://", "mailto:"]
        .iter()
        .find_map(|s| t.find(s))?;
    Some(
        t[at..]
            .replace(' ', "%20")
            .replace('(', "%28")
            .replace(')', "%29"),
    )
}

/// Paragraphs as Markdown: bullets as a list, the rest as paragraphs.
fn paras_md(paras: &[Para]) -> String {
    paras_md_at(paras, 0.0)
}

/// [`paras_md`] on a slide whose text is set at `body` points: a short bold
/// line much larger is a block heading (`###`), a short bold line in capitals
/// set smaller a label (`####`).
fn paras_md_at(paras: &[Para], body: f64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut list = String::new();
    // the items so far at each open list level
    let mut counts: Vec<(usize, bool)> = Vec::new();
    for p in paras.iter().filter(|p| !p.plain.trim().is_empty()) {
        let t = p.plain.trim();
        let short = t.chars().count() <= 60 && !p.bullet && body > 0.0;
        let style = if short && p.bold && p.size >= body * 1.25 {
            Some("###")
        } else if short
            && p.bold
            && p.size > 0.0
            && p.size <= body + 0.01
            && t.split_whitespace().count() <= 6
            && !t.chars().any(char::is_lowercase)
        {
            Some("####")
        } else {
            None
        };
        if let Some(h) = style {
            if !list.is_empty() {
                out.push(std::mem::take(&mut list).trim_end().to_string());
            }
            out.push(format!("{h} {}", md_escape(t)));
            continue;
        }
        if p.bullet {
            // a level is at most one deeper than the item above it
            let level = if list.is_empty() {
                counts.clear();
                0
            } else {
                p.level.min(counts.len())
            };
            counts.truncate(level + 1);
            // a new list, or one of the other kind, counts from its start
            if counts.get(level).is_none_or(|c| c.1 != p.numbered) {
                counts.truncate(level);
                counts.push((p.start.map_or(0, |s| s - 1), p.numbered));
            }
            counts[level].0 += 1;
            let mark = if p.numbered {
                format!("{}.", counts[level].0)
            } else {
                "-".into()
            };
            list.push_str(&format!("{}{mark} {}\n", "    ".repeat(level), p.md.trim()));
        } else {
            if !list.is_empty() {
                out.push(std::mem::take(&mut list).trim_end().to_string());
            }
            out.push(
                p.md.split(' ')
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
    }
    if !list.is_empty() {
        out.push(list.trim_end().to_string());
    }
    out.join("\n\n")
}

/// A table as Markdown (its first row the header).
fn table_md(el: &str) -> String {
    let rows: Vec<Vec<String>> = elements(el, "a:tr")
        .map(|tr| {
            elements(tr, "a:tc")
                .map(|tc| {
                    paras_of(&format!("<p:txBody>{tc}</p:txBody>"))
                        .iter()
                        .map(|p| p.md.trim().replace('|', "\\|"))
                        .filter(|t| !t.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect()
        })
        .collect();
    let Some(head) = rows.first() else {
        return String::new();
    };
    // a column's alignment: its last row's
    let last = elements(el, "a:tr").last().unwrap_or("");
    let mut marks: Vec<&str> = elements(last, "a:tc")
        .map(
            |tc| match start_tag(tc, "a:pPr").and_then(|t| attr(t, "algn")) {
                Some("r") => "---:",
                Some("ctr") => ":---:",
                _ => "---",
            },
        )
        .collect();
    marks.resize(head.len(), "---");
    let mut s = format!("| {} |\n|{}|\n", head.join(" | "), marks.join("|"));
    for r in &rows[1..] {
        s.push_str(&format!("| {} |\n", r.join(" | ")));
    }
    s.trim_end().to_string()
}

/// A picture cropped by `crop` (l, t, r, b: fractions), in its own format
/// (PNG or JPEG); `None` when there is nothing to crop or it can't be read.
fn crop_picture(bytes: &[u8], ext: &str, crop: [f64; 4]) -> Option<(Vec<u8>, String)> {
    if crop.iter().all(|c| *c <= 0.0) {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width() as f64, img.height() as f64);
    let (x0, y0) = ((w * crop[0]).round(), (h * crop[1]).round());
    let (x1, y1) = ((w * (1.0 - crop[2])).round(), (h * (1.0 - crop[3])).round());
    if x1 - x0 < 2.0 || y1 - y0 < 2.0 {
        return None;
    }
    let cut = img.crop_imm(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32);
    let mut out = std::io::Cursor::new(Vec::new());
    let (fmt, ext) = if matches!(ext, "jpg" | "jpeg") {
        (image::ImageFormat::Jpeg, "jpg")
    } else {
        (image::ImageFormat::Png, "png")
    };
    let cut = if fmt == image::ImageFormat::Jpeg {
        image::DynamicImage::ImageRgb8(cut.to_rgb8())
    } else {
        cut
    };
    cut.write_to(&mut out, fmt).ok()?;
    Some((out.into_inner(), ext.to_string()))
}

fn looks_like_date(p: &[Para]) -> bool {
    p.len() == 1 && {
        let t = p[0].plain.trim();
        t.len() <= 12
            && t.chars().filter(|c| c.is_ascii_digit()).count() >= 4
            && t.chars().all(|c| c.is_ascii_digit() || "./- ".contains(c))
    }
}

pub(crate) fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Text that Markdown would read as markup, escaped.
fn md_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '*' | '_' | '`' | '[' | ']' | '<' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A heading's text: no `{` that would read as attributes.
fn heading_text(s: &str) -> String {
    one_space(&s.replace('{', "(").replace('}', ")"))
}
fn attr_text(s: &str) -> String {
    one_space(&s.replace('"', "'"))
}
/// Runs of spaces and line breaks (as decks set them to push text around)
/// as one space.
fn one_space(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn yaml(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";

    fn xf(x: f64, y: f64, w: f64, h: f64) -> String {
        let e = |v: f64| (v * EMU) as i64;
        format!(
            "<a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>",
            e(x),
            e(y),
            e(w),
            e(h)
        )
    }
    fn sp(ph: &str, r: (f64, f64, f64, f64), runs: &[(&str, bool, u32)]) -> String {
        let paras: String = runs
            .iter()
            .map(|(t, b, sz)| {
                format!(
                    "<a:p><a:r><a:rPr sz=\"{sz}\"{}/><a:t>{t}</a:t></a:r></a:p>",
                    if *b { " b=\"1\"" } else { "" }
                )
            })
            .collect();
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"s\"/><p:cNvSpPr/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr/>{paras}</p:txBody></p:sp>",
            xf(r.0, r.1, r.2, r.3)
        )
    }
    fn pic(rid: &str, r: (f64, f64, f64, f64), crop: &str) -> String {
        format!(
            "<p:pic><p:nvPicPr><p:cNvPr id=\"3\" name=\"p\"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{rid}\"/>{crop}<a:stretch/></p:blipFill><p:spPr>{}</p:spPr></p:pic>",
            xf(r.0, r.1, r.2, r.3)
        )
    }
    fn slide(body: &str, hidden: bool) -> String {
        format!(
            "<p:sld {NS}{}><p:cSld><p:spTree><p:nvGrpSpPr/><p:grpSpPr/>{body}</p:spTree></p:cSld></p:sld>",
            if hidden { " show=\"0\"" } else { "" }
        )
    }

    /// #1530: a deck becomes a Markdown deck — the title slide as front
    /// matter, a heading per shown slide on its layout with its subtitle,
    /// a card from a group, a picture cropped into assets/, a table, an
    /// agenda from a column of numbers; a hidden slide is reported.
    #[test]
    fn imports_a_deck() {
        let png = {
            let mut pm = resvg::tiny_skia::Pixmap::new(100, 50).unwrap();
            pm.fill(resvg::tiny_skia::Color::from_rgba8(10, 20, 30, 255));
            pm.encode_png().unwrap()
        };
        let layout = |name: &str| {
            format!("<p:sldLayout {NS}><p:cSld name=\"{name}\"><p:spTree/></p:cSld></p:sldLayout>")
        };
        let rels = |extra: &str| {
            format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rL\" Type=\"x/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>{extra}</Relationships>")
        };
        let title_ph = "<p:ph type=\"title\"/>";
        let s1 = slide(
            &(sp(
                "<p:ph type=\"ctrTitle\"/>",
                (0.3, 3.0, 8.0, 0.8),
                &[("Big Deck", true, 2400)],
            ) + &sp(
                "<p:ph type=\"subTitle\" idx=\"1\"/>",
                (0.3, 4.0, 6.0, 0.5),
                &[("Insights", false, 1600)],
            )),
            false,
        );
        let card = format!(
            "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"9\" name=\"g\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"{}\" cy=\"{}\"/></a:xfrm></p:grpSpPr>\
<p:sp><p:nvSpPr><p:cNvPr id=\"4\" name=\"box\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"roundRect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"FFFFFF\"/></a:solidFill></p:spPr></p:sp>{}{}{}{}</p:grpSp>",
            (0.4 * EMU) as i64, (1.0 * EMU) as i64, (3.0 * EMU) as i64, (4.0 * EMU) as i64, (3.0 * EMU) as i64, (4.0 * EMU) as i64,
            xf(0.0, 0.0, 3.0, 4.0),
            sp("", (0.2, 0.2, 0.4, 0.4), &[("01", true, 1300)]),
            sp("", (0.2, 0.7, 2.6, 0.4), &[("Scale", true, 1400)]),
            sp("", (0.2, 1.2, 2.6, 1.0), &[("More than 600 partners.", false, 1000)]),
            pic("rI", (0.2, 2.5, 2.6, 1.4), ""),
        );
        let s2 = slide(
            &(sp(title_ph, (0.4, 0.2, 9.0, 0.5), &[("Cards", true, 1700)])
                + &sp("", (0.4, 0.7, 9.0, 0.3), &[("The lead line", false, 1100)])
                + &card
                + &pic("rI", (5.0, 1.0, 4.0, 3.0), "<a:srcRect l=\"50000\"/>")),
            false,
        );
        let agenda: String = (1..=3)
            .map(|k| {
                let y = 1.5 + k as f64 * 0.6;
                sp("", (0.3, y, 0.5, 0.4), &[(&k.to_string(), true, 3000)])
                    + &sp(
                        "",
                        (1.0, y, 5.0, 0.4),
                        &[
                            (&format!("Item {k}"), true, 1200),
                            ("what it is", false, 1200),
                        ],
                    )
            })
            .collect();
        let s3 = slide(
            &(sp(title_ph, (0.3, 0.3, 9.0, 1.0), &[("Agenda", true, 4000)]) + &agenda),
            false,
        );
        let tbl = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"7\" name=\"t\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x=\"457200\" y=\"914400\"/><a:ext cx=\"4572000\" cy=\"914400\"/></p:xfrm><a:graphic><a:graphicData><a:tbl><a:tr><a:tc><a:txBody><a:p><a:r><a:t>A</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>B</a:t></a:r></a:p></a:txBody></a:tc></a:tr><a:tr><a:tc><a:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></a:txBody></a:tc><a:tc><a:txBody><a:p><a:r><a:t>2</a:t></a:r></a:p></a:txBody></a:tc></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>";
        let s4 = slide(
            &(sp(title_ph, (0.4, 0.2, 9.0, 0.5), &[("Numbers", true, 1700)]) + tbl),
            false,
        );
        let s5 = slide(
            &sp(title_ph, (0.4, 0.2, 9.0, 0.5), &[("Hidden", true, 1700)]),
            true,
        );
        let img_rel = "<Relationship Id=\"rI\" Type=\"x/image\" Target=\"../media/image1.png\"/>";
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("ppt/presentation.xml".into(), format!("<p:presentation {NS}><p:sldIdLst><p:sldId id=\"256\" r:id=\"r1\"/><p:sldId id=\"257\" r:id=\"r2\"/><p:sldId id=\"258\" r:id=\"r3\"/><p:sldId id=\"259\" r:id=\"r4\"/><p:sldId id=\"260\" r:id=\"r5\"/></p:sldIdLst><p:sldSz cx=\"9144000\" cy=\"5143500\"/></p:presentation>").into_bytes()),
            ("ppt/_rels/presentation.xml.rels".into(), format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{}</Relationships>", (1..=5).map(|k| format!("<Relationship Id=\"r{k}\" Type=\"x/slide\" Target=\"slides/slide{k}.xml\"/>")).collect::<String>()).into_bytes()),
            ("ppt/slideLayouts/slideLayout1.xml".into(), layout("Content").into_bytes()),
            ("ppt/media/image1.png".into(), png),
        ];
        for (k, s) in [s1, s2, s3, s4, s5].into_iter().enumerate() {
            files.push((format!("ppt/slides/slide{}.xml", k + 1), s.into_bytes()));
            files.push((
                format!("ppt/slides/_rels/slide{}.xml.rels", k + 1),
                rels(img_rel).into_bytes(),
            ));
        }
        let pptx = crate::report_docx::zip(&files).unwrap();
        let map = parse_map("Content = Title Only  # the template's\n");
        let imp = import(&pptx, &map, "brand.potx").unwrap();
        let md = &imp.md;
        assert!(md.starts_with("---\ntitle: \"Big Deck\"\nsubtitle: \"Insights\"\nformat: slides\nreference-doc: brand.potx\n---\n"), "{md}");
        assert!(
            md.contains("# Cards {layout=\"Title Only\" subtitle=\"The lead line\"}"),
            "{md}"
        );
        assert!(md.contains("![](assets/s2-2.png)"), "{md}");
        assert!(md.contains("::: {.card height=5.33in number=01 picture=\"assets/s2-1.png\"}\n### Scale\nMore than 600 partners.\n:::"), "{md}");
        assert!(
            md.contains(
                "1. **Item 1** what it is\n2. **Item 2** what it is\n3. **Item 3** what it is"
            ),
            "{md}"
        );
        assert!(
            md.contains("# Numbers {layout=\"Title Only\"}\n| A | B |\n|---|---|\n| 1 | 2 |"),
            "{md}"
        );
        assert!(!md.contains("Hidden"));
        assert!(
            imp.report.iter().any(|r| r == "slide 5: hidden — left out"),
            "{:?}",
            imp.report
        );
        // the second picture cropped to its right half
        let cropped = &imp
            .assets
            .iter()
            .find(|(n, _)| n == "assets/s2-2.png")
            .unwrap()
            .1;
        let img = image::load_from_memory(cropped).unwrap();
        assert_eq!((img.width(), img.height()), (50, 50));
    }

    /// A title slide whose title placeholder holds a brand line takes its
    /// (larger) subtitle as the title and a date at its end as the date; a
    /// tinted box with text on it is a callout; large bold lines are block
    /// headings, short bold capitals labels.
    #[test]
    fn callouts_headings_and_a_brand_title() {
        let title_ph = "<p:ph type=\"title\"/>";
        let s1 = slide(
            &(sp(
                "<p:ph type=\"ctrTitle\"/>",
                (3.0, 2.0, 8.0, 1.0),
                &[("Brand", true, 1900)],
            ) + &sp(
                "<p:ph type=\"subTitle\" idx=\"1\"/>",
                (1.0, 4.0, 10.0, 0.8),
                &[
                    ("The real title", false, 3200),
                    ("A line 02.05.2026", false, 1800),
                ],
            )),
            false,
        );
        let tint = format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"5\" name=\"b\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val=\"DBF0EE\"/></a:solidFill></p:spPr></p:sp>",
            xf(0.5, 4.0, 9.0, 0.9)
        );
        let s2 = slide(
            &(sp(title_ph, (0.4, 0.2, 9.0, 0.5), &[("Options", true, 2600)])
                + &sp("", (0.4, 1.2, 9.0, 0.4), &[("Option one", true, 1700)])
                + &sp("", (0.4, 1.7, 9.0, 0.3), &[("STRENGTH", true, 950)])
                + &sp(
                    "",
                    (0.4, 2.0, 9.0, 1.0),
                    &[("It runs already in many places.", false, 1150)],
                )
                + &tint
                + &sp("", (0.6, 4.1, 8.0, 0.3), &[("WHAT IT MEANS", true, 1000)])
                + &sp("", (0.6, 4.4, 8.0, 0.4), &[("Test it first.", false, 1200)])),
            false,
        );
        let rels = "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rL\" Type=\"x/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/></Relationships>";
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("ppt/presentation.xml".into(), format!("<p:presentation {NS}><p:sldIdLst><p:sldId id=\"256\" r:id=\"r1\"/><p:sldId id=\"257\" r:id=\"r2\"/></p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/></p:presentation>").into_bytes()),
            ("ppt/_rels/presentation.xml.rels".into(), "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"r1\" Type=\"x/slide\" Target=\"slides/slide1.xml\"/><Relationship Id=\"r2\" Type=\"x/slide\" Target=\"slides/slide2.xml\"/></Relationships>".as_bytes().to_vec()),
            ("ppt/slideLayouts/slideLayout1.xml".into(), format!("<p:sldLayout {NS}><p:cSld name=\"Content\"><p:spTree/></p:cSld></p:sldLayout>").into_bytes()),
        ];
        for (k, s) in [s1, s2].into_iter().enumerate() {
            files.push((format!("ppt/slides/slide{}.xml", k + 1), s.into_bytes()));
            files.push((
                format!("ppt/slides/_rels/slide{}.xml.rels", k + 1),
                rels.as_bytes().to_vec(),
            ));
        }
        let pptx = crate::report_docx::zip(&files).unwrap();
        let md = import(&pptx, &[], "brand.potx").unwrap().md;
        assert!(
            md.starts_with(
                "---\ntitle: \"The real title\"\nsubtitle: \"A line\"\ndate: \"02.05.2026\"\n"
            ),
            "{md}"
        );
        assert!(
            md.contains("### Option one\n\n#### STRENGTH\n\nIt runs already"),
            "{md}"
        );
        assert!(
            md.contains("::: {.callout-note title=\"WHAT IT MEANS\"}\nTest it first.\n:::"),
            "{md}"
        );
    }

    /// A deck of one title slide and `slides` as a file; their rels' extra
    /// entries and further parts beside them.
    fn deck(slides: &[(String, &str)], more: &[(&str, String)]) -> Vec<u8> {
        let first = slide(
            &sp(
                "<p:ph type=\"ctrTitle\"/>",
                (1.0, 2.0, 8.0, 1.0),
                &[("Deck", true, 4000)],
            ),
            false,
        );
        let all: Vec<(String, &str)> = std::iter::once((first, ""))
            .chain(slides.iter().cloned())
            .collect();
        let ids: String = (1..=all.len())
            .map(|k| format!("<p:sldId id=\"{}\" r:id=\"r{k}\"/>", 255 + k))
            .collect();
        let pr: String = (1..=all.len())
            .map(|k| {
                format!(
                    "<Relationship Id=\"r{k}\" Type=\"x/slide\" Target=\"slides/slide{k}.xml\"/>"
                )
            })
            .collect();
        let rel = |x: &str| {
            format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{x}</Relationships>").into_bytes()
        };
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("ppt/presentation.xml".into(), format!("<p:presentation {NS}><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"12192000\" cy=\"6858000\"/></p:presentation>").into_bytes()),
            ("ppt/_rels/presentation.xml.rels".into(), rel(&pr)),
            ("ppt/slideLayouts/slideLayout1.xml".into(), format!("<p:sldLayout {NS}><p:cSld name=\"Content\"><p:spTree>{}</p:spTree></p:cSld></p:sldLayout>",
                sp("<p:ph idx=\"1\"/>", (0.5, 1.5, 5.0, 4.0), &[]).replace("<a:bodyPr/>", "<a:bodyPr/><a:lstStyle><a:lvl1pPr><a:buChar char=\"•\"/></a:lvl1pPr></a:lstStyle>")
                + &sp("<p:ph idx=\"2\"/>", (7.0, 1.5, 5.0, 4.0), &[])).into_bytes()),
        ];
        for (k, (x, r)) in all.iter().enumerate() {
            files.push((
                format!("ppt/slides/slide{}.xml", k + 1),
                x.clone().into_bytes(),
            ));
            files.push((format!("ppt/slides/_rels/slide{}.xml.rels", k + 1), rel(&format!("<Relationship Id=\"rL\" Type=\"x/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/>{r}"))));
        }
        for (n, x) in more {
            files.push((n.to_string(), x.clone().into_bytes()));
        }
        crate::report_docx::zip(&files).unwrap()
    }

    /// #1597: whatever is on a slide is in the Markdown or in the report —
    /// nothing goes without a word. One feature a row: its XML, then what
    /// the Markdown or a report line must say.
    #[test]
    fn nothing_is_lost_without_a_word() {
        let title = sp(
            "<p:ph type=\"title\"/>",
            (0.5, 0.3, 11.0, 0.8),
            &[("Slide", true, 2800)],
        );
        let body = |paras: &str| {
            format!("<p:sp><p:nvSpPr><p:cNvPr id=\"8\" name=\"t\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}</p:spPr><p:txBody><a:bodyPr/>{paras}</p:txBody></p:sp>", xf(0.5, 1.5, 11.0, 4.0))
        };
        let r = |attrs: &str, inner: &str, t: &str| {
            format!("<a:r><a:rPr sz=\"1600\"{attrs}>{inner}</a:rPr><a:t>{t}</a:t></a:r>")
        };
        let shape = |props: &str, text: &str, rot: &str| {
            format!("<p:sp><p:nvSpPr><p:cNvPr id=\"9\" name=\"s\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}{props}</p:spPr><p:txBody><a:bodyPr/><a:p>{text}</a:p></p:txBody></p:sp>", xf(1.0, 2.0, 2.0, 1.0).replace("<a:xfrm>", &format!("<a:xfrm{rot}>")))
        };
        let tc = |a: &str, p: &str, t: &str| {
            format!("<a:tc{a}><a:txBody><a:p>{p}<a:r><a:t>{t}</a:t></a:r></a:p></a:txBody></a:tc>")
        };
        let table = |rows: &str| {
            format!("<p:graphicFrame><p:xfrm><a:off x=\"457200\" y=\"914400\"/><a:ext cx=\"4572000\" cy=\"914400\"/></p:xfrm><a:graphic><a:graphicData><a:tbl>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>")
        };
        let after = |x: &str| format!("</p:spTree></p:cSld>{x}<p:cSld><p:spTree>");
        let link = "<Relationship Id=\"rX\" Type=\"x/hyperlink\" Target=\"https://duckdb.org/a(b)?x=1&amp;y=2\" TargetMode=\"External\"/>";
        let rows: Vec<(&str, String, &str, &str)> = vec![
            ("title marks", sp("<p:ph type=\"subTitle\" idx=\"1\"/>", (0.5, 1.1, 9.0, 0.4), &[("sub", false, 1600)]).replace(" sz=", " i=\"1\" sz="), "", "1 title or subtitle with italic"),
            ("bold", body(&format!("<a:p>{0}</a:p><a:p>{0}</a:p>", r(" b=\"1\"", "", "loud") + &r("", "", " word"))), "", "**loud** word"),
            ("italic", body(&format!("<a:p>{}</a:p>", r("", "", "a ") + &r(" i=\"1\"", "", "soft"))), "", "a *soft*"),
            ("both", body(&format!("<a:p>{}</a:p>", r("", "", "a ") + &r(" b=\"1\" i=\"1\"", "", "x"))), "", "a *__x__*"),
            ("struck", body(&format!("<a:p>{}</a:p>", r(" strike=\"sngStrike\"", "", "old"))), "", "~~old~~"),
            ("code", body(&format!("<a:p>{}</a:p>", r("", "<a:latin typeface=\"Consolas\"/>", "x_y"))), "", "`x_y`"),
            ("link", body(&format!("<a:p>{}</a:p>", r("", "<a:hlinkClick r:id=\"rX\"/>", "site"))), link, "[site](https://duckdb.org/a%28b%29?x=1&y=2)"),
            ("underline", body(&format!("<a:p>{}</a:p>", r(" u=\"sng\"", "", "under"))), "", "1 underlined or highlighted text"),
            ("field", body(&format!("<a:p>{}<a:fld id=\"x\" type=\"datetime1\"><a:t>1/1</a:t></a:fld></a:p>", r("", "", "on "))), "", "1 field (a date"),
            ("levels", body(&["", " lvl=\"1\"", " lvl=\"2\"", ""].iter().map(|l| format!("<a:p><a:pPr{l}><a:buChar char=\"•\"/></a:pPr>{}</a:p>", r("", "", "item"))).collect::<String>()), "", "- item\n    - item\n        - item\n- item"),
            ("numbers", body(&(1..=2).map(|k| format!("<a:p><a:pPr><a:buAutoNum type=\"arabicPeriod\"/></a:pPr>{}</a:p>", r("", "", &format!("step {k}")))).collect::<String>()), "", "1. step 1\n2. step 2"),
            ("layout bullets", "<p:sp><p:nvSpPr><p:cNvPr id=\"8\" name=\"t\"/><p:cNvSpPr/><p:nvPr><p:ph idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>left</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"9\" name=\"t\"/><p:cNvSpPr/><p:nvPr><p:ph idx=\"2\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>right</a:t></a:r></a:p></p:txBody></p:sp>".into(), "", "::: {.column}\n- left\n:::\n::: {.column}\nright\n:::"),
            ("loose connector", format!("<p:cxnSp><p:nvCxnSpPr/><p:spPr>{}</p:spPr></p:cxnSp>", xf(1.0, 1.0, 2.0, 0.0)), "", "1 line or arrow"),
            ("box", shape("<a:prstGeom prst=\"ellipse\"/><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill>", &r("", "", "round"), ""), "", " .box left=1in top=2in width=2in height=1in shape=ellipse fill=#FF0000 align=left}\nround\n:::"),
            ("other form", shape("<a:prstGeom prst=\"hexagon\"/><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill>", &r("", "", "six"), ""), "", "1 shape of another form"),
            ("gradient", shape("<a:prstGeom prst=\"rect\"/><a:gradFill><a:gsLst><a:gs pos=\"0\"><a:srgbClr val=\"00FF00\"/></a:gs></a:gsLst></a:gradFill>", &r("", "", "g"), ""), "", "1 gradient, pattern or picture fill"),
            ("shape text", shape("<a:prstGeom prst=\"ellipse\"/>", &r("", "", "round"), ""), "", "round"),
            ("place", shape("", &r("", "", "off here"), ""), "", "1 text box with its own place"),
            ("empty shape", shape("<a:prstGeom prst=\"star5\"/>", "", ""), "", "1 shape without text"),
            ("rotation", shape("", &r("", "", "tilted"), " rot=\"2700000\""), "", "1 rotated shape"),
            ("formula", body("<a:p><m:oMath><m:r/></m:oMath></a:p>"), "", "1 formula"),
            ("merged", table(&format!("<a:tr>{}{}</a:tr>", tc(" gridSpan=\"2\"", "", "A"), tc(" hMerge=\"1\"", "", ""))), "", "1 merged table cell"),
            ("alignment", table(&format!("<a:tr>{0}{0}</a:tr><a:tr>{1}{2}</a:tr>", tc("", "", "H"), tc("", "<a:pPr algn=\"r\"/>", "1"), tc("", "<a:pPr algn=\"ctr\"/>", "2"))), "", "|---:|:---:|"),
            ("chart", "<p:graphicFrame><p:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"9\" cy=\"9\"/></p:xfrm><a:graphic/></p:graphicFrame>".into(), "", "a chart or diagram"),
            ("picture", pic("rNone", (1.0, 2.0, 3.0, 2.0), ""), "", "1 picture that can't be read"),
            ("ink", "<p:contentPart r:id=\"r\"/>".into(), "", "1 ink drawing"),
            ("footer", sp("<p:ph type=\"ftr\" idx=\"11\"/>", (1.0, 7.0, 3.0, 0.3), &[("Secret", false, 900)]), "", "1 footer or date"),
            ("number", sp("", (11.0, 5.0, 0.5, 0.3), &[("07", false, 1200)]), "", "1 number on its own"),
            ("animation", after("<p:timing><p:cTn presetClass=\"entr\"/></p:timing>"), "", "1 slide with animations"),
            ("transition", after("<p:transition><p:fade/></p:transition>"), "", "1 slide transition"),
            ("background", after("<p:bg><p:bgPr/></p:bg>"), "", "1 slide with its own background"),
            ("comments", String::new(), "<Relationship Id=\"rC\" Type=\"x/comments\" Target=\"../comments/comment1.xml\"/>", "1 slide with comments"),
            ("notes", String::new(), "<Relationship Id=\"rN\" Type=\"x/notesSlide\" Target=\"../notesSlides/notesSlide1.xml\"/>", "::: notes\nSay it.\nThen this.\n:::"),
        ];
        let notes = format!(
            "<p:notes {NS}><p:cSld><p:spTree>{}</p:spTree></p:cSld></p:notes>",
            sp(
                "<p:ph type=\"body\" idx=\"1\"/>",
                (1.0, 1.0, 1.0, 1.0),
                &[("Say it.", false, 1200), ("Then this.", false, 1200)]
            )
        );
        let mut missing = Vec::new();
        for (name, xml, rels, want) in &rows {
            let x = slide(&(title.clone() + xml), false);
            let b = deck(
                &[(x, rels)],
                &[("ppt/notesSlides/notesSlide1.xml", notes.clone())],
            );
            let imp = import(&b, &[], "t.potx").unwrap();
            if !imp.md.contains(want) && !imp.report.iter().any(|l| l.contains(want)) {
                missing.push(format!("{name}: {want:?}\n{}\n{:?}", imp.md, imp.report));
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n\n"));

        // a plain slide has nothing to report; one line for all slides alike
        let plain = slide(
            &(title.clone() + &body(&format!("<a:p>{}</a:p>", r("", "", "text")))),
            false,
        );
        let imp = import(&deck(&[(plain, "")], &[]), &[], "t.potx").unwrap();
        assert!(imp.report.is_empty(), "{:?}", imp.report);
        let line = slide(&(title + &rows[12].1), false);
        let imp = import(&deck(&[(line.clone(), ""), (line, "")], &[]), &[], "t.potx").unwrap();
        assert_eq!(imp.report.len(), 1, "{:?}", imp.report);
        assert!(imp.report[0].starts_with("slides 2, 3: 2 lines or arrows — "));
    }

    /// #1597: a title slide's further text is named, not dropped.
    #[test]
    fn a_title_slides_other_text_is_reported() {
        let b = deck(&[], &[]);
        let imp = import(&b, &[], "t.potx").unwrap();
        assert!(imp.report.is_empty(), "{:?}", imp.report);
        let mut parts = unzip(&b).unwrap();
        for (n, d) in parts
            .iter_mut()
            .filter(|(n, _)| n.ends_with("slides/slide1.xml"))
        {
            let x = String::from_utf8(d.clone()).unwrap();
            assert!(n.contains("slide1"));
            *d = x
                .replace(
                    "</p:spTree>",
                    &(sp("", (1.0, 6.0, 4.0, 0.4), &[("Draft only", false, 1200)]) + "</p:spTree>"),
                )
                .into_bytes();
        }
        let imp = import(&crate::report_docx::zip(&parts).unwrap(), &[], "t.potx").unwrap();
        assert!(
            imp.report
                .iter()
                .any(|l| l.contains("slide 1: “Draft only” — left out")),
            "{:?}",
            imp.report
        );
    }
}

#[cfg(test)]
mod tests_1537 {
    use super::*;

    fn text(size: f64, t: &str) -> Item {
        Item::Text {
            rect: (0.0, 0.0, 1.0, 1.0),
            ph: None,
            idx: None,
            look: None,
            sid: String::new(),
            paras: vec![Para {
                md: t.into(),
                plain: t.into(),
                bullet: false,
                size,
                bold: true,
                ..Default::default()
            }],
        }
    }

    /// #1537: page numbers as text are recognised; a large title alone (and
    /// a lead line) is a section slide, anything more is not.
    #[test]
    fn page_numbers_and_section_slides() {
        assert!(is_page_number("3 / 11") && is_page_number("1/3"));
        assert!(!is_page_number("24/7 support") && !is_page_number("2026/05/18"));
        assert!(is_section(&[
            text(64.0, "Backup"),
            text(16.0, "Material on demand")
        ]));
        assert!(!is_section(&[text(26.0, "A title"), text(12.0, "text")]));
        assert!(!is_section(&[
            text(64.0, "Backup"),
            text(12.0, "a"),
            text(12.0, "b")
        ]));
    }
}
