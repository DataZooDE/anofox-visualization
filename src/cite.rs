//! Citations and a bibliography for reports (#1468 R4), as Pandoc writes
//! them: `[@key]`, `[@key, p. 12]`, `[see @a; @b]`, `[-@key]` (the year
//! only) and `@key` in a sentence ("Smith (2020) shows …"). The entries come
//! from BibTeX (or hayagriva YAML): the files the front matter names
//! (`bibliography: refs.bib`) and ```` ```{=bibtex} ```` blocks in the
//! report. A CSL style from hayagriva's archive formats them (`csl: apa`,
//! the default; `ieee`, `chicago-author-date`, …).
//!
//! The report compiler marks each citation in the prose ([`mark`]), then
//! formats them all at once, in reading order ([`Bib::render`]), so a
//! numeric style numbers them as they are read. Formatting needs the `cite`
//! feature (hayagriva; on with `pdf`): a build without it — the builder's
//! own WebAssembly — keeps each citation as written and says so once.

/// A citation in the text: its items and the text it was written as.
#[derive(Debug, Clone, PartialEq)]
pub struct Cite {
    pub items: Vec<Item>,
    /// `[see @key]`: text before the first key.
    pub prefix: String,
    /// `@key` in a sentence (not in brackets).
    pub narrative: bool,
    pub source: String,
}

/// One work cited: its key, a locator (`p. 12`) and whether the author is
/// left out (`-@key`).
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub key: String,
    pub locator: Option<(Locator, String)>,
    pub year_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Locator {
    Page,
    Chapter,
    Section,
}

/// Where citation `n` stands in the compiled text until it is formatted.
pub fn placeholder(n: usize) -> String {
    format!("\u{E000}{n}\u{E001}")
}

/// The characters of a key: letters, digits, `_`, and inside it also
/// `: . # $ % & - + ? < > ~ /` (Pandoc's rule); a key ends before
/// punctuation that ends a sentence.
fn key_at(s: &str) -> Option<&str> {
    let mut end = 0;
    for (i, c) in s.char_indices() {
        if c.is_alphanumeric() || c == '_' {
            end = i + c.len_utf8();
        } else if i > 0 && ":.#$%&-+?<>~/".contains(c) {
            continue;
        } else {
            break;
        }
    }
    (end > 0).then(|| &s[..end])
}

/// A key the cross-references own (`@fig-x`, `@tbl-x`), not a citation.
fn is_cross_ref(key: &str) -> bool {
    key.starts_with("fig-") || key.starts_with("tbl-") || key.starts_with("lst-")
}

/// `p. 12`, `pp. 3–4`, `chap. 2`, `sec. 1.2`, `§ 3` → a locator.
fn locator(s: &str) -> Option<(Locator, String)> {
    let s = s.trim();
    for (pre, l) in [
        ("pp.", Locator::Page),
        ("p.", Locator::Page),
        ("page", Locator::Page),
        ("chap.", Locator::Chapter),
        ("ch.", Locator::Chapter),
        ("chapter", Locator::Chapter),
        ("sec.", Locator::Section),
        ("section", Locator::Section),
        ("§", Locator::Section),
    ] {
        if let Some(rest) = s.strip_prefix(pre) {
            let rest = rest.trim();
            if !rest.is_empty() {
                return Some((l, rest.to_string()));
            }
        }
    }
    None
}

/// `[see @a, p. 3; -@b]` (the text inside the brackets) → its items, or
/// `None` when it isn't a citation (a link's text, a part without a key).
fn bracket(inner: &str, warnings: &mut Vec<String>) -> Option<(String, Vec<Item>)> {
    let mut prefix = String::new();
    let mut items = Vec::new();
    for (i, part) in inner.split(';').enumerate() {
        let at = part.find('@')?;
        let (before, tail) = part.split_at(at);
        let key = key_at(&tail[1..])?;
        if is_cross_ref(key) {
            return None;
        }
        let year_only = before.trim_end().ends_with('-');
        let before = before.trim_end().trim_end_matches('-').trim();
        if i == 0 {
            prefix = before.to_string();
        } else if !before.is_empty() {
            return None;
        }
        let rest = tail[1 + key.len()..].trim();
        let rest = rest.strip_prefix(',').unwrap_or(rest).trim();
        let loc = if rest.is_empty() {
            None
        } else {
            let l = locator(rest);
            if l.is_none() {
                warnings.push(format!(
                    "report/citation-locator: \"{rest}\" after @{key} is not a locator this version reads (p., pp., chap., sec., §)"
                ));
            }
            l
        };
        items.push(Item {
            key: key.to_string(),
            locator: loc,
            year_only,
        });
    }
    (!items.is_empty()).then_some((prefix, items))
}

