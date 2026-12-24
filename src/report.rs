//! Reports like Quarto (#1468, R1): a `report.md` — YAML front matter,
//! Markdown prose and ```` ```{sql} ```` chunks — compiled to the story
//! dashboard every host already renders (`-- @layout story`). One pure
//! function, so the browser (wasm), the CLI and the servers read a report
//! the same way:
//!
//! ~~~text
//! ---                                  -- @title Churn review
//! title: Churn review                  -- @layout story
//! author: Customer team                -- @param region [EU, US] = EU
//! params: {region: [EU, US]}           # Results   → 'Results'::TAB
//! ---                                  ## Detail   → 'Detail'::SUBTAB
//! # Results                            prose       → SELECT '…'::MARKDOWN
//! Churn fell (@fig-churn).             @fig-churn  → "Figure 1"
//! ```{sql}                             #| label: fig-churn → -- @name fig-churn
//! #| label: fig-churn                  #| fig-cap: …        → a numbered caption under it
//! #| fig-cap: Churn by month           #| include: false    → setup only, no caption
//! SELECT month::XAXIS, churn::LINECHART FROM t;
//! ```
//! ~~~
//!
//! Front matter is a small YAML subset: `key: value` (quoted or not),
//! `key: [a, b]`, `key:` with `- item` lines or a `|` block, and one nested
//! level of `key: value` lines (`params:`, `format:`). `format: slides`
//! (or `slides: true` under `format:`) makes the document slides, a
//! `paper:` under `format:` (or at the top) its paper (#1479 P4), a
//! `reference-doc:` (at the top or under `format:`) the PowerPoint template
//! the slides take (#1506 P2).

use std::collections::BTreeMap;

use crate::sql::split_statements;

/// A front matter value.
#[derive(Clone, Debug, PartialEq)]
pub enum Meta {
    Text(String),
    List(Vec<String>),
    Map(BTreeMap<String, Meta>),
}

impl Meta {
    fn text(&self) -> Option<String> {
        match self {
            Meta::Text(s) => Some(s.clone()),
            Meta::List(l) => Some(l.join(", ")),
            Meta::Map(_) => None,
        }
    }
}

/// A compiled report: the dashboard SQL, its front matter, and what didn't
/// resolve (an unknown cross-reference, a malformed chunk option).
#[derive(Clone, Debug, PartialEq)]
pub struct Compiled {
    pub sql: String,
    pub meta: BTreeMap<String, Meta>,
    pub warnings: Vec<String>,
}

/// Whether a file is a report by its name (`.md`, `.qmd`).
pub fn is_report_path(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with(".md") || p.ends_with(".qmd")
}

/// The dashboard SQL of a file: a report compiled (the bibliography files
/// it names read from its folder), anything else as it is.
pub fn source_sql(path: &str, text: &str) -> String {
    source_sql_warned(path, text).0
}

/// [`source_sql`] with the report compiler's warnings (`report/…: …`): an
/// arrow to a box that isn't there, an unknown reference, … (#1597).
pub fn source_sql_warned(path: &str, text: &str) -> (String, Vec<String>) {
    if is_report_path(path) {
        let dir = std::path::Path::new(path)
            .parent()
            .map(|d| d.to_path_buf())
            .unwrap_or_default();
        let read = |name: &str| {
            crate::cite::readable_name(name)
                .then(|| std::fs::read_to_string(dir.join(name.trim())).ok())
                .flatten()
        };
        let c = md_to_dashboard_with(text, &read);
        (c.sql, c.warnings)
    } else {
        (text.to_string(), Vec::new())
    }
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].to_string();
        }
    }
    v.to_string()
}

