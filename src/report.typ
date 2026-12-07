// A report as a paginated document (#1468 R3), or as slides (#1479 P4). Everything comes from
// /doc.json (src/report_pdf.rs, Doc::json) as data: text is never read as
// markup. Charts are /fig-N.svg.

#let doc = json("/doc.json")
#let sans = "Hanken Grotesk"
#let muted = luma(90)
#let rule = luma(200)
// #1479 P4: slides — 16:9, a title slide, a slide per part and section
#let slides = doc.at("slides", default: false)

#set document(title: doc.title, author: if doc.author == none { () } else { doc.author })
#set text(font: "Libertinus Serif", size: 10.5pt, lang: doc.lang, hyphenate: true)
#set par(justify: true, leading: 0.62em, spacing: 1.05em)
#set page(
  paper: doc.paper,
  // white paper, also in the pages the Reports page shows (SVG)
  fill: white,
  margin: (x: 2.5cm, top: 2.6cm, bottom: 2.4cm),
  header: context {
    if here().page() > 1 {
      set text(font: sans, size: 7.5pt, fill: muted)
      doc.title
      if doc.date != none { h(1fr); doc.date }
      v(-0.5em)
      line(length: 100%, stroke: 0.4pt + rule)
    }
  },
  footer: context {
    set text(font: sans, size: 7.5pt, fill: muted)
    h(1fr)
    counter(page).display("1 / 1", both: true)
    h(1fr)
  },
)
#set heading(numbering: "1.1")
#show heading: set text(font: sans, weight: "semibold")
#show heading.where(level: 1): it => {
  v(1.4em, weak: true)
  set text(size: 15pt)
  it
  v(0.6em)
}
#show heading.where(level: 2): set text(size: 12pt)
#show link: set text(fill: rgb("#1d4ed8"))
#show raw: set text(font: "DejaVu Sans Mono", size: 8.5pt)
// a `> quote` is a pull quote, as in the app's story
#show quote.where(block: true): it => block(
  inset: (left: 11pt, y: 3pt), stroke: (left: 2.5pt + rgb("#1d4ed8")),
  text(font: sans, size: 12pt, it.body),
)
#show outline.entry.where(level: 1): set text(font: sans)

// slides: the same content on 16:9 pages, at a size read from a distance
#set page(
  paper: "presentation-16-9",
  margin: (x: 1.7cm, top: 1.3cm, bottom: 1.4cm),
  header: none,
  footer: context {
    set text(font: sans, size: 9pt, fill: muted)
    doc.title
    h(1fr)
    counter(page).display("1 / 1", both: true)
  },
) if slides
#set text(font: sans, size: 17pt) if slides
#set par(justify: false, leading: 0.7em) if slides
#set heading(numbering: none) if slides
// every part and section starts a slide (the first after the title slide)
#show heading: it => if slides {
  pagebreak(weak: true)
  set text(size: if it.level == 1 { 28pt } else { 22pt })
  block(below: 0.8em, it.body)
} else { it }

// ---- inline nodes: a string is text, else {t, c, href?, alt?} ----
#let inl(n) = {
  if type(n) == str { return n }
  let c = n.at("c", default: ()).map(inl).join()
  let t = n.t
  if t == "b" { strong(c) }
  else if t == "i" { emph(c) }
  else if t == "del" { strike(c) }
  else if t == "sup" { super(c) }
  else if t == "sub" { sub(c) }
  else if t == "br" { linebreak() }
  else if t == "code" { raw(n.c.filter(x => type(x) == str).join(default: "")) }
  else if t == "img" { emph(n.at("alt", default: "")) }
  else if t == "a" {
    let href = n.at("href", default: "")
    if href.starts-with("#fig-") or href.starts-with("#tbl-") {
      // only to a figure or table this document has (an unrun one has none)
      context if query(label(href.slice(1))).len() > 0 { link(label(href.slice(1)), c) } else { c }
    } else if href.starts-with("#") { c }
    else { link(href, c) }
  } else { c }
}

