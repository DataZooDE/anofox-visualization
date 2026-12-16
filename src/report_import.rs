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
}

/// A paragraph: its text as Markdown (bold kept), whether it is a bullet,
/// and its largest type size (points).
#[derive(Clone, Debug)]
pub(crate) struct Para {
    md: String,
    pub(crate) plain: String,
    bullet: bool,
    pub(crate) size: f64,
    pub(crate) bold: bool,
    /// its first run's colour (RRGGBB), if set
    pub(crate) color: Option<String>,
}

/// What a slide holds, in reading order.
#[derive(Debug)]
enum Item {
    Text {
        rect: (f64, f64, f64, f64),
        ph: Option<String>,
        idx: Option<String>,
        paras: Vec<Para>,
    },
    Picture {
        rect: (f64, f64, f64, f64),
        file: String,
    },
    Card {
        rect: (f64, f64, f64, f64),
        number: Option<String>,
        title: Option<String>,
        text: Vec<Para>,
        picture: Option<String>,
        title_color: Option<String>,
    },
    Table {
        rect: (f64, f64, f64, f64),
        md: String,
    },
    /// a filled shape without text: a box drawn behind text boxes (a callout)
    Box { rect: (f64, f64, f64, f64) },
}

impl Item {
    fn rect(&self) -> (f64, f64, f64, f64) {
        match self {
            Item::Text { rect, .. }
            | Item::Picture { rect, .. }
            | Item::Card { rect, .. }
            | Item::Table { rect, .. }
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
}

/// `map`: layout names to put the slides on instead (`Old = New`, one a
/// line — the layouts of another template); `template` the file name the
/// deck names as its `reference-doc`.
pub fn import(pptx: &[u8], map: &[(String, String)], template: &str) -> Result<Import, String> {
    let parts = unzip(pptx)?;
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
        w,
        h,
        assets: Vec::new(),
        report: Vec::new(),
    };
    let mut md = String::new();
    let mut front: Option<String> = None;
    let mut n_shown = 0;
    for (k, part) in order.iter().enumerate() {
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
        let items = d.items(&xml, part, n);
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
            SlideMd::Body(b) => {
                md.push_str(&b);
                md.push('\n');
            }
        }
    }
    let front = front.unwrap_or_else(|| "title: Imported deck\n".into());
    Ok(Import {
        md: format!("---\n{front}format: slides\nreference-doc: {template}\n---\n\n{md}"),
        assets: d.assets,
        report: d.report,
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
                        Some((
                            attr(el, "Id")?.to_string(),
                            resolve_part(dir, attr(el, "Target")?),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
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
        loop {
            // the next direct child: sp, pic, grpSp or graphicFrame
            let next = ["p:sp", "p:pic", "p:grpSp", "p:graphicFrame", "p:cxnSp"]
                .iter()
                .filter_map(|t| nested_at(tree, t, from).map(|(a, b)| (a, b, *t)))
                .min_by_key(|x| x.0);
            let Some((a, b, tag)) = next else { break };
            from = b;
            let el = &tree[a..b];
            let rect = xfrm(el).map(|r| map.map_or(r, |m| m.apply(r)));
            match tag {
                "p:sp" => {
                    let ph = start_tag(el, "p:ph");
                    let paras = paras_of(el);
                    let Some(rect) = rect.or_else(|| ph.map(|_| (0.0, 0.0, self.w, 0.0))) else {
                        continue;
                    };
                    if paras.iter().all(|p| p.plain.trim().is_empty()) {
                        // a shape without text is the look, but a filled box
                        // other text may sit on (wide, not a background)
                        let filled = el
                            .find("<p:spPr")
                            .and_then(|a| el[a..].find("</p:spPr>").map(|b| &el[a..a + b]))
                            .is_some_and(|sp| sp.contains("<a:solidFill>"));
                        if ph.is_none()
                            && filled
                            && rect.2 >= self.w * 0.3
                            && rect.3 >= 0.4
                            && rect.2 * rect.3 < self.w * self.h * 0.5
                        {
                            out.push(Item::Box { rect });
                        }
                        continue;
                    }
                    let kind = ph.map(|t| attr(t, "type").unwrap_or("body").to_string());
                    if matches!(kind.as_deref(), Some("sldNum" | "ftr")) {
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
                    out.push(Item::Text {
                        rect,
                        ph: kind,
                        idx: ph.and_then(|t| attr(t, "idx")).map(str::to_string),
                        paras,
                    });
                }
                "p:pic" => {
                    let Some(rect) = rect else { continue };
                    if let Some(file) = self.picture(el, part, n) {
                        out.push(Item::Picture { rect, file });
                    }
                }
                "p:graphicFrame" => {
                    let rect = rect.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    if el.contains("<a:tbl>") {
                        out.push(Item::Table {
                            rect,
                            md: table_md(el),
                        });
                    } else {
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
                    let children = self.tree_items(inner, part, n, gm.or(map));
                    let card_rect = rect.unwrap_or((0.0, 0.0, 0.0, 0.0));
                    match card_of(el, &children, card_rect) {
                        Some(card) => out.push(card),
                        None => out.extend(children),
                    }
                }
                _ => {} // connectors: the look
            }
        }
        out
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
        let name = format!(
            "assets/s{n}-{}.{ext}",
            self.assets
                .iter()
                .filter(|(a, _)| a.starts_with(&format!("assets/s{n}-")))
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
                    Item::Text { rect, paras, .. }
                        if !used.contains(&i)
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
                if is_number(paras) || ph.as_deref() == Some("dt") {
                    used.push(i);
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
                    bullet: false,
                    size: 0.0,
                    bold: false,
                    color: None,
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
                    !used.contains(i) && matches!(t, Item::Text { rect, .. } if inside(rect))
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
                Item::Picture { rect, file } => {
                    let a = area(*rect);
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
                        pictures_in_text.push((rect.1, file.clone()));
                    }
                }
                Item::Text { paras, .. } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    if let Some(k) = col_of.get(&i) {
                        cols_at.get_or_insert(body.len());
                        cols[*k].push(paras_md_at(paras, body_pt));
                    } else {
                        body.push(paras_md_at(paras, body_pt));
                    }
                }
                Item::Table { md, .. } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    body.push(md.clone());
                }
                Item::Box { .. } => {
                    if let Some(c) = callouts.remove(&i) {
                        flush_pictures(&mut body, &mut pictures_in_text);
                        body.push(c);
                    }
                }
                Item::Card {
                    number,
                    title,
                    text,
                    picture,
                    rect,
                    title_color,
                } => {
                    flush_pictures(&mut body, &mut pictures_in_text);
                    // its height as on the slide (box lengths are measured on
                    // a 13.333-inch slide)
                    let mut a = format!(".card height={:.2}in", rect.3 * 13.333 / w);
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
fn flush_pictures(body: &mut Vec<String>, pics: &mut Vec<(f64, String)>) {
    if pics.is_empty() {
        return;
    }
    body.push(
        pics.drain(..)
            .map(|(_, f)| format!("![]({f})"))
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
    let boxed = elements(el, "p:sp").any(|sp| {
        paras_of(sp).iter().all(|p| p.plain.trim().is_empty())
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
        || children
            .iter()
            .any(|c| matches!(c, Item::Card { .. } | Item::Table { .. }))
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
            Item::Picture { rect, file } => Some((rect.2 * rect.3, file.clone())),
            _ => None,
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(_, f)| f);
    Some(Item::Card {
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
    let Some((a, b)) = element_at(sp, "p:txBody", 0) else {
        return Vec::new();
    };
    let body = &sp[a..b];
    elements(body, "a:p")
        .map(|p| {
            let mut md = String::new();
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
                    md.push(' ');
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
                if color.is_none() {
                    color = element_at(r, "a:rPr", 0)
                        .and_then(|(a, b)| start_tag(&r[a..b], "a:srgbClr"))
                        .and_then(|t| attr(t, "val"))
                        .map(str::to_ascii_uppercase);
                }
                let bold = rpr.and_then(|t| attr(t, "b")) == Some("1");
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
                if bold && !t.trim().is_empty() {
                    let lead = &t[..t.len() - t.trim_start().len()];
                    let trail = &t[t.trim_end().len()..];
                    md.push_str(&format!("{lead}**{}**{trail}", md_escape(t.trim())));
                } else {
                    md.push_str(&md_escape(&t));
                }
            }
            let ppr = start_tag(p, "a:pPr");
            let bullet = p.contains("<a:buChar")
                || p.contains("<a:buAutoNum")
                || ppr.and_then(|t| attr(t, "lvl")).is_some_and(|l| l != "0")
                    && !p.contains("<a:buNone");
            Para {
                md: md.replace("****", ""),
                plain,
                bullet,
                size: if size == 0.0 { 18.0 } else { size },
                bold: any && all_bold,
                color,
            }
        })
        .collect()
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
            list.push_str(&format!("- {}\n", p.md.trim()));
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
    let mut s = format!(
        "| {} |\n|{}|\n",
        head.join(" | "),
        vec!["---"; head.len()].join("|")
    );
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
}

#[cfg(test)]
mod tests_1537 {
    use super::*;

    fn text(size: f64, t: &str) -> Item {
        Item::Text {
            rect: (0.0, 0.0, 1.0, 1.0),
            ph: None,
            idx: None,
            paras: vec![Para {
                md: t.into(),
                plain: t.into(),
                bullet: false,
                size,
                bold: true,
                color: None,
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