fn inline_list(v: &str) -> Option<Vec<String>> {
    let v = v.trim();
    let inner = v.strip_prefix('[')?.strip_suffix(']')?;
    Some(
        inner
            .split(',')
            .map(unquote)
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

/// `{a: 1, b: [x, y]}` — one level, no nesting inside the values but lists.
fn inline_map(v: &str) -> Option<BTreeMap<String, Meta>> {
    let inner = v.trim().strip_prefix('{')?.strip_suffix('}')?;
    let mut out = BTreeMap::new();
    let (mut depth, mut start) = (0, 0);
    let mut parts = Vec::new();
    for (i, c) in inner.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    for p in parts {
        if let Some((k, v)) = p.split_once(':') {
            out.insert(unquote(k), scalar_or_list(v));
        }
    }
    Some(out)
}

fn scalar_or_list(v: &str) -> Meta {
    match inline_list(v) {
        Some(l) => Meta::List(l),
        None => Meta::Text(unquote(v)),
    }
}

/// The front matter's keys, and the rest of the document.
pub fn front_matter(md: &str) -> (BTreeMap<String, Meta>, &str) {
    let mut meta = BTreeMap::new();
    let Some(rest) = md
        .strip_prefix("---\n")
        .or_else(|| md.strip_prefix("---\r\n"))
    else {
        return (meta, md);
    };
    let Some(end) = rest.find("\n---").filter(|&e| {
        let after = &rest[e + 4..];
        after.is_empty() || after.starts_with('\n') || after.starts_with("\r\n")
    }) else {
        return (meta, md);
    };
    let head = &rest[..end];
    let body = rest[end + 4..].trim_start_matches(['\r', '\n']);
    let lines: Vec<&str> = head.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.trim().is_empty() || line.trim_start().starts_with('#') || line.starts_with(' ') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim().to_string();
        let v = v.trim();
        if v == "|" || v == ">" {
            let mut block = Vec::new();
            while i < lines.len() && (lines[i].starts_with(' ') || lines[i].trim().is_empty()) {
                block.push(lines[i].trim());
                i += 1;
            }
            let sep = if v == "|" { "\n" } else { " " };
            meta.insert(key, Meta::Text(block.join(sep).trim().to_string()));
        } else if v.is_empty() {
            // `- item` lines, or one nested level of `key: value`
            let (mut list, mut map) = (Vec::new(), BTreeMap::new());
            while i < lines.len() && (lines[i].starts_with(' ') || lines[i].trim().is_empty()) {
                let t = lines[i].trim();
                if let Some(item) = t.strip_prefix("- ") {
                    list.push(unquote(item));
                } else if let Some((nk, nv)) = t.split_once(':') {
                    map.insert(unquote(nk), scalar_or_list(nv));
                }
                i += 1;
            }
            meta.insert(
                key,
                if map.is_empty() {
                    Meta::List(list)
                } else {
                    Meta::Map(map)
                },
            );
        } else if let Some(m) = inline_map(v) {
            meta.insert(key, Meta::Map(m));
        } else {
            meta.insert(key, scalar_or_list(v));
        }
    }
    (meta, body)
}

fn sql_text(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// A chunk's `#| key: value` options and its SQL.
fn chunk_options(body: &str) -> (BTreeMap<String, String>, String) {
    let mut opts = BTreeMap::new();
    let mut sql = Vec::new();
    let mut head = true;
    for line in body.lines() {
        if head {
            if let Some(o) = line.trim_start().strip_prefix("#|") {
                if let Some((k, v)) = o.split_once(':') {
                    opts.insert(k.trim().to_string(), unquote(v));
                }
                continue;
            }
            head = false;
        }
        sql.push(line);
    }
    (opts, sql.join("\n"))
}

enum Block {
    Prose(String),
    Heading(usize, String),
    Chunk(BTreeMap<String, String>, String),
    /// ```` ```{=bibtex} ````: works to cite (#1468 R4), not shown
    Bib(String),
    /// `::: {.callout-note}` … `:::` (#1468 R5): its kind as the app
    /// draws it (`note`, `success`, `warning`), its title and text.
    Callout(&'static str, Option<String>, String),
    /// `::: notes` … `:::` (#1506 P3): speaker notes, on the slide only
    Notes(String),
    /// `::: {#id .box …}` … `:::` (#1516): a box on the slide, its
    /// attributes and text
    BoxDiv(crate::shapes::Attrs, String),
    /// `:::: {.columns}` with `::: {.column width="40%"}` divs (#1516 S4):
    /// each column's width (a fraction, if given) and its Markdown
    Columns(Vec<(Option<f64>, String)>),
    /// `[]{.arrow from=a to=b}` on a line of its own (#1516)
    ArrowLine(crate::shapes::Arrow),
    /// ```` ```{diagram} ```` (#1516 S5): a Mermaid-style flowchart, its
    /// fence's attributes and its lines
    Diagram(crate::shapes::Attrs, String),
}

/// The lines of a `:::` div opened at line `i`, up to its closing `:::`
/// (nested divs kept), and the line after it.
fn div_body<'a>(lines: &[&'a str], i: usize) -> (Vec<&'a str>, usize) {
    let mut j = i + 1;
    let mut depth = 0;
    let mut inner = Vec::new();
    while j < lines.len() {
        let l = lines[j].trim();
        if l.starts_with(":::") {
            if l.trim_start_matches(':').trim().is_empty() {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else {
                depth += 1;
            }
        }
        inner.push(lines[j]);
        j += 1;
    }
    (inner, j + 1)
}

/// `notes` / `{.notes}` (what follows `:::`): Quarto's speaker notes div.
fn notes_open(attrs: &str) -> bool {
    let a = attrs.trim().trim_start_matches('{').trim_end_matches('}');
    a.split_whitespace()
        .any(|w| w.trim_start_matches('.') == "notes")
}

/// `{.callout-tip title="Mind the gap"}` / `callout-tip` (what follows
/// `:::`) → the kind the app draws and the title; `None` for another div.
fn callout_open(attrs: &str) -> Option<(&'static str, Option<String>)> {
    let a = attrs.trim().trim_start_matches('{').trim_end_matches('}');
    let kind = a
        .split_whitespace()
        .find_map(|w| w.trim_start_matches('.').strip_prefix("callout-"))?;
    let kind = match kind {
        "tip" => "success",
        "warning" | "caution" => "warning",
        _ => "note", // note, important
    };
    let title = a.find("title=").map(|i| {
        let v = &a[i + 6..];
        match v.chars().next() {
            Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or("").to_string(),
            _ => v.split_whitespace().next().unwrap_or("").to_string(),
        }
    });
    Some((kind, title.filter(|t| !t.trim().is_empty())))
}

/// A heading's text without its `{…}` attributes, and whether they hold
/// `.appendix` (#1468 R5): `Data {.appendix}` → ("Data", true).
fn heading_attrs(t: &str) -> (String, bool) {
    let (t, attrs) = split_heading(t);
    let appendix = attrs.is_some_and(|a| a.split_whitespace().any(|w| w == ".appendix"));
    (t, appendix)
}

/// A heading's text and its `{…}` attributes (without the braces).
fn split_heading(t: &str) -> (String, Option<&str>) {
    let t = t.trim();
    match t.rfind(" {").filter(|_| t.ends_with('}')) {
        Some(i) => (t[..i].trim().to_string(), Some(&t[i + 2..t.len() - 1])),
        None => (t.to_string(), None),
    }
}

/// A heading's slide attributes (#1521) as a `-- @slide {…}` line:
/// `# Intro {layout="Section Header" subtitle="What to expect"}` → the
/// template layout of the slide it starts and the slide's subtitle.
fn slide_comment(t: &str) -> Option<String> {
    let a = crate::shapes::attrs(split_heading(t).1?);
    let kv: Vec<String> = [
        "layout",
        "subtitle",
        "picture",
        "background-image",
        "picture-position",
    ]
    .into_iter()
    .filter_map(|k| {
        let v = a.get(k)?.replace(['"', '\n', '\r'], " ");
        Some(format!("{k}=\"{}\"", v.trim()))
    })
    .collect();
    (!kv.is_empty()).then(|| format!("-- @slide {{{}}}", kv.join(" ")))
}

fn blocks(body: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut prose: Vec<&str> = Vec::new();
    let flush = |prose: &mut Vec<&str>, out: &mut Vec<Block>| {
        let t = prose.join("\n").trim().to_string();
        if !t.is_empty() {
            out.push(Block::Prose(t));
        }
        prose.clear();
    };
    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim_start();
        // an executed chunk: ```{sql} (also ```{sql, …} / ```{sql label})
        if t.starts_with("```{sql") {
            flush(&mut prose, &mut out);
            let mut j = i + 1;
            let mut inner = Vec::new();
            while j < lines.len() && !lines[j].trim_start().starts_with("```") {
                inner.push(lines[j]);
                j += 1;
            }
            let (opts, sql) = chunk_options(&inner.join("\n"));
            out.push(Block::Chunk(opts, sql));
            i = j + 1;
            continue;
        }
        // ```{diagram}: a flowchart laid out into boxes and arrows (#1516 S5)
        if let Some(head) = t.strip_prefix("```{diagram") {
            flush(&mut prose, &mut out);
            let mut j = i + 1;
            let mut inner = Vec::new();
            while j < lines.len() && !lines[j].trim_start().starts_with("```") {
                inner.push(lines[j]);
                j += 1;
            }
            let a = crate::shapes::attrs(head.trim_end().trim_end_matches('}'));
            out.push(Block::Diagram(a, inner.join("\n")));
            i = j + 1;
            continue;
        }
        // ```{=bibtex}: the report's own bibliography entries (#1468 R4)
        if t.starts_with("```{=bibtex}") {
            flush(&mut prose, &mut out);
            let mut j = i + 1;
            let mut inner = Vec::new();
            while j < lines.len() && !lines[j].trim_start().starts_with("```") {
                inner.push(lines[j]);
                j += 1;
            }
            out.push(Block::Bib(inner.join("\n")));
            i = j + 1;
            continue;
        }
        // #1516 S4: `:::: {.columns}` … `::::`, its `::: {.column}` divs
        if t.starts_with("::::") && crate::shapes::attrs(t.trim_start_matches(':')).has("columns") {
            flush(&mut prose, &mut out);
            let mut cols: Vec<(Option<f64>, String)> = Vec::new();
            let mut cur: Option<(Option<f64>, Vec<&str>)> = None;
            let mut j = i + 1;
            while j < lines.len() && lines[j].trim() != "::::" {
                let l = lines[j].trim();
                if let Some(r) = l.strip_prefix(":::").filter(|r| !r.starts_with(':')) {
                    let a = crate::shapes::attrs(r);
                    if a.has("column") {
                        let w = a
                            .get("width")
                            .and_then(|w| w.trim().trim_end_matches('%').parse::<f64>().ok())
                            .map(|w| w / 100.0);
                        cur = Some((w, Vec::new()));
                    } else if r.trim().is_empty() {
                        if let Some((w, body)) = cur.take() {
                            cols.push((w, body.join("\n")));
                        }
                    }
                } else if let Some((_, body)) = cur.as_mut() {
                    body.push(lines[j]);
                }
                j += 1;
            }
            if let Some((w, body)) = cur.take() {
                cols.push((w, body.join("\n")));
            }
            out.push(Block::Columns(cols));
            i = j + 1;
            continue;
        }
        // ::: {.callout-note} … ::: (#1468 R5): a box; a `## Title` first
        // line inside is its title. Other divs (`::: {.x}`) are prose.
        // #1516: a box (`::: {#id .box …}`), an arrow line
        if let Some(a) = t
            .strip_prefix(":::")
            .filter(|r| !r.starts_with(':'))
            .map(crate::shapes::attrs)
            .filter(|a| a.has("box") || a.has("card"))
        {
            flush(&mut prose, &mut out);
            let (inner, next) = div_body(&lines, i);
            out.push(Block::BoxDiv(a, inner.join("\n")));
            i = next;
            continue;
        }
        if let Some(ar) = crate::shapes::arrow_line(t) {
            flush(&mut prose, &mut out);
            out.push(Block::ArrowLine(ar));
            i += 1;
            continue;
        }
        // ::: notes … ::: (#1506 P3): the slide's speaker notes
        if t.strip_prefix(":::").is_some_and(notes_open) {
            flush(&mut prose, &mut out);
            let (inner, next) = div_body(&lines, i);
            out.push(Block::Notes(inner.join("\n").trim().to_string()));
            i = next;
            continue;
        }
        if let Some((kind, title)) = t.strip_prefix(":::").and_then(callout_open) {
            flush(&mut prose, &mut out);
            let (mut inner, j) = div_body(&lines, i);
            let j = j - 1;
            let mut title = title;
            let first = inner.iter().position(|l| !l.trim().is_empty());
            if let Some(k) = first {
                if let Some(h) = inner[k].trim().strip_prefix("## ") {
                    title = title.or_else(|| Some(h.trim().to_string()));
                    inner.remove(k);
                }
            }
            out.push(Block::Callout(
                kind,
                title,
                inner.join("\n").trim().to_string(),
            ));
            i = j + 1;
            continue;
        }
        // any other fence is prose, kept whole (a `#` inside is not a heading)
        if t.starts_with("```") || t.starts_with("~~~") {
            let fence = &t[..3];
            prose.push(line);
            i += 1;
            while i < lines.len() {
                prose.push(lines[i]);
                let done = lines[i].trim_start().starts_with(fence);
                i += 1;
                if done {
                    break;
                }
            }
            continue;
        }
        let level = t.chars().take_while(|&c| c == '#').count();
        if (level == 1 || level == 2) && t[level..].starts_with(' ') {
            flush(&mut prose, &mut out);
            out.push(Block::Heading(level, t[level..].trim().to_string()));
        } else {
            prose.push(line);
        }
        i += 1;
    }
    flush(&mut prose, &mut out);
    out
}

/// The captions of a text's Markdown tables (`: Caption {#tbl-x}` on a line
/// under the table, #1597): (line, caption, label).
fn caption_lines(p: &str) -> Vec<(usize, String, Option<String>)> {
    let lines: Vec<&str> = p.lines().collect();
    let mut out = Vec::new();
    for (k, l) in lines.iter().enumerate() {
        let Some(text) = l.strip_prefix(": ") else {
            continue;
        };
        // right under a table, or one blank line below it
        let above = lines[..k]
            .iter()
            .rev()
            .take(2)
            .find(|x| !x.trim().is_empty());
        if !above.is_some_and(|x| x.trim_start().starts_with('|')) {
            continue;
        }
        let text = text.trim();
        let (text, label) = match text.strip_suffix('}').and_then(|t| t.rsplit_once("{#")) {
            Some((t, l)) if l.starts_with("tbl-") => (t.trim(), Some(l.trim().to_string())),
            _ => (text, None),
        };
        out.push((k, text.to_string(), label));
    }
    out
}

/// A text with its tables' captions set above them, numbered when labelled.
fn table_captions(p: &str, numbers: &BTreeMap<String, String>) -> String {
    let caps = caption_lines(p);
    if caps.is_empty() {
        return p.to_string();
    }
    let mut lines: Vec<String> = p.lines().map(str::to_string).collect();
    for (k, text, label) in caps.iter().rev() {
        lines.remove(*k);
        let mut at = *k;
        while at > 0 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        while at > 0 && lines[at - 1].contains('|') && !lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        let head = match label.as_ref().and_then(|l| numbers.get(l)) {
            Some(n) => format!("**{n}.** {text}"),
            None => text.clone(),
        };
        lines.splice(at..at, [String::new(), head, String::new()]);
    }
    lines.join("\n")
}

/// `@fig-x` / `@tbl-x` → "Figure n" / "Table n" (unknown ones kept, warned);
/// with `link`, a Markdown link to the panel (`#fig-x`, which a story scrolls
/// to the panel of that `-- @name`).
fn cross_refs(
    text: &str,
    numbers: &BTreeMap<String, String>,
    warnings: &mut Vec<String>,
    link: bool,
) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        let label: String = tail[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let label = label.trim_end_matches(['-', '_']).to_string();
        let is_ref =
            (label.starts_with("fig-") || label.starts_with("tbl-") || label.starts_with("lst-"))
                && !before.ends_with(|c: char| c.is_ascii_alphanumeric());
        if is_ref {
            match numbers.get(&label) {
                Some(n) if link => out.push_str(&format!("[{n}](#{label})")),
                Some(n) => out.push_str(n),
                None => {
                    warnings.push(format!(
                        "report/unknown-ref: @{label} names no labelled chunk"
                    ));
                    out.push('@');
                    out.push_str(&label);
                }
            }
            rest = &tail[1 + label.len()..];
        } else {
            out.push('@');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Footnote definitions (`[^key]: text`, continued by indented lines) taken
/// out of the body: (the body without them, key → text).
fn footnote_defs(body: &str) -> (String, BTreeMap<String, String>) {
    let mut defs = BTreeMap::new();
    let mut kept = Vec::new();
    let mut cur: Option<String> = None;
    for line in body.lines() {
        if let Some(rest) = line.strip_prefix("[^") {
            if let Some((key, text)) = rest.split_once("]:") {
                defs.insert(key.to_string(), text.trim().to_string());
                cur = Some(key.to_string());
                continue;
            }
        }
        if let Some(k) = &cur {
            if line.starts_with("    ") || line.starts_with('\t') {
                let t = defs.get_mut(k).expect("current note");
                t.push(' ');
                t.push_str(line.trim());
                continue;
            }
        }
        cur = None;
        kept.push(line);
    }
    (kept.join("\n"), defs)
}

/// `[^key]` → a superscript number (in reading order, `order` grows).
fn footnote_refs(text: &str, order: &mut Vec<String>) -> String {
    const SUP: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("[^") {
        let (before, tail) = rest.split_at(at);
        out.push_str(before);
        match tail[2..].find(']') {
            Some(end) if !tail[2..2 + end].contains(char::is_whitespace) => {
                let key = tail[2..2 + end].to_string();
                let n = match order.iter().position(|k| *k == key) {
                    Some(i) => i + 1,
                    None => {
                        order.push(key);
                        order.len()
                    }
                };
                out.extend(
                    n.to_string()
                        .chars()
                        .map(|d| SUP[d.to_digit(10).unwrap_or(0) as usize]),
                );
                rest = &tail[2 + end + 1..];
            }
            _ => {
                out.push_str("[^");
                rest = &tail[2..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A `reference-doc:` the hosts may read (#1506 P2): a `.potx` or `.pptx`
/// file name in the report's folder (or under it), never a path out of it.
pub fn reference_doc_ok(name: &str) -> bool {
    let n = name.trim();
    let l = n.to_ascii_lowercase();
    (l.ends_with(".potx") || l.ends_with(".pptx"))
        && n.len() <= 200
        && !n.starts_with('/')
        && !n.starts_with('\\')
        && !n.contains(':')
        && !n.split(['/', '\\']).any(|p| p == ".." || p.is_empty())
}

/// Compile a report to its story dashboard (see the module docs); it reads
/// no files (a `bibliography:` file is not found: see
/// [`md_to_dashboard_with`]).
pub fn md_to_dashboard(md: &str) -> Compiled {
    md_to_dashboard_with(md, &|_| None)
}

/// [`md_to_dashboard`] with `read(name)`: the text of a file the front
/// matter names (`bibliography: refs.bib`), `None` when there is none.
pub fn md_to_dashboard_with(md: &str, read: &dyn Fn(&str) -> Option<String>) -> Compiled {
    let (meta, body) = front_matter(md);
    let mut warnings = Vec::new();
    // footnotes (#1468 R2): references numbered in reading order, the notes
    // collected into a last "Notes" part
    let (body, notes) = footnote_defs(body);
    let mut note_order: Vec<String> = Vec::new();
    let blocks = blocks(&body);
    // citations (#1468 R4): the works from the files the front matter names
    // and the ```{=bibtex} blocks; each citation marked where it stands,
    // formatted at the end in reading order
    let mut bib = crate::cite::Bib::default();
    let files = match meta.get("bibliography") {
        Some(Meta::Text(t)) => vec![t.clone()],
        Some(Meta::List(l)) => l.clone(),
        _ => Vec::new(),
    };
    for f in files.iter().map(|f| f.trim()).filter(|f| !f.is_empty()) {
        match read(f) {
            Some(text) => {
                let yaml = f.ends_with(".yaml") || f.ends_with(".yml");
                bib.add(&text, yaml, f, &mut warnings);
            }
            None => warnings.push(format!(
                "report/bibliography: {f} could not be read here (a .bib or .yaml file in the report's folder; in the browser, put the entries in a ```{{=bibtex}} block)"
            )),
        }
    }
    for b in &blocks {
        if let Block::Bib(t) = b {
            bib.add(t, false, "a ```{=bibtex} block", &mut warnings);
        }
    }
    let mut cites: Vec<crate::cite::Cite> = Vec::new();
    // #1503: `echo: true` at the top, or under `execute:`, shows every chunk's SQL
    let echo_default = match (meta.get("echo"), meta.get("execute")) {
        (Some(Meta::Text(t)), _) => t.trim() == "true",
        (_, Some(Meta::Map(m))) => m
            .get("echo")
            .and_then(Meta::text)
            .is_some_and(|t| t.trim() == "true"),
        _ => false,
    };

    // #1604: `charts: editable` — every chart a native one in PowerPoint
    let charts = meta.get("charts").and_then(Meta::text);
    let editable_default = match charts.as_deref().map(str::trim) {
        None | Some("" | "picture" | "pictures") => false,
        Some("editable") => true,
        Some(other) => {
            warnings.push(format!(
                "report/unknown-option: charts: {other} is neither editable nor picture"
            ));
            false
        }
    };

    // number the labelled chunks in reading order
    let (mut figs, mut tbls, mut lsts) = (0, 0, 0);
    let mut numbers = BTreeMap::new();
    // Markdown tables with a label (#1597): no panel to link to
    let mut prose_tables: Vec<String> = Vec::new();
    for b in &blocks {
        if let Block::Prose(p) = b {
            for l in caption_lines(p).into_iter().filter_map(|c| c.2) {
                tbls += 1;
                numbers.insert(l.clone(), format!("Table {tbls}"));
                prose_tables.push(l);
            }
        }
        if let Block::Chunk(o, _) = b {
            if let Some(l) = o.get("label") {
                if l.starts_with("fig-") {
                    figs += 1;
                    numbers.insert(l.clone(), format!("Figure {figs}"));
                } else if l.starts_with("tbl-") {
                    tbls += 1;
                    numbers.insert(l.clone(), format!("Table {tbls}"));
                }
            }
            // #1503: a code listing (Quarto's lst-label), "Listing n"
            if let Some(l) = o.get("lst-label").filter(|l| l.starts_with("lst-")) {
                lsts += 1;
                numbers.insert(l.clone(), format!("Listing {lsts}"));
            }
        }
    }

    let mut out = Vec::new();
    let get = |k: &str| {
        meta.get(k)
            .and_then(Meta::text)
            .filter(|s| !s.trim().is_empty())
    };
    out.push(format!(
        "-- @title {}",
        get("title").unwrap_or_else(|| "Report".into())
    ));
    if let Some(d) = get("description").or_else(|| get("subtitle")) {
        out.push(format!("-- @description {}", d.replace('\n', " ")));
    }
    // #1479 P4: slides and the paper, as header lines the renderers read
    let fmt = meta.get("format");
    let slides = match fmt {
        Some(Meta::Text(t)) => t.trim().eq_ignore_ascii_case("slides"),
        Some(Meta::Map(m)) => {
            m.get("slides")
                .is_some_and(|v| matches!(v, Meta::Text(t) if t != "false"))
                || m.get("type")
                    .and_then(Meta::text)
                    .is_some_and(|t| t.eq_ignore_ascii_case("slides"))
        }
        _ => false,
    };
    if slides {
        out.push("-- @format slides".into());
    }
    let paper = match fmt {
        Some(Meta::Map(m)) => m.get("paper").and_then(Meta::text),
        _ => None,
    }
    .or_else(|| get("paper"));
    if let Some(p) = paper {
        out.push(format!("-- @paper {}", p.trim()));
    }
    // #1506 P2: a PowerPoint template in the report's folder
    let reference = match fmt {
        Some(Meta::Map(m)) => m.get("reference-doc").and_then(Meta::text),
        _ => None,
    }
    .or_else(|| get("reference-doc"));
    if let Some(r) = reference {
        if reference_doc_ok(&r) {
            out.push(format!("-- @reference-doc {}", r.trim()));
        } else {
            warnings.push(format!(
                "report/reference-doc: {} is not a .potx or .pptx file in the report's folder",
                r.trim()
            ));
        }
    }
    for k in ["group", "tags", "owner"] {
        if let Some(v) = get(k) {
            out.push(format!("-- @{k} {v}"));
        }
    }
    out.push("-- @layout story".into());
    if let Some(Meta::Map(params)) = meta.get("params") {
        for (name, v) in params {
            let (opts, default) = match v {
                Meta::List(l) if !l.is_empty() => (l.clone(), l[0].clone()),
                Meta::Text(t) => (vec![t.clone()], t.clone()),
                _ => continue,
            };
            out.push(format!(
                "-- @param {name} [{}] = {default}",
                opts.join(", ")
            ));
        }
    }

    // the title block: author, date, abstract (#1468 R2), as header lines
    for k in ["author", "date"] {
        if let Some(v) = get(k) {
            out.push(format!("-- @{k} {}", v.replace('\n', " ")));
        }
    }
    if let Some(a) = get("abstract") {
        // an empty `-- @abstract` line keeps a paragraph break
        for l in a.trim().lines() {
            out.push(format!("-- @abstract {}", l.trim()).trim_end().to_string());
        }
    }
    let header_end = out.len();
    out.push(String::new());

    // #1516: a run of boxes and arrows is one ```{=shapes} block
    let mut shapes = crate::shapes::Shapes::default();
    let mut box_ids: Vec<String> = Vec::new();
    let mut arrows_all: Vec<crate::shapes::Arrow> = Vec::new();
    let flush_shapes = |shapes: &mut crate::shapes::Shapes, out: &mut Vec<String>| {
        if !shapes.is_empty() {
            out.push(format!(
                "SELECT {}::MARKDOWN;",
                sql_text(&format!("```{{=shapes}}\n{}\n```", shapes.json()))
            ));
            *shapes = crate::shapes::Shapes::default();
        }
    };
    let mut appendices = 0u8;
    let mut diagrams = 0usize;
    // #1468 R7: appendices go after the References and Notes, as in Quarto:
    // what an appendix part compiled to is cut out here and put back last
    let mut app_from: Option<usize> = None;
    let mut app: Vec<String> = Vec::new();
    for b in blocks {
        match &b {
            Block::BoxDiv(..) | Block::ArrowLine(_) | Block::Diagram(..) => {}
            // #1516 S4: columns as one ```{=columns} block
            Block::Columns(cols) => {
                flush_shapes(&mut shapes, &mut out);
                let v = serde_json::json!({"columns": cols.iter().map(|(w, md)| serde_json::json!({"width": w, "md": md})).collect::<Vec<_>>()});
                out.push(format!(
                    "SELECT {}::MARKDOWN;",
                    sql_text(&format!("```{{=columns}}\n{v}\n```"))
                ));
                continue;
            }
            _ => flush_shapes(&mut shapes, &mut out),
        }
        match b {
            Block::Columns(_) => {}
            Block::BoxDiv(a, text) => {
                let n = box_ids.len() + 1;
                let sh = crate::shapes::shape_of(&a, &text, n, &mut warnings);
                if box_ids.contains(&sh.id) {
                    warnings.push(format!("report/box: #{} is used by two boxes", sh.id));
                }
                box_ids.push(sh.id.clone());
                shapes.shapes.push(sh);
            }
            Block::ArrowLine(ar) => {
                arrows_all.push(ar.clone());
                shapes.arrows.push(ar);
            }
            Block::Diagram(a, src) => {
                diagrams += 1;
                let prefix = format!("d{diagrams}-");
                let d = crate::shapes::diagram::diagram(&a, &src, &prefix, &mut warnings);
                for sh in d.shapes {
                    box_ids.push(sh.id.clone());
                    shapes.shapes.push(sh);
                }
                for ar in d.arrows {
                    arrows_all.push(ar.clone());
                    shapes.arrows.push(ar);
                }
            }
            Block::Heading(1, t) => {
                // #1468 R5: `# Data {.appendix}` → "Appendix A: Data", a part
                // the typeset document doesn't number
                let slide = slide_comment(&t);
                let (t, appendix) = heading_attrs(&t);
                if let Some(from) = app_from.take() {
                    app.extend(out.drain(from..));
                }
                if appendix {
                    app_from = Some(out.len());
                    out.extend(slide);
                    let letter = (b'A' + appendices % 26) as char;
                    appendices += 1;
                    out.push("-- @appendix".into());
                    out.push(format!(
                        "SELECT {}::TAB;",
                        sql_text(&format!("Appendix {letter}: {t}"))
                    ));
                } else {
                    out.extend(slide);
                    out.push(format!("SELECT {}::TAB;", sql_text(&t)));
                }
            }
            Block::Heading(_, t) => {
                out.extend(slide_comment(&t));
                out.push(format!(
                    "SELECT {}::SUBTAB;",
                    sql_text(&heading_attrs(&t).0)
                ));
            }
            Block::Callout(kind, title, text) => {
                let text = crate::cite::mark(&text, &mut cites, &|k| bib.has(k), &mut warnings);
                let text = footnote_refs(
                    &cross_refs(&text, &numbers, &mut warnings, true),
                    &mut note_order,
                );
                let title = title
                    .map(|t| format!(", {}::TITLE", sql_text(&t)))
                    .unwrap_or_default();
                out.push(format!(
                    "SELECT {}::MARKDOWN, '{kind}'::CALLOUT{title};",
                    sql_text(&text)
                ));
            }
            Block::Bib(_) => {}
            // #1506 P3: as `-- @notes` lines inside the last statement shown
            // (setup isn't), so no page shows them; before any, the title
            // slide's (`-- @title-notes` in the header)
            Block::Notes(text) if !text.is_empty() => {
                let lines = |key: &str| -> String {
                    text.lines()
                        .map(|l| format!("-- @{key} {}", l.trim_end()).trim_end().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                let shown = out.iter().rposition(|l| {
                    l.trim_end().ends_with(';')
                        && crate::sql::plan(l).first().is_some_and(|p| !p.setup)
                });
                match shown {
                    Some(k) => {
                        let stmt = out[k]
                            .trim_end()
                            .trim_end_matches(';')
                            .trim_end()
                            .to_string();
                        out[k] = format!("{stmt}\n{}\n;", lines("notes"));
                    }
                    None => out.insert(header_end, lines("title-notes")),
                }
            }
            Block::Notes(_) => {}
            Block::Prose(p) => {
                let p = table_captions(&p, &numbers);
                let p = crate::cite::mark(&p, &mut cites, &|k| bib.has(k), &mut warnings);
                let p = footnote_refs(
                    &cross_refs(&p, &numbers, &mut warnings, true),
                    &mut note_order,
                );
                out.push(format!("SELECT {}::MARKDOWN;", sql_text(&p)));
            }
            Block::Chunk(opts, sql) => {
                for k in opts.keys() {
                    if ![
                        "label",
                        "fig-cap",
                        "tbl-cap",
                        "include",
                        "echo",
                        "eval",
                        "editable",
                        "lst-label",
                        "lst-cap",
                    ]
                    .contains(&k.as_str())
                    {
                        warnings.push(format!("report/unknown-option: #| {k} is not a chunk option this version reads"));
                    }
                }
                if opts.get("eval").is_some_and(|v| v == "false") {
                    continue;
                }
                let stmts: Vec<String> = split_statements(&sql)
                    .into_iter()
                    .map(|s| s.trim().trim_end_matches(';').trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let included = opts.get("include").is_none_or(|v| v != "false");
                // a numbered caption: a figure's under it (the caption style),
                // a table's above it (as tables are captioned)
                let caption = |cap: &String, warnings: &mut Vec<String>| {
                    let num = opts.get("label").and_then(|l| numbers.get(l));
                    let text = match num {
                        Some(n) => format!("**{n}.** {cap}"),
                        None => cap.clone(),
                    };
                    cross_refs(&text, &numbers, warnings, false)
                };
                // #1503: its SQL shown above its output (`echo: true`, or the
                // document's `echo:` / `execute: {echo: true}`), a numbered
                // listing with `lst-label` / `lst-cap`
                let echo = match opts.get("echo") {
                    Some(v) => v == "true",
                    None => echo_default,
                };
                if included && echo && !sql.trim().is_empty() {
                    let lst = opts.get("lst-label").filter(|l| l.starts_with("lst-"));
                    let head = match (lst.and_then(|l| numbers.get(l)), opts.get("lst-cap")) {
                        (Some(n), Some(c)) => format!("**{n}.** {c}\n\n"),
                        (Some(n), None) => format!("**{n}.**\n\n"),
                        (None, Some(c)) => format!("{c}\n\n"),
                        (None, None) => String::new(),
                    };
                    let head = cross_refs(&head, &numbers, &mut warnings, false);
                    if let Some(l) = lst {
                        out.push(format!("-- @name {l}"));
                    }
                    out.push(format!(
                        "SELECT {}::MARKDOWN, 'plain'::MARKDOWN_STYLE;",
                        sql_text(&format!("{head}```sql\n{}\n```", sql.trim()))
                    ));
                }
                let fig_cap = opts.get("fig-cap").filter(|_| included);
                let tbl_cap = opts.get("tbl-cap").filter(|_| included);
                let n = stmts.len();
                for (i, s) in stmts.into_iter().enumerate() {
                    if i + 1 == n {
                        if let Some(cap) = tbl_cap {
                            let text = caption(cap, &mut warnings);
                            out.push(format!("SELECT {}::MARKDOWN;", sql_text(&text)));
                        }
                        if let Some(l) = opts.get("label") {
                            out.push(format!("-- @name {l}"));
                        }
                        if match opts.get("editable") {
                            Some(v) => v == "true",
                            None => editable_default,
                        } {
                            out.push("-- @editable".into());
                        }
                        // the numbered caption is the figure's title (a
                        // contract plot call never asks for one, #1520)
                        let contract = || {
                            crate::sql::plan(&s)
                                .first()
                                .is_some_and(|p| p.contract.is_some())
                        };
                        if fig_cap.is_some() && !contract() {
                            out.push("-- @lint_allow design/untitled-chart".into());
                        }
                    }
                    out.push(format!("{s};"));
                }
                if let Some(cap) = fig_cap {
                    let text = caption(cap, &mut warnings);
                    out.push(format!(
                        "SELECT {}::MARKDOWN, 'caption'::MARKDOWN_STYLE;",
                        sql_text(&text)
                    ));
                }
            }
        }
    }
    flush_shapes(&mut shapes, &mut out);
    for ar in &arrows_all {
        for end in [&ar.from, &ar.to] {
            if !box_ids.contains(end) {
                warnings.push(format!(
                    "report/arrow: no box #{end} (from={} to={})",
                    ar.from, ar.to
                ));
            }
        }
    }
    if let Some(from) = app_from.take() {
        app.extend(out.drain(from..));
    }
    // the notes' text may cite too: marked before the citations are formatted
    let note_list: Vec<String> = note_order
        .iter()
        .enumerate()
        .map(|(i, k)| match notes.get(k) {
            Some(t) => format!(
                "{}. {}",
                i + 1,
                crate::cite::mark(t, &mut cites, &|k| bib.has(k), &mut warnings)
            ),
            None => {
                warnings.push(format!(
                    "report/unknown-footnote: [^{k}] has no [^{k}]: definition"
                ));
                format!("{}. ?", i + 1)
            }
        })
        .collect();
    // the citations formatted, the works cited listed in a part of their own
    let rendered = bib.render(
        &cites,
        get("csl").as_deref(),
        get("lang").as_deref(),
        &mut warnings,
    );
    if !rendered.entries.is_empty() {
        let title = get("reference-section-title").unwrap_or_else(|| "References".into());
        out.push(format!("SELECT {}::TAB;", sql_text(&title)));
        out.push(format!(
            "SELECT {}::MARKDOWN;",
            sql_text(&rendered.entries.join("\n\n"))
        ));
    }
    if !note_list.is_empty() {
        out.push("SELECT 'Notes'::TAB;".into());
        out.push(format!(
            "SELECT {}::MARKDOWN;",
            sql_text(&note_list.join("\n"))
        ));
    }
    out.extend(app);
    if !cites.is_empty() {
        for line in out.iter_mut() {
            if line.contains('\u{E000}') {
                for (n, text) in rendered.cites.iter().enumerate() {
                    *line = line.replace(&crate::cite::placeholder(n), &text.replace('\'', "''"));
                }
            }
        }
    }
    for l in &prose_tables {
        let n = &numbers[l];
        for line in out.iter_mut() {
            *line = line.replace(&format!("[{n}](#{l})"), n);
        }
    }
    for k in notes.keys().filter(|k| !note_order.contains(k)) {
        warnings.push(format!(
            "report/unused-footnote: [^{k}]: is never referenced"
        ));
    }
    Compiled {
        sql: out.join("\n") + "\n",
        meta,
        warnings,
    }
}

/// A dashboard as a report (#1479): its `.sql` as `report.md` — the header
/// as front matter, `::TAB` / `::SUBTAB` / `::SECTION` as `#` / `##`
/// headings, a plain text (`SELECT '…'::MARKDOWN`) as prose, setup as
/// `{sql}` chunks with `include: false`, every other statement as a `{sql}`
/// chunk as written (its comments and `-- @name` kept). One way only: a
/// report doesn't turn back into a dashboard.
pub fn dashboard_to_md(script: &str) -> String {
    use crate::host::serving::parse_dashboard_meta;
    let meta = parse_dashboard_meta("", script);
    let yaml = |v: &str| {
        let v = v.trim();
        if v.is_empty()
            || v.contains(": ")
            || v.contains(" #")
            || v.starts_with([
                '"', '\'', '[', '{', '-', '#', '|', '>', '&', '*', '!', '%', '@',
            ])
        {
            format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            v.to_string()
        }
    };
    let mut out = vec!["---".to_string(), format!("title: {}", yaml(&meta.title))];
    if let Some(d) = &meta.description {
        out.push(format!("subtitle: {}", yaml(d)));
    }
    for (k, v) in [("author", &meta.author), ("date", &meta.date)] {
        if let Some(v) = v {
            out.push(format!("{k}: {}", yaml(v)));
        }
    }
    if let Some(a) = &meta.r#abstract {
        out.push("abstract: |".into());
        out.extend(a.lines().map(|l| format!("  {l}").trim_end().to_string()));
    }
    if let Some(g) = &meta.group {
        out.push(format!("group: {}", yaml(g)));
    }
    if !meta.tags.is_empty() {
        out.push(format!("tags: [{}]", meta.tags.join(", ")));
    }
    if let Some(o) = &meta.owner {
        out.push(format!("owner: {}", yaml(o)));
    }
    if !meta.params.is_empty() {
        out.push("params:".into());
        for p in &meta.params {
            // the default first: a report's default is its list's first value
            let mut vals = vec![p.default.clone()];
            vals.extend(p.allowed.iter().filter(|v| **v != p.default).cloned());
            out.push(format!("  {}: [{}]", p.name, vals.join(", ")));
        }
    }
    let slides = meta.format.as_deref() == Some("slides");
    match (slides, &meta.paper) {
        (false, None) => {}
        (s, p) => {
            out.push("format:".into());
            if s {
                out.push("  slides: true".into());
            }
            if let Some(p) = p {
                out.push(format!("  paper: {p}"));
            }
        }
    }
    if let Some(r) = &meta.reference_doc {
        out.push(format!("reference-doc: {r}"));
    }
    out.push("---".into());

    // a header line: a `-- @key` line parse_dashboard_meta reads (they went
    // into the front matter); other comments stay with their statement
    let header = |l: &str| {
        let l = l.trim();
        l.strip_prefix("-- @").is_some_and(|r| {
            let k: String = r
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            matches!(
                k.as_str(),
                "title"
                    | "nav"
                    | "id"
                    | "group"
                    | "description"
                    | "owner"
                    | "certified"
                    | "order"
                    | "tags"
                    | "refresh"
                    | "astables"
                    | "markdown_style"
                    | "layout"
                    | "term"
                    | "author"
                    | "date"
                    | "abstract"
                    | "format"
                    | "paper"
                    | "reference-doc"
                    | "param"
                    | "inputs"
                    | "schema"
                    | "load"
                    | "vars"
            )
        })
    };
    // a literal: `SELECT '<text>'` (and an optional `, '<title>'::TITLE`)
    let literal = |stmt: &str, role: &str| -> Option<(String, Option<String>)> {
        let s = stmt.trim().trim_end_matches(';').trim();
        let rest = s
            .strip_prefix("SELECT")
            .or_else(|| s.strip_prefix("select"))?
            .trim_start();
        let (text, rest) = quoted(rest)?;
        let rest = rest.trim_start();
        let rest = rest.strip_prefix("::")?.trim_start();
        if !rest.get(..role.len())?.eq_ignore_ascii_case(role) {
            return None;
        }
        let rest = rest[role.len()..].trim_start();
        if rest.is_empty() {
            return Some((text, None));
        }
        let (title, after) = quoted(rest.strip_prefix(',')?.trim_start())?;
        let after = after.trim_start().strip_prefix("::")?.trim();
        after
            .eq_ignore_ascii_case("TITLE")
            .then_some((text, Some(title)))
    };
    let mut setup: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<String>, setup: &mut Vec<String>| {
        if !setup.is_empty() {
            out.push(String::new());
            out.push("```{sql}".into());
            out.push("#| include: false".into());
            out.append(setup);
            out.push("```".into());
        }
    };
    for raw in split_statements(script) {
        let kept: Vec<&str> = raw.lines().filter(|l| !header(l)).collect();
        let text = kept.join("\n").trim().to_string();
        let clean = crate::sql::strip_comments(&text);
        if clean.trim().is_empty() {
            continue;
        }
        let Some(p) = crate::sql::plan(&text).into_iter().next() else {
            continue;
        };
        if p.setup {
            setup.push(format!("{text};"));
            continue;
        }
        flush(&mut out, &mut setup);
        let has = |r: crate::Role| p.roles.iter().any(|(_, x)| *x == r);
        let only = |rs: &[crate::Role]| p.roles.iter().all(|(_, x)| rs.contains(x));
        use crate::Role as R;
        if let Some(h) = [(R::Tab, "#"), (R::SubTab, "##"), (R::Section, "##")]
            .into_iter()
            .find(|(r, _)| has(*r) && p.roles.len() == 1)
            .and_then(|(r, h)| literal(&clean, r.token()).map(|(t, _)| (h, t)))
        {
            out.push(String::new());
            out.push(format!("{} {}", h.0, h.1));
            continue;
        }
        if has(R::Markdown) && only(&[R::Markdown, R::Title]) {
            if let Some((t, title)) = literal(&clean, "MARKDOWN").filter(|(t, _)| !t.contains("{{"))
            {
                out.push(String::new());
                if let Some(title) = title {
                    out.push(format!("**{title}**"));
                    out.push(String::new());
                }
                out.push(t);
                continue;
            }
        }
        out.push(String::new());
        out.push("```{sql}".into());
        out.push(format!("{text};"));
        out.push("```".into());
    }
    flush(&mut out, &mut setup);
    out.join("\n") + "\n"
}

/// A SQL string literal at the start of `s` (`'it''s'`) → its text and the
/// rest.
fn quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.char_indices();
    if chars.next()?.1 != '\'' {
        return None;
    }
    let mut text = String::new();
    let mut it = chars.peekable();
    while let Some((i, c)) = it.next() {
        if c == '\'' {
            if it.peek().is_some_and(|(_, n)| *n == '\'') {
                it.next();
                text.push('\'');
            } else {
                return Some((text, &s[i + 1..]));
            }
        } else {
            text.push(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "---
title: \"Churn review\"
subtitle: Q4 2026
author: Customer team
date: 2026-12-04
abstract: |
  Churn fell after the onboarding calls.
  This report checks why.
tags: [churn, survival]
params:
  region: [EU, US]
  year: 2026
---

# Results

Churn fell (@fig-churn); the numbers are in @tbl-n. Mail me at a@fig-churn.

```{sql}
#| include: false
CREATE TEMP TABLE t AS SELECT 1 AS m, 0.2 AS churn
```

```{sql}
#| label: fig-churn
#| fig-cap: Churn by month, see @tbl-n
SELECT m::XAXIS, churn::LINECHART FROM t
```

## Detail

```sql
-- shown, not run
# not a heading
```

```{sql}
#| label: tbl-n
#| tbl-cap: The numbers
#| colour: red
SELECT * FROM t; SELECT m::XAXIS, churn::TABLE FROM t;
```

Unknown @fig-nope here.
";

    #[test]
    fn front_matter_subset() {
        let (m, body) = front_matter(REPORT);
        assert_eq!(m["title"], Meta::Text("Churn review".into()));
        assert_eq!(
            m["abstract"],
            Meta::Text("Churn fell after the onboarding calls.\nThis report checks why.".into())
        );
        assert_eq!(
            m["tags"],
            Meta::List(vec!["churn".into(), "survival".into()])
        );
        let Meta::Map(p) = &m["params"] else {
            panic!("params")
        };
        assert_eq!(p["region"], Meta::List(vec!["EU".into(), "US".into()]));
        assert!(body.starts_with("# Results"));
        let (m, _) = front_matter("---\nparams: {region: [EU, US], year: 2026}\n---\nx");
        let Meta::Map(p) = &m["params"] else {
            panic!("inline map")
        };
        assert_eq!(p["year"], Meta::Text("2026".into()));
        assert!(front_matter("no front matter").0.is_empty());
    }

    #[test]
    fn compiles_to_a_story() {
        let c = md_to_dashboard(REPORT);
        let s = &c.sql;
        for want in [
            "-- @title Churn review",
            "-- @description Q4 2026",
            "-- @tags churn, survival",
            "-- @layout story",
            "-- @param region [EU, US] = EU",
            "-- @param year [2026] = 2026",
            "-- @author Customer team\n-- @date 2026-12-04\n-- @abstract Churn fell after the onboarding calls.\n-- @abstract This report checks why.\n",
            "SELECT 'Results'::TAB;",
            "SELECT 'Detail'::SUBTAB;",
            "CREATE TEMP TABLE t AS SELECT 1 AS m, 0.2 AS churn;",
            "-- @name fig-churn\n-- @lint_allow design/untitled-chart\nSELECT m::XAXIS, churn::LINECHART FROM t;",
            "SELECT '**Figure 1.** Churn by month, see Table 1'::MARKDOWN, 'caption'::MARKDOWN_STYLE;",
            // the label goes on the chunk's last statement, a table's caption above it
            "SELECT * FROM t;\nSELECT '**Table 1.** The numbers'::MARKDOWN;\n-- @name tbl-n\nSELECT m::XAXIS, churn::TABLE FROM t;",
        ] {
            assert!(s.contains(want), "missing {want:?} in\n{s}");
        }
        // cross-references resolve; an address isn't one; a fenced block stays prose
        assert!(
            s.contains(
                "Churn fell ([Figure 1](#fig-churn)); the numbers are in [Table 1](#tbl-n). Mail me at a@fig-churn."
            ),
            "{s}"
        );
        assert!(
            s.contains("```sql\n-- shown, not run\n# not a heading\n```"),
            "{s}"
        );
        // an include: false chunk gets no caption, and the order is kept
        assert!(s.find("'Results'::TAB").unwrap() < s.find("CREATE TEMP TABLE").unwrap());
        assert_eq!(
            c.warnings,
            vec![
                "report/unknown-option: #| colour is not a chunk option this version reads"
                    .to_string(),
                "report/unknown-ref: @fig-nope names no labelled chunk".to_string(),
            ]
        );
    }

    #[test]
    fn footnotes_are_numbered_and_collected() {
        let c = md_to_dashboard(
            "# A\n\nChurn fell[^why], twice[^two]. Again[^why] and[^gone].\n\n[^why]: The calls.\n    Mostly Pro.\n[^two]: See below.\n[^unused]: Never cited.\n\nAfter.\n",
        );
        let s = &c.sql;
        assert!(s.contains("Churn fell¹, twice². Again¹ and³."), "{s}");
        assert!(s.contains("SELECT 'Notes'::TAB;\nSELECT '1. The calls. Mostly Pro.\n2. See below.\n3. ?'::MARKDOWN;"), "{s}");
        assert!(!s.contains("Never cited") && s.contains("After."), "{s}");
        assert_eq!(
            c.warnings,
            vec![
                "report/unknown-footnote: [^gone] has no [^gone]: definition".to_string(),
                "report/unused-footnote: [^unused]: is never referenced".to_string(),
            ]
        );
        assert!(!md_to_dashboard("No notes [^ x] here.")
            .sql
            .contains("Notes"));
    }

    /// #1479: a dashboard as a report — and that report compiles back to
    /// the same statements.
    #[test]
    fn a_dashboard_becomes_a_report() {
        let sql = "-- @title Sales: by region\n-- @author Ana\n-- @layout story\n-- @param region [EU, US] = US\nCREATE TEMP TABLE t AS SELECT 1 AS x;\nSELECT 'Results'::TAB;\nSELECT 'It''s up.'::MARKDOWN;\n-- a comment that stays\n-- @name fig-a\nSELECT x::XAXIS, x::BARCHART FROM t;\nSELECT 'Detail'::SUBTAB;\nSELECT 'Total: {{n}}'::MARKDOWN, count(*) AS n FROM t;\n";
        let md = dashboard_to_md(sql);
        assert!(
            md.starts_with(
                "---\ntitle: \"Sales: by region\"\nauthor: Ana\nparams:\n  region: [US, EU]\n---\n"
            ),
            "{md}"
        );
        assert!(
            md.contains("```{sql}\n#| include: false\nCREATE TEMP TABLE t AS SELECT 1 AS x;\n```"),
            "{md}"
        );
        assert!(md.contains("\n# Results\n\nIt's up.\n"), "{md}");
        assert!(md.contains("```{sql}\n-- a comment that stays\n-- @name fig-a\nSELECT x::XAXIS, x::BARCHART FROM t;\n```"), "{md}");
        assert!(
            md.contains("\n## Detail\n") && md.contains("SELECT 'Total: {{n}}'::MARKDOWN"),
            "{md}"
        );
        assert!(!md.contains("@layout") && !md.contains("@author"), "{md}");
        // and back: the same statements, in order
        let back = md_to_dashboard(&md).sql;
        for want in [
            "-- @title Sales: by region",
            "-- @param region [US, EU] = US",
            "SELECT 'Results'::TAB;",
            "SELECT 'It''s up.'::MARKDOWN;",
            "SELECT x::XAXIS, x::BARCHART FROM t;",
            "SELECT 'Detail'::SUBTAB;",
        ] {
            assert!(back.contains(want), "missing {want:?} in\n{back}");
        }
    }

    /// #1468 R4: citations from a file and a ```{=bibtex} block, formatted
    /// (with `cite`) or kept as written (without), a References part
    /// before the Notes.
    #[test]
    fn citations_and_references() {
        let md = "---\ntitle: T\nbibliography: refs.bib\n---\n# A\nCalls help [@smith2020, p. 3].[^n] Lee's 'study' @lee19 agrees.\n\n[^n]: See [@lee19].\n\n```{=bibtex}\n@article{lee19, author = {Lee, Bo}, title = {Calls}, journal = {J. R.}, year = {2019}}\n```\n";
        let read = |name: &str| {
            (name == "refs.bib").then(|| {
                "@book{smith2020, author = {Smith, Ann}, title = {Care}, publisher = {Acme}, year = {2020}}".to_string()
            })
        };
        let c = md_to_dashboard_with(md, &read);
        assert!(
            !c.sql.contains("@article") && !c.sql.contains('\u{E000}'),
            "{}",
            c.sql
        );
        #[cfg(feature = "cite")]
        {
            assert!(c.warnings.is_empty(), "{:?}", c.warnings);
            assert!(
                c.sql.contains("Calls help (Smith, 2020, p. 3)."),
                "{}",
                c.sql
            );
            assert!(
                c.sql.contains("Lee''s ''study'' Lee (2019) agrees."),
                "{}",
                c.sql
            );
            let refs = c.sql.find("SELECT 'References'::TAB;").expect("references");
            let notes = c.sql.find("SELECT 'Notes'::TAB;").expect("notes");
            assert!(
                refs < notes && c.sql[notes..].contains("1. See (Lee, 2019)."),
                "{}",
                c.sql
            );
            assert!(
                c.sql[refs..notes].contains("Smith, A. (2020). *Care*"),
                "{}",
                c.sql
            );
        }
        #[cfg(not(feature = "cite"))]
        {
            assert!(
                c.sql.contains("Calls help [@smith2020, p. 3]."),
                "{}",
                c.sql
            );
            assert!(!c.sql.contains("'References'::TAB"));
            assert!(
                c.warnings
                    .iter()
                    .any(|w| w.starts_with("report/citations-off")),
                "{:?}",
                c.warnings
            );
        }
        // no file reader: the file is named in a warning
        let c = md_to_dashboard(md);
        assert!(
            c.warnings
                .iter()
                .any(|w| w.starts_with("report/bibliography: refs.bib")),
            "{:?}",
            c.warnings
        );
    }

    /// #1521: a heading's `layout=` / `subtitle=` ride along as a
    /// `-- @slide {…}` line on its ::TAB / ::SUBTAB, which the plan keeps.
    #[test]
    fn slide_layout_attributes() {
        let md = "---\nformat: slides\n---\n# Intro {layout=\"Section Header\" subtitle=\"What to expect\"}\n## Part two {subtitle='Say \"hi\"'}\n# Plain {#p .x}\n# Back {.appendix layout=Closing}\n";
        let c = md_to_dashboard(md);
        assert!(
            c.sql.contains("-- @slide {layout=\"Section Header\" subtitle=\"What to expect\"}\nSELECT 'Intro'::TAB;"),
            "{}",
            c.sql
        );
        assert!(
            c.sql
                .contains("-- @slide {subtitle=\"Say  hi\"}\nSELECT 'Part two'::SUBTAB;"),
            "{}",
            c.sql
        );
        assert!(c.sql.contains("SELECT 'Plain'::TAB;"), "{}", c.sql);
        assert_eq!(c.sql.matches("@slide").count(), 3, "{}", c.sql);
        assert!(
            c.sql.contains(
                "-- @slide {layout=\"Closing\"}\n-- @appendix\nSELECT 'Appendix A: Back'::TAB;"
            ),
            "{}",
            c.sql
        );
        let slides: Vec<Option<String>> = crate::sql::plan(&c.sql)
            .into_iter()
            .filter(|p| {
                p.roles
                    .iter()
                    .any(|(_, r)| matches!(r, crate::Role::Tab | crate::Role::SubTab))
            })
            .map(|p| p.slide)
            .collect();
        assert_eq!(
            slides,
            [
                Some("{layout=\"Section Header\" subtitle=\"What to expect\"}".to_string()),
                Some("{subtitle=\"Say  hi\"}".to_string()),
                None,
                Some("{layout=\"Closing\"}".to_string()),
            ]
        );
    }

    /// #1516 S4: `:::: {.columns}` becomes one ```{=columns} block with
    /// each column's width and Markdown.
    #[test]
    fn columns_compile() {
        let md = "---\nformat: slides\n---\n# A\n:::: {.columns}\n::: {.column width=\"40%\"}\nLeft **text**\n:::\n::: {.column}\n![](assets/x.png)\n:::\n::::\nAfter.\n";
        let c = md_to_dashboard(md);
        let at = c.sql.find("```{=columns}").expect("a columns block");
        let block = &c.sql[at..];
        assert!(
            block.contains("\"width\":0.4") && block.contains("Left **text**"),
            "{}",
            c.sql
        );
        assert!(
            block.contains("\"width\":null") && block.contains("![](assets/x.png)"),
            "{}",
            c.sql
        );
        assert!(c.sql.contains("After."), "{}", c.sql);
    }

    /// #1468 R5: callouts become ::CALLOUT boxes (kinds as the app draws
    /// them, a title from `title=` or a first `##` line); `{.appendix}`
    /// parts are lettered and marked `-- @appendix`.
    #[test]
    fn callouts_and_appendices() {
        let md = "# Results\n::: {.callout-tip title=\"Read this\"}\nCalls *help*.\n:::\n\n::: callout-important\n## Mind\nIt matters.\n:::\n\n::: {.x}\nplain div\n:::\n# Data {.appendix}\nRaw.\n# Code {.appendix #code}\n## More {#more}\n";
        let c = md_to_dashboard(md);
        assert!(
            c.sql.contains(
                "SELECT 'Calls *help*.'::MARKDOWN, 'success'::CALLOUT, 'Read this'::TITLE;"
            ),
            "{}",
            c.sql
        );
        assert!(
            c.sql
                .contains("SELECT 'It matters.'::MARKDOWN, 'note'::CALLOUT, 'Mind'::TITLE;"),
            "{}",
            c.sql
        );
        assert!(c.sql.contains("::: {.x}\nplain div\n:::"), "{}", c.sql);
        assert!(
            c.sql
                .contains("-- @appendix\nSELECT 'Appendix A: Data'::TAB;"),
            "{}",
            c.sql
        );
        assert!(
            c.sql
                .contains("-- @appendix\nSELECT 'Appendix B: Code'::TAB;\nSELECT 'More'::SUBTAB;"),
            "{}",
            c.sql
        );
        let plan = crate::sql::plan(&c.sql);
        let tabs: Vec<bool> = plan
            .iter()
            .filter(|p| p.roles.iter().any(|(_, r)| *r == crate::Role::Tab))
            .map(|p| p.appendix)
            .collect();
        assert_eq!(tabs, [false, true, true]);
        // R7: appendices last, after the Notes (a part after one comes before)
        let c2 = md_to_dashboard("# A\nx[^n]\n\n[^n]: note\n\n# Data {.appendix}\nRaw.\n# B\ny\n");
        let at = |s: &str| c2.sql.find(s).unwrap();
        assert!(
            at("'B'::TAB") < at("'Notes'::TAB")
                && at("'Notes'::TAB") < at("'Appendix A: Data'::TAB"),
            "{}",
            c2.sql
        );
        assert!(
            c2.sql.trim_end().ends_with("SELECT 'Raw.'::MARKDOWN;"),
            "{}",
            c2.sql
        );
    }

    /// #1503: `echo: true` shows a chunk's SQL above its output; a
    /// `lst-label` numbers it ("Listing 1") for `@lst-x`; a document default.
    #[test]
    fn echo_shows_the_sql_and_listings_are_numbered() {
        let md = "# A\nSee @lst-q.\n```{sql}\n#| echo: true\n#| lst-label: lst-q\n#| lst-cap: The query\nSELECT 1::METRIC;\n```\n```{sql}\nSELECT 2::METRIC;\n```\n";
        let c = md_to_dashboard(md);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        assert!(c.sql.contains("See [Listing 1](#lst-q)."), "{}", c.sql);
        assert!(
            c.sql.contains("-- @name lst-q\nSELECT '**Listing 1.** The query\n\n```sql\nSELECT 1::METRIC;\n```'::MARKDOWN, 'plain'::MARKDOWN_STYLE;\nSELECT 1::METRIC;"),
            "{}",
            c.sql
        );
        assert!(
            !c.sql.contains("```sql\nSELECT 2"),
            "no echo by default: {}",
            c.sql
        );
        // the document's default; a chunk's echo: false and include: false win
        let md = "---\nexecute:\n  echo: true\n---\n```{sql}\nSELECT 1::METRIC;\n```\n```{sql}\n#| echo: false\nSELECT 2::METRIC;\n```\n```{sql}\n#| include: false\nCREATE TABLE t AS SELECT 3;\n```\n";
        let c = md_to_dashboard(md);
        assert!(
            c.sql.contains("```sql\nSELECT 1::METRIC;\n```"),
            "{}",
            c.sql
        );
        assert!(
            !c.sql.contains("```sql\nSELECT 2") && !c.sql.contains("```sql\nCREATE"),
            "{}",
            c.sql
        );
    }

    /// #1479 P4: `format: slides` and a paper become header lines.
    #[test]
    fn slides_and_paper() {
        let c = md_to_dashboard("---\ntitle: T\nformat: slides\n---\n# A\n");
        assert!(c.sql.contains("-- @format slides\n"), "{}", c.sql);
        let c = md_to_dashboard("---\ntitle: T\nformat:\n  paper: us-letter\n---\n# A\n");
        assert!(
            c.sql.contains("-- @paper us-letter\n") && !c.sql.contains("@format"),
            "{}",
            c.sql
        );
        let c = md_to_dashboard("---\ntitle: T\nformat:\n  slides: true\n---\n# A\n");
        assert!(c.sql.contains("-- @format slides\n"), "{}", c.sql);
    }

    /// #1506 P3: `::: notes` — speaker notes inside the last statement
    /// shown (setup isn't), the title slide's before any.
    #[test]
    fn speaker_notes() {
        let md = "---\ntitle: T\n---\n::: notes\nWelcome everyone.\n:::\n# Results\nText.\n\n```{sql}\n#| include: false\nCREATE TEMP TABLE t AS SELECT 1 AS x\n```\n\n::: {.notes}\nStress the *drop*.\n\nThen pause.\n:::\n# Next\n";
        let c = md_to_dashboard(md);
        assert!(
            c.sql.contains("-- @title-notes Welcome everyone.\n"),
            "{}",
            c.sql
        );
        assert!(
            c.sql.contains("SELECT 'Text.'::MARKDOWN\n-- @notes Stress the *drop*.\n-- @notes\n-- @notes Then pause.\n;"),
            "{}",
            c.sql
        );
        // no page shows them: the notes are comments
        assert!(!c.sql.contains("Stress the *drop*.'"), "{}", c.sql);
        let meta = crate::host::serving::parse_dashboard_meta("r", &c.sql);
        assert_eq!(meta.title_notes.as_deref(), Some("Welcome everyone."));
        let plan = crate::sql::plan(&c.sql);
        let p = plan
            .iter()
            .find(|p| p.notes.is_some())
            .expect("a panel with notes");
        assert_eq!(
            p.notes.as_deref(),
            Some("Stress the *drop*.\n\nThen pause.")
        );
        assert!(!p.setup);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    }

    /// #1516: boxes and arrows become one ```{=shapes} block per run;
    /// an arrow to no box and a doubled id are reported.
    /// #1516 S5: a ```{diagram} becomes the slide's boxes and arrows
    /// (ids prefixed per diagram), laid out, and an arrow may join a box
    #[test]
    fn diagram_compiles_to_shapes() {
        let md = "---\ntitle: T\nformat: slides\n---\n# A\n\n```{diagram fill=accent}\nflowchart LR\na[Start] -->|go| b{Check}\n```\n\n::: {#note .box .absolute left=1in top=6in}\nNote\n:::\n[]{.arrow from=note to=d1-b}\n";
        let c = md_to_dashboard(md);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        let blocks: Vec<&str> = c.sql.matches("```{=shapes}").collect();
        assert_eq!(blocks.len(), 1, "{}", c.sql);
        let at = c.sql.find("```{=shapes}").unwrap();
        let json_text = &c.sql[at + 13..at + c.sql[at..].find("\n```'").unwrap()];
        let v: serde_json::Value = serde_json::from_str(&json_text.replace("''", "'")).unwrap();
        let sh = crate::shapes::Shapes::from_json(&v);
        let ids: Vec<(&str, &str)> = sh
            .shapes
            .iter()
            .map(|s| (s.id.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            ids,
            [("d1-a", "rect"), ("d1-b", "diamond"), ("note", "rect")]
        );
        assert!(sh.shapes[..2]
            .iter()
            .all(|s| s.x.is_some() && s.fill.as_deref() == Some("accent")));
        let arrows: Vec<(&str, &str, Option<&str>)> = sh
            .arrows
            .iter()
            .map(|a| (a.from.as_str(), a.to.as_str(), a.label.as_deref()))
            .collect();
        assert_eq!(
            arrows,
            [("d1-a", "d1-b", Some("go")), ("note", "d1-b", None)]
        );
    }

    #[test]
    fn boxes_and_arrows() {
        let md = "---\ntitle: T\nformat: slides\n---\n# A\nLead.\n\n::: {#call .box fill=accent}\nCustomer **calls**\n:::\n\n::: {#fix .box .absolute left=6in top=50%}\nFix\n:::\n[2 h]{.arrow from=call to=fix}\n[]{.arrow from=call to=gone}\n\nAfter.\n\n::: {#fix .box}\nAgain\n:::\n";
        let c = md_to_dashboard(md);
        let blocks: Vec<&str> = c.sql.matches("```{=shapes}").collect();
        assert_eq!(blocks.len(), 2, "{}", c.sql);
        let at = c.sql.find("```{=shapes}").unwrap();
        let json_text = &c.sql[at + 13..at + c.sql[at..].find("\n```'").unwrap()];
        let v: serde_json::Value = serde_json::from_str(&json_text.replace("''", "'")).unwrap();
        let sh = crate::shapes::Shapes::from_json(&v);
        assert_eq!(
            sh.shapes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["call", "fix"]
        );
        assert_eq!((sh.shapes[1].x.unwrap() * 13.333).round(), 6.0);
        assert_eq!(sh.shapes[1].y, Some(0.5));
        assert_eq!(sh.shapes[0].fill.as_deref(), Some("accent"));
        assert_eq!(sh.arrows[0].label.as_deref(), Some("2 h"));
        assert!(c.sql.find("'Lead.'").unwrap() < at && at < c.sql.find("'After.'").unwrap());
        assert!(
            c.warnings
                .iter()
                .any(|w| w == "report/arrow: no box #gone (from=call to=gone)"),
            "{:?}",
            c.warnings
        );
        assert!(
            c.warnings
                .iter()
                .any(|w| w == "report/box: #fix is used by two boxes"),
            "{:?}",
            c.warnings
        );
    }

    /// #1506 P2: `reference-doc:` (top level or under `format:`) becomes a
    /// header line the hosts read, a path out of the folder a warning; it
    /// survives the way from a dashboard back to a report.
    #[test]
    fn reference_doc() {
        for fm in [
            "reference-doc: brand.potx",
            "format:\n  reference-doc: brand.potx",
        ] {
            let c = md_to_dashboard(&format!("---\ntitle: T\n{fm}\n---\n# A\n"));
            assert!(
                c.sql.contains("-- @reference-doc brand.potx\n"),
                "{}",
                c.sql
            );
            let meta = crate::host::serving::parse_dashboard_meta("r", &c.sql);
            assert_eq!(meta.reference_doc.as_deref(), Some("brand.potx"));
            assert!(dashboard_to_md(&c.sql).contains("\nreference-doc: brand.potx\n"));
        }
        let c = md_to_dashboard("---\ntitle: T\nreference-doc: ../brand.potx\n---\n# A\n");
        assert!(!c.sql.contains("@reference-doc"), "{}", c.sql);
        assert!(c
            .warnings
            .iter()
            .any(|w| w.starts_with("report/reference-doc: ../brand.potx")));
        for ok in ["brand.potx", "t/Brand.PPTX"] {
            assert!(reference_doc_ok(ok), "{ok}");
        }
        for bad in [
            "/etc/x.potx",
            "../x.potx",
            "c:x.potx",
            "a//x.potx",
            "brand.pptm",
            "x.pdf",
            "",
        ] {
            assert!(!reference_doc_ok(bad), "{bad}");
        }
    }

    #[test]
    fn eval_false_and_paths() {
        let c = md_to_dashboard("```{sql}\n#| eval: false\nSELECT 1::METRIC\n```\n");
        assert!(!c.sql.contains("SELECT 1"), "{}", c.sql);
        assert!(c.sql.starts_with("-- @title Report\n-- @layout story"));
        assert!(
            is_report_path("x/Report.QMD") && is_report_path("a.md") && !is_report_path("a.sql")
        );
        assert_eq!(source_sql("a.sql", "SELECT 1;"), "SELECT 1;");
        assert!(source_sql("a.md", "# Hi").contains("'Hi'::TAB"));
    }

    /// #1520: a contract plot chunk's caption, with no `-- @lint_allow`
    /// for a title it never asks for
    #[test]
    fn contract_plot_caption() {
        let c = md_to_dashboard(
            "```{sql}\n#| label: fig-terms\n#| fig-cap: The terms.\nSELECT anofox_plot_terms(c) FROM coefs c\n```\n",
        );
        assert!(
            c.sql.contains(
                "-- @name fig-terms\nSELECT anofox_plot_terms(c) FROM coefs c;\n\
                 SELECT '**Figure 1.** The terms.'::MARKDOWN, 'caption'::MARKDOWN_STYLE;"
            ),
            "{}",
            c.sql
        );
    }
}