/// The citations in `text` (prose Markdown) replaced by [`placeholder`]s,
/// numbered on from `cites.len()`. A bracketed one is a citation whatever
/// its keys; `@key` in a sentence only when `known(key)` (an e-mail address
/// or a handle stays text). Code (fenced or `inline`) is left alone.
pub fn mark(
    text: &str,
    cites: &mut Vec<Cite>,
    known: &dyn Fn(&str) -> bool,
    warnings: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let t = line.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            out.push_str(line);
            continue;
        }
        mark_line(line, &mut out, cites, known, warnings);
    }
    out
}

fn mark_line(
    line: &str,
    out: &mut String,
    cites: &mut Vec<Cite>,
    known: &dyn Fn(&str) -> bool,
    warnings: &mut Vec<String>,
) {
    let mut i = 0;
    let b = line.as_bytes();
    while i < line.len() {
        let c = b[i];
        // `inline code` stays as it is
        if c == b'`' {
            let ticks = line[i..].bytes().take_while(|&x| x == b'`').count();
            let close = "`".repeat(ticks);
            match line[i + ticks..].find(&close) {
                Some(e) => {
                    let end = i + ticks + e + ticks;
                    out.push_str(&line[i..end]);
                    i = end;
                }
                None => {
                    out.push_str(&line[i..]);
                    i = line.len();
                }
            }
            continue;
        }
        if c == b'[' && !line[i..].starts_with("[^") {
            if let Some(e) = line[i + 1..].find(']') {
                let inner = &line[i + 1..i + 1 + e];
                let end = i + 2 + e;
                // `[@x](url)` / `[@x][ref]` is a link's text, not a citation
                let link = line[end..].starts_with('(') || line[end..].starts_with('[');
                if inner.contains('@') && !inner.contains('[') && !link {
                    if let Some((prefix, items)) = bracket(inner, warnings) {
                        out.push_str(&placeholder(cites.len()));
                        cites.push(Cite {
                            items,
                            prefix,
                            narrative: false,
                            source: line[i..end].to_string(),
                        });
                        i = end;
                        continue;
                    }
                }
            }
        }
        if c == b'@' {
            let prev = line[..i].chars().next_back();
            let free = prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_' || p == '\\'));
            if let Some(key) = key_at(&line[i + 1..]).filter(|k| free && !is_cross_ref(k)) {
                if known(key) {
                    out.push_str(&placeholder(cites.len()));
                    cites.push(Cite {
                        items: vec![Item {
                            key: key.to_string(),
                            locator: None,
                            year_only: false,
                        }],
                        prefix: String::new(),
                        narrative: true,
                        source: format!("@{key}"),
                    });
                    i += 1 + key.len();
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().expect("a char");
        out.push(ch);
        i += ch.len_utf8();
    }
}

/// A file the front matter names that the report may read: a relative
/// `.bib` / `.yaml` / `.yml` name in the report's folder or below it.
pub fn readable_name(name: &str) -> bool {
    let n = name.trim();
    let ext = [".bib", ".yaml", ".yml"]
        .iter()
        .any(|e| n.to_ascii_lowercase().ends_with(e));
    ext && !n.is_empty()
        && !n.starts_with('/')
        && !n.starts_with('\\')
        && !n.contains(':')
        && !n.split(['/', '\\']).any(|p| p == "..")
}

/// The works a report can cite.
#[derive(Default)]
pub struct Bib {
    #[cfg(feature = "cite")]
    lib: hayagriva::Library,
    #[cfg(not(feature = "cite"))]
    any: bool,
}

/// What [`Bib::render`] gives: each citation as Markdown (by number) and
/// the bibliography's entries.
pub struct Rendered {
    pub cites: Vec<String>,
    pub entries: Vec<String>,
}

impl Bib {
    /// Add the entries of a source: BibTeX/BibLaTeX, or hayagriva YAML when
    /// `yaml`. `name` names it in a warning.
    pub fn add(&mut self, text: &str, yaml: bool, name: &str, warnings: &mut Vec<String>) {
        #[cfg(feature = "cite")]
        {
            let parsed = if yaml {
                hayagriva::io::from_yaml_str(text).map_err(|e| e.to_string())
            } else {
                hayagriva::io::from_biblatex_str(text).map_err(|errs| {
                    errs.iter()
                        .map(|e| e.to_string())
                        .collect::<Vec<_>>()
                        .join("; ")
                })
            };
            match parsed {
                Ok(l) => {
                    for e in l.iter() {
                        self.lib.push(e);
                    }
                }
                Err(e) => warnings.push(format!(
                    "report/bibliography: {name} could not be read: {e}"
                )),
            }
        }
        #[cfg(not(feature = "cite"))]
        {
            let _ = (yaml, name, warnings);
            self.any |= !text.trim().is_empty();
        }
    }

    /// Whether `key` names a work here (a build without `cite` knows none:
    /// `@key` in a sentence stays text there).
    pub fn has(&self, key: &str) -> bool {
        #[cfg(feature = "cite")]
        {
            self.lib.get(key).is_some()
        }
        #[cfg(not(feature = "cite"))]
        {
            let _ = key;
            false
        }
    }

    /// Format `cites` in order with the CSL style `style` (a name in
    /// hayagriva's archive; `apa` when none) and the language `lang`
    /// (`de`, `en-US`, …). A citation of no known work keeps its text.
    pub fn render(
        &self,
        cites: &[Cite],
        style: Option<&str>,
        lang: Option<&str>,
        warnings: &mut Vec<String>,
    ) -> Rendered {
        #[cfg(feature = "cite")]
        {
            render(&self.lib, cites, style, lang, warnings)
        }
        #[cfg(not(feature = "cite"))]
        {
            let _ = (style, lang);
            if !cites.is_empty() {
                warnings.push(
                    "report/citations-off: citations are formatted in the PDF, on the Reports page and by the dashboard CLI; this view shows them as written"
                        .into(),
                );
            }
            Rendered {
                cites: cites.iter().map(|c| c.source.clone()).collect(),
                entries: Vec::new(),
            }
        }
    }
}

#[cfg(feature = "cite")]
fn render(
    lib: &hayagriva::Library,
    cites: &[Cite],
    style: Option<&str>,
    lang: Option<&str>,
    warnings: &mut Vec<String>,
) -> Rendered {
    use hayagriva::archive::{locales, ArchivedStyle};
    use hayagriva::citationberg::taxonomy::Locator as L;
    use hayagriva::citationberg::{LocaleCode, Style};
    use hayagriva::{
        BibliographyDriver, BibliographyRequest, CitationItem, CitationRequest, CitePurpose,
        LocatorPayload, SpecificLocator,
    };

    let want = style
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("apa");
    let csl = match ArchivedStyle::by_name(want).map(ArchivedStyle::get) {
        Some(Style::Independent(s)) => s,
        _ => {
            warnings.push(format!(
                "report/csl: \"{want}\" is not a citation style this version has (apa, ieee, chicago-author-date, harvard-cite-them-right, …); apa is used"
            ));
            match ArchivedStyle::by_name("apa").map(ArchivedStyle::get) {
                Some(Style::Independent(s)) => s,
                _ => unreachable!("apa is in the archive"),
            }
        }
    };
    let locale_files = locales();
    let locale = lang.map(|l| LocaleCode(l.trim().to_string()));

    // the citations with a known work, in order; the others keep their text
    let mut out: Vec<String> = cites.iter().map(|c| c.source.clone()).collect();
    let mut asked: Vec<usize> = Vec::new();
    let mut driver = BibliographyDriver::new();
    for (n, c) in cites.iter().enumerate() {
        let mut items = Vec::new();
        for it in &c.items {
            let Some(entry) = lib.get(&it.key) else {
                warnings.push(format!(
                    "report/unknown-citation: @{} is in no bibliography of the report",
                    it.key
                ));
                continue;
            };
            let loc = it.locator.as_ref().map(|(l, v)| {
                let l = match l {
                    Locator::Page => L::Page,
                    Locator::Chapter => L::Chapter,
                    Locator::Section => L::Section,
                };
                SpecificLocator(l, LocatorPayload::Str(v.as_str()))
            });
            let purpose = if c.narrative {
                Some(CitePurpose::Prose)
            } else if it.year_only {
                Some(CitePurpose::Year)
            } else {
                None
            };
            items.push(CitationItem::new(entry, loc, None, false, purpose));
        }
        if items.is_empty() {
            continue;
        }
        asked.push(n);
        driver.citation(CitationRequest::new(
            items,
            &csl,
            locale.clone(),
            &locale_files,
            None,
        ));
    }
    let done = driver.finish(BibliographyRequest::new(&csl, locale, &locale_files));
    for (n, r) in asked.iter().zip(done.citations.iter()) {
        let mut text = markdown(&r.citation.0);
        // hayagriva leaves the style's brackets off a citation with a
        // year-only item (`[-@key]`); a bracketed one keeps them
        let c = &cites[*n];
        if !c.narrative && c.items.iter().any(|i| i.year_only) {
            let l = &csl.citation.layout;
            text = format!(
                "{}{text}{}",
                esc(l.prefix.as_deref().unwrap_or("")),
                esc(l.suffix.as_deref().unwrap_or(""))
            );
        }
        let prefix = &c.prefix;
        if !prefix.is_empty() {
            // `[see @x]` → "(see Smith, 2020)": inside the style's brackets
            text = if let Some(rest) = text.strip_prefix('(') {
                format!("({prefix} {rest}")
            } else if let Some(rest) = text.strip_prefix("\\[") {
                format!("\\[{prefix} {rest}")
            } else {
                format!("{prefix} {text}")
            };
        }
        out[*n] = text;
    }
    let entries = done
        .bibliography
        .map(|b| {
            b.items
                .iter()
                .map(|it| {
                    let head = it
                        .first_field
                        .as_ref()
                        .map(|f| format!("{} ", markdown(std::slice::from_ref(f))))
                        .unwrap_or_default();
                    format!("{head}{}", markdown(&it.content.0))
                        .trim()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    Rendered {
        cites: out,
        entries,
    }
}

/// Text with Markdown's own characters escaped (those the app's renderers
/// read: `\\ * _ [ ] `` ` `` and `$` for a formula).
#[cfg(feature = "cite")]
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\*_[]`$".contains(c) {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// hayagriva's formatted text as Markdown: italic `*…*`, bold `**…**`,
/// links `[text](url)`, Markdown's own characters escaped.
#[cfg(feature = "cite")]
fn markdown(children: &[hayagriva::ElemChild]) -> String {
    use hayagriva::citationberg::{FontStyle, FontWeight};
    use hayagriva::ElemChild;
    fn styled(f: &hayagriva::Formatted) -> String {
        let t = esc(&f.text);
        if t.trim().is_empty() {
            return t;
        }
        // the marks hug the text: spaces stay outside them
        let (lead, rest) = t.split_at(t.len() - t.trim_start().len());
        let (core, trail) = rest.split_at(rest.trim_end().len());
        let mut core = core.to_string();
        if f.formatting.font_style == FontStyle::Italic {
            core = format!("*{core}*");
        }
        if f.formatting.font_weight == FontWeight::Bold {
            core = format!("**{core}**");
        }
        format!("{lead}{core}{trail}")
    }
    let mut out = String::new();
    for c in children {
        match c {
            ElemChild::Text(f) => out.push_str(&styled(f)),
            ElemChild::Elem(e) => out.push_str(&markdown(&e.children.0)),
            ElemChild::Markup(m) => out.push_str(&esc(m)),
            ElemChild::Link { text, url } => {
                out.push_str(&format!("[{}]({})", styled(text), url.replace(')', "%29")))
            }
            ElemChild::Transparent { .. } => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(text: &str, known: &[&str]) -> (String, Vec<Cite>, Vec<String>) {
        let (mut cites, mut warnings) = (Vec::new(), Vec::new());
        let k = |s: &str| known.contains(&s);
        let out = mark(text, &mut cites, &k, &mut warnings);
        (out, cites, warnings)
    }

    #[test]
    fn marks_pandoc_citations() {
        let (out, c, w) = marked(
            "As [see @smith2020, p. 12; -@lee:19] and @smith2020 show; not a@b.org, `@code`, [@x](u), @fig-a or [^n].",
            &["smith2020"],
        );
        assert_eq!(
            out,
            format!(
                "As {} and {} show; not a@b.org, `@code`, [@x](u), @fig-a or [^n].",
                placeholder(0),
                placeholder(1)
            )
        );
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c[0].prefix, "see");
        assert_eq!(c[0].items[0].locator, Some((Locator::Page, "12".into())));
        assert_eq!(c[0].items[1].key, "lee:19");
        assert!(c[0].items[1].year_only && !c[0].narrative);
        assert!(c[1].narrative && c[1].source == "@smith2020");
        // an unknown @key in a sentence stays text; in a fence, all stays
        let (out, c, _) = marked("Mail @nobody.\n```\n[@smith2020]\n```", &["smith2020"]);
        assert_eq!(out, "Mail @nobody.\n```\n[@smith2020]\n```");
        assert!(c.is_empty());
    }

    #[test]
    fn names_a_report_may_read() {
        assert!(readable_name("refs.bib") && readable_name("lit/refs.yaml"));
        for bad in [
            "/etc/x.bib",
            "../x.bib",
            "a/../../x.bib",
            "C:\\x.bib",
            "x.txt",
            "",
        ] {
            assert!(!readable_name(bad), "{bad}");
        }
    }

    #[cfg(feature = "cite")]
    #[test]
    fn formats_with_a_csl_style() {
        let bib = "@book{smith2020, author = {Smith, Ann}, title = {Churn and Care}, publisher = {Acme}, year = {2020}}\n@article{lee19, author = {Lee, Bo}, title = {Calls}, journal = {J. Retention}, year = {2019}, volume = {4}, pages = {1--9}}";
        let mut w = Vec::new();
        let mut b = Bib::default();
        b.add(bib, false, "refs.bib", &mut w);
        assert!(w.is_empty(), "{w:?}");
        let (_, cites, _) = marked(
            "[@smith2020, p. 12] and @lee19 [@nope]",
            &["smith2020", "lee19"],
        );
        let r = b.render(&cites, None, None, &mut w);
        assert_eq!(r.cites[0], "(Smith, 2020, p. 12)");
        assert_eq!(r.cites[1], "Lee (2019)");
        assert_eq!(r.cites[2], "[@nope]");
        // a year-only item keeps the brackets; the prefix goes inside them
        let (_, yc, _) = marked("[see @smith2020; -@lee19]", &[]);
        let ry = b.render(&yc, None, None, &mut w);
        assert_eq!(ry.cites[0], "(see 2019; Smith, 2020)");
        assert!(w.iter().any(|x| x.contains("@nope")), "{w:?}");
        assert_eq!(r.entries.len(), 2);
        assert!(
            r.entries.iter().any(|e| e.contains("*Churn and Care*")),
            "{:?}",
            r.entries
        );
        // numeric: numbered in reading order
        let r = b.render(&cites, Some("ieee"), None, &mut w);
        assert_eq!(
            (r.cites[0].as_str(), r.cites[1].as_str()),
            ("\\[1, p. 12\\]", "B. Lee \\[2\\]")
        );
        assert!(r.entries[0].starts_with("\\[1\\]"), "{:?}", r.entries);
    }
}