// ---- block nodes ----
#let cells(row) = row.c.filter(x => type(x) == dictionary)
#let blk(n) = {
  if type(n) == str { return if n.trim() == "" { none } else { par(n) } }
  let t = n.t
  if t == "p" { par(n.c.map(inl).join()) }
  else if t == "h" { block(above: 1em, below: 0.6em, text(font: sans, weight: "semibold", n.c.map(inl).join())) }
  else if t == "ul" { list(..n.c.filter(x => type(x) == dictionary).map(li => li.c.map(inl).join())) }
  else if t == "ol" { enum(..n.c.filter(x => type(x) == dictionary).map(li => li.c.map(inl).join())) }
  else if t == "blockquote" { quote(block: true, n.c.map(inl).join()) }
  else if t == "pre" {
    let code = n.c.map(x => if type(x) == str { x } else { x.c.filter(y => type(y) == str).join(default: "") }).join(default: "")
    // ```{=typst}: the report's own Typst markup, as written (#1479 P3)
    if n.at("raw", default: none) == "typst" { return eval(code, mode: "markup") }
    block(fill: luma(246), inset: 8pt, radius: 3pt, width: 100%, raw(code, block: true))
  }
  else if t == "hr" { line(length: 100%, stroke: 0.5pt + rule) }
  else if t == "table" {
    let rows = ()
    for part in n.c { if type(part) == dictionary { for r in part.c { if type(r) == dictionary and r.t == "tr" { rows.push(r) } } } }
    let ncol = if rows.len() > 0 { cells(rows.at(0)).len() } else { 1 }
    table(
      columns: ncol, stroke: none, inset: (x: 5pt, y: 3pt),
      ..rows.enumerate().map(((i, r)) => cells(r).map(cl => {
        let a = cl.at("align", default: "left")
        let al = if a == "right" { right } else if a == "center" { center } else { left }
        table.cell(align: al, if cl.t == "th" { strong(cl.c.map(inl).join()) } else { cl.c.map(inl).join() })
      })).flatten()
    )
  }
  else { n.c.map(inl).join() }
}

// ---- the title block (on slides: the title slide) ----
#if slides {
  set par(justify: false)
  v(1fr)
  text(size: 36pt, weight: "semibold", doc.title)
  if doc.description != none {
    v(0.4em)
    text(size: 18pt, fill: muted, doc.description)
  }
  let by = (doc.author, doc.date).filter(x => x != none)
  if by.len() > 0 {
    v(0.8em)
    text(size: 14pt, weight: "semibold", by.join(" · "))
  }
  if doc.abstract.len() > 0 {
    v(0.8em)
    block(width: 80%, inset: (left: 12pt, y: 3pt), stroke: (left: 2.5pt + rule), {
      set text(size: 14pt)
      for p in doc.abstract { par(p) }
    })
  }
  v(1fr)
} else { block(below: 1.6em, {
  set par(justify: false)
  text(font: sans, size: 22pt, weight: "semibold", doc.title)
  if doc.description != none {
    v(0.2em)
    text(font: sans, size: 12pt, fill: muted, doc.description)
  }
  let by = (doc.author, doc.date).filter(x => x != none)
  if by.len() > 0 {
    v(0.4em)
    text(font: sans, size: 9.5pt, weight: "semibold", by.join(" · "))
  }
  if doc.abstract.len() > 0 {
    v(0.6em)
    block(inset: (left: 10pt, y: 2pt), stroke: (left: 2pt + rule), {
      set text(size: 9.5pt)
      for p in doc.abstract { par(p) }
    })
  }
}) }

#if doc.parts >= 2 and not slides {
  outline(title: text(font: sans, size: 10pt, "Contents"), depth: 2, indent: auto)
  v(1em)
}

// ---- the blocks ----
// #1468 R5: an appendix part (and the sections in it) has no number
#let in-appendix = false
// #1507: where each block ends (and a table starts): the layout report
// (inside the block: a mark between two blocks travels with the next one)
#let box-mark(i, at) = [#metadata((i: i, at: at)) <rp-box>]
#for (i, b) in doc.blocks.enumerate() {
  // a mark after each heading: where it landed, for the Reports page's
  // scroll sync (#1479 P5)
  if b.t == "part" {
    in-appendix = b.at("appendix", default: false)
    set heading(numbering: none) if in-appendix
    heading(level: 1, b.text); [#metadata(b.text) <rp-mark>]; box-mark(i, "end")
  }
  else if b.t == "section" {
    set heading(numbering: none) if in-appendix
    heading(level: 2, b.text); [#metadata(b.text) <rp-mark>]; box-mark(i, "end")
  }
  else if b.t == "callout" {
    // #1468 R5: a tinted box with a bar on the left, as in the app
    let col = if b.kind == "warning" { rgb("#b45309") } else if b.kind == "success" { rgb("#15803d") } else { rgb("#1d4ed8") }
    block(width: 100%, above: 0.9em, below: 0.9em, inset: (left: 10pt, right: 9pt, y: 7pt), fill: col.lighten(93%), stroke: (left: 2.5pt + col), {
      if b.title != none { block(below: 0.45em, text(font: sans, weight: "semibold", fill: col.darken(25%), b.title)) }
      for n in b.c { blk(n) }
      box-mark(i, "end")
    })
  }
  else if b.t == "prose" {
    let body = {
      if b.title != none { block(below: 0.5em, text(font: sans, weight: "semibold", b.title)) }
      for n in b.c { blk(n) }
    }
    // raw Typst may break the page, which no container allows: its mark
    // follows it (and may travel with the next block)
    if b.c.any(n => type(n) == dictionary and n.at("raw", default: none) != none) {
      body; box-mark(i, "end")
    } else {
      block(width: 100%, above: 1.05em, below: 1.05em, { body; box-mark(i, "end") })
    }
  }
  else if b.t == "note" {
    block({ text(size: 8.5pt, fill: muted, style: "italic", b.text); box-mark(i, "end") })
  }
  else if b.t == "figure" {
    let body = block(width: 100%, breakable: false, above: 1em, below: 1.2em, {
      // on a slide the chart fits what is left of it
      if slides { image(b.src, width: 100%, height: 10.5cm, fit: "contain") } else { image(b.src, width: 100%) }
      if b.caption.len() > 0 {
        v(-0.3em)
        set text(font: sans, size: if slides { 12pt } else { 8.5pt }, fill: muted)
        set par(justify: false)
        for n in b.caption {
          if type(n) == dictionary and n.t == "p" { n.c.map(inl).join() } else { blk(n) }
        }
      }
      box-mark(i, "end")
    })
    if b.name != none { [#body#label(b.name)] } else { body }
  }
  else if b.t == "kpis" {
    block(above: 0.8em, below: 1em, { grid(
      columns: (1fr,) * calc.min(3, b.items.len()) + ((1fr,) * (3 - calc.min(3, b.items.len()))),
      gutter: 8pt,
      ..b.items.map(k => {
        let body = block(width: 100%, stroke: 0.5pt + rule, radius: 4pt, clip: true, image(k.src, width: 100%))
        if k.name != none { [#body#label(k.name)] } else { body }
      })
    ); box-mark(i, "end") })
  }
  else if b.t == "table" {
    let ncol = b.heads.len()
    let al = b.numeric.map(x => if x { right } else { left })
    let t = table(
      columns: ncol, align: al, stroke: none, inset: (x: 5pt, y: 3.2pt),
      table.header(..b.heads.map(h => text(font: sans, size: if slides { 12pt } else { 8pt }, weight: "semibold", fill: muted, h))),
      table.hline(stroke: 0.6pt + rule),
      ..b.rows.flatten().map(c => text(size: if slides { 14pt } else { 9pt }, c)),
      ..if b.totals != none {
        (table.hline(stroke: 0.6pt + rule),) + b.totals.map(c => text(size: if slides { 14pt } else { 9pt }, weight: "bold", c))
      } else { () },
    )
    let body = block(width: 100%, above: 0.8em, below: 1.2em, { box-mark(i, "start"); t; box-mark(i, "end") })
    if b.name != none { [#body#label(b.name)] } else { body }
  }
}
