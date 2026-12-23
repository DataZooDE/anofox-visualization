// A report as a paginated document (#1468 R3), or as slides (#1479 P4). Everything comes from
// /doc.json (src/report_pdf.rs, Doc::json) as data: text is never read as
// markup. Charts are /fig-N.svg.

#let doc = json("/doc.json")
// #1525: a template set in Arial or Helvetica is drawn in Liberation Sans
// (Arial's metrics); another font is used when the report's fonts/ folder
// brings it, else Hanken Grotesk
#let tpl-font(role) = {
  let d = doc.at("design", default: none)
  if not doc.at("slides", default: false) or d == none { return none }
  let name = d.at("fonts", default: (:)).at(role, default: "")
  let f = lower(name)
  if f in ("arial", "helvetica", "helvetica neue", "liberation sans", "arimo") { "Liberation Sans" }
  else if name != "" and not name.starts-with("+") { name } else { none }
}
#let sans = if tpl-font("minor") != none { (tpl-font("minor"), "Hanken Grotesk") } else { "Hanken Grotesk" }
#let sans-head = if tpl-font("major") != none { (tpl-font("major"), "Hanken Grotesk") } else { sans }
#let muted = luma(90)
#let rule = luma(200)
// #1479 P4: slides — 16:9, a title slide, a slide per part and section
#let slides = doc.at("slides", default: false)
// #1525: slides in a company template's look (/doc.json's design, from its
// reference-doc): its size, content area, layouts and placeholders
#let design = doc.at("design", default: none)
#let tpl = slides and design != none
#let dsg(k, d) = if tpl { design.at(k, default: d) } else { d }
#let frame = dsg("frame", (x: 0.6, top: 1.0, w: 12.1, bottom: 7.0))
#let (dw, dh) = (dsg("w", 13.333), dsg("h", 7.5))
#let theme = dsg("theme", (:))
#let hex(c, d) = if c == none { d } else { rgb("#" + c) }
#let ink-tpl = hex(theme.at("dk1", default: none), black)
#let accent-tpl = hex(theme.at("accent1", default: none), rgb("#1d4ed8"))
#let head-tpl = hex(theme.at("dk2", default: none), ink-tpl)
#let muted-tpl = hex(dsg("look", (:)).at("muted", default: none), luma(90))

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
#show heading: it => if tpl {
  // the title is drawn in the layout's title placeholder (tpl-front)
  none
} else if slides {
  pagebreak(weak: true)
  set text(size: if it.level == 1 { 28pt } else { 22pt })
  block(below: 0.8em, it.body)
} else { it }

// ---- #1525: the template's look, per slide ----
#let lay(name) = {
  let ls = dsg("layouts", (:))
  let empty = (bg: none, items: (), ph: (pic: ()))
  if name != none and name in ls { ls.at(name) } else { ls.at(dsg("content", ""), default: empty) }
}
// a picture cropped as PowerPoint crops it (l, t, r, b: fractions)
#let crop-img(src, w, h, crop) = {
  let (l, t, r, b) = crop
  let (fw, fh) = (w / calc.max(0.01, 1 - l - r), h / calc.max(0.01, 1 - t - b))
  box(width: w * 1in, height: h * 1in, clip: true,
    place(top + left, dx: -l * fw * 1in, dy: -t * fh * 1in, image(src, width: fw * 1in, height: fh * 1in, fit: "stretch")))
}
#let at-in(it, body) = place(top + left, dx: it.x * 1in, dy: it.y * 1in, body)
#let cover(src, w, h) = box(width: w * 1in, height: h * 1in, clip: true, image(src, width: 100%, height: 100%, fit: "cover"))
// #1522: cover w × h keeping the part `pos` names (picture-position=: left,
// right, top, bottom, center), as PowerPoint crops it; in context
#let cover-at(src, w, h, pos) = {
  let pos = if pos == none { "" } else { lower(pos) }
  let px = if "left" in pos { 0 } else if "right" in pos { 1 } else { 0.5 }
  let py = if "top" in pos { 0 } else if "bottom" in pos { 1 } else { 0.5 }
  let m = measure(image(src, width: 1in))
  let (ia, ta) = (m.width / m.height, w / h)
  if calc.abs(ia - ta) < 0.001 { cover(src, w, h) }
  else if ia > ta { let cut = 1 - ta / ia; crop-img(src, w, h, (cut * px, 0, cut * (1 - px), 0)) }
  else { let cut = 1 - ia / ta; crop-img(src, w, h, (0, cut * py, 0, cut * (1 - py))) }
}
// #1529: the largest share of its size, from 100 % down to 60 %, at which
// `render(share)` fits w × h — (share, cut); in context
#let fit-share(render, w, h, min: 0.6) = {
  for k in range(0, 9) {
    let f = 1 - k * 0.05
    if f < min - 0.001 { break }
    if measure(block(width: w, render(f))).height <= h + 0.5pt { return (f, false) }
  }
  (calc.max(min, 0.6), true)
}
// where text was made smaller to fit (for the layout report)
#let fit-mark(what, f, cut) = if f < 1 or cut { [#metadata((what: what, share: f, cut: cut)) <rp-fit>] }
#let ph-text(p, body, what: "text") = {
  let render(f) = {
    // PowerPoint's single line spacing, at the placeholder's own size
    set text(font: if p.at("major", default: true) { sans-head } else { sans }, size: p.size * f * 1pt, weight: if p.bold { "bold" } else { "regular" }, style: if p.at("italic", default: false) { "italic" } else { "normal" }, fill: hex(p.color, ink-tpl), hyphenate: false)
    set par(leading: 0.45em, justify: false)
    body
  }
  let (f, cut) = fit-share(render, p.w * 1in, p.h * 1in)
  let h = p.at("align", default: "l")
  let ha = if h == "ctr" { center } else if h == "r" { right } else { left }
  at-in(p, box(width: p.w * 1in, height: p.h * 1in,
    align(ha + if p.anchor == "ctr" { horizon } else if p.anchor == "b" { bottom } else { top }, render(f))))
  fit-mark(what, f, cut)
}
// the slide this page shows: its <rp-slide> mark (the last at or before the
// page), whether the page continues it, and its number among the slides on
// its layout
#let slide-now() = {
  let p = here().page()
  let ms = query(<rp-slide>).filter(m => m.location().page() <= p)
  if ms.len() == 0 { return none }
  let m = ms.last()
  let n = query(<rp-slide>).filter(x => x.value.layout == m.value.layout and x.location().page() <= m.location().page()).len()
  (v: m.value, cont: m.location().page() < p, n: n)
}
#let tpl-back() = {
  let s = slide-now()
  if s == none { return }
  let l = lay(s.v.layout)
  if l.bg != none { place(rect(width: 100%, height: 100%, fill: hex(l.bg, white))) }
  for it in l.items {
    if it.t == "rect" { at-in(it, rect(width: it.w * 1in, height: it.h * 1in, fill: hex(it.fill, white), radius: if it.round { calc.min(it.w, it.h) * 0.15in } else { 0pt })) }
    else if it.t == "text" {
      // a layout's own text (a claim, a footer line)
      at-in(it, box(width: it.w * 1in, {
        set text(font: if it.major { sans-head } else { sans }, size: it.size * 1pt, weight: if it.bold { "bold" } else { "regular" }, style: if it.italic { "italic" } else { "normal" }, fill: hex(it.color, ink-tpl), hyphenate: false)
        set par(leading: 0.4em, justify: false, spacing: 0.4em)
        for l in it.lines { par(l) }
      }))
    }
    else { at-in(it, crop-img(it.src, it.w, it.h, it.crop)) }
  }
  if s.cont { return }
  let pos = s.v.at("position", default: none)
  if s.v.background != none { place(cover-at(s.v.background, dw, dh, pos)) }
  let pics = l.ph.at("pic", default: ())
  if s.v.picture != none and pics.len() > 0 { let p = pics.at(0); at-in(p, cover-at(s.v.picture, p.w, p.h, pos)) }
}
#let tpl-front() = {
  let s = slide-now()
  if s == none { return }
  let ph = lay(s.v.layout).ph
  if "title" in ph { ph-text(ph.title, if s.cont { s.v.title + " (cont.)" } else { s.v.title }, what: "the title") }
  if s.cont { return }
  let sub = s.v.subtitle
  if sub != none {
    if "subtitle" in ph { ph-text(ph.subtitle, sub, what: "the subtitle") } else if "body" in ph { ph-text(ph.body, sub, what: "the subtitle") }
  }
  if "number" in ph and s.v.kind == "slide" { ph-text(ph.number, (if s.n < 10 { "0" } else { "" }) + str(s.n)) }
  if "date" in ph and s.v.date != none { ph-text(ph.date, s.v.date) }
  if "slidenum" in ph { ph-text(ph.slidenum, str(here().page())) }
}
#set page(
  width: dw * 1in, height: dh * 1in,
  margin: (left: frame.x * 1in, right: (dw - frame.x - frame.w) * 1in, top: frame.top * 1in, bottom: (dh - frame.bottom) * 1in),
  fill: white, header: none, footer: none,
  background: context tpl-back(), foreground: context tpl-front(),
) if tpl
// the template's body text size (its content layout's text placeholder)
#let text-pt = dsg("text_size", none)
#set text(font: sans, size: if text-pt == none { 16pt } else { text-pt * 1pt }, fill: ink-tpl, hyphenate: false) if tpl
// and its line spacing (percent of single)
#let line-pct = dsg("line_spacing", none)
#set par(leading: 0.65em + (line-pct - 100) / 100 * 1.2em) if tpl and line-pct != none and line-pct > 100
// a template card's text size: the body size, or its own `size=` (#1549)
#let card-pt(s) = if s.at("size", default: none) != none { s.size } else if text-pt == none { 16 } else { text-pt }
// text on a template's slide shrinks to fit, but not below 14 pt (#1549)
#let floor-share(pt) = if tpl and pt > 14 { 14 / pt } else if tpl { 1 } else { 0.6 }
// paragraphs further apart than lines
#let tpl-leading = if tpl and line-pct != none and line-pct > 100 { 0.65em + (line-pct - 100) / 100 * 1.2em } else { 0.65em }
#set par(spacing: tpl-leading + 0.5em) if tpl
// a chart or picture fits what is left of the slide
#let fig-h = if tpl { (frame.bottom - frame.top) * 0.85in } else { 10.5cm }
// a slide on its layout: the mark the page's background and foreground
// read, the title and subtitle in the flow when the layout has no place
// for them, a picture without a picture placeholder in the flow
#let tpl-slide(b) = {
  let sl = b.at("slide", default: none)
  let get(k) = if sl == none { none } else { sl.at(k, default: none) }
  let name = if get("layout") != none and get("layout") in dsg("layouts", (:)) { get("layout") } else { dsg("content", "") }
  [#metadata((kind: "slide", layout: name, title: b.text, subtitle: get("subtitle"), picture: get("picture"), background: get("background"), position: get("position"), date: none)) <rp-slide>]
  let ph = lay(name).ph
  // the blocks start at the layout's content placeholder (when the
  // subtitle doesn't take it)
  if "body" in ph and (get("subtitle") == none or "subtitle" in ph) { v(calc.max(0in, (ph.body.y - frame.top) * 1in)) }
  if not ("title" in ph) { block(below: 0.6em, text(font: sans, size: 24pt, weight: "bold", b.text)) }
  if get("subtitle") != none and not ("subtitle" in ph or "body" in ph) { par(get("subtitle")) }
  if get("picture") != none and ph.at("pic", default: ()).len() == 0 { image(get("picture"), width: 100%, height: fig-h, fit: "contain") }
}

// ---- inline nodes: a string is text, else {t, c, href?, alt?} ----
#let inl(n) = {
  if type(n) == str { return n }
  let c = n.at("c", default: ()).map(inl).join()
  let t = n.t
  // #1551: a formula as Typst math when it converted, else its text
  if t == "math" and n.at("typ", default: none) != none {
    let display = n.at("display", default: false)
    let eq = math.equation(block: display, eval(n.typ, mode: "math"))
    return if display { text(size: 1.25em, eq) } else { eq }
  }
  if t == "b" { strong(c) }
  else if t == "i" { emph(c) }
  else if t == "del" { strike(c) }
  else if t == "sup" { super(c) }
  else if t == "sub" { sub(c) }
  else if t == "br" { linebreak() }
  else if t == "code" { raw(n.c.filter(x => type(x) == str).join(default: "")) }
  else if t == "img" {
    // #1522: a picture from the report's assets/ (as a file), else its alt
    // text; a block, so its 100 % is the column's width
    let src = n.at("src", default: none)
    // (on a slide: as wide as its container — a column's in `.columns` —
    // at most the figure height, never a box taller than the picture)
    if src != none and src.starts-with("/img-") {
      if slides { layout(size => {
        let a = measure(image(src, width: size.width))
        align(center, image(src, height: calc.min(a.height, fig-h)))
      }) } else { block(width: 100%, align(center, image(src, width: 100%))) }
    } else { emph(n.at("alt", default: "")) }
  }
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
// a list's items that each start in bold: (the bold node, the rest), else none
#let numbered-items(n) = {
  let items = n.c.filter(x => type(x) == dictionary)
  let out = ()
  for li in items {
    let c = li.c.filter(x => not (type(x) == str and x.trim() == ""))
    if c.len() == 0 or type(c.at(0)) != dictionary or c.at(0).t != "b" { return none }
    let rest = c.slice(1)
    if rest.any(x => type(x) == dictionary and x.t in ("ul", "ol")) { return none }
    while rest.len() > 0 and type(rest.at(0)) == dictionary and rest.at(0).t == "br" { rest = rest.slice(1) }
    if rest.len() > 0 and type(rest.at(0)) == str { rest.at(0) = rest.at(0).trim(at: start) }
    out.push((c.at(0), rest))
  }
  if out.len() == 0 { none } else { out }
}
#let cells(row) = row.c.filter(x => type(x) == dictionary)
#let blk(n) = {
  if type(n) == str { return if n.trim() == "" { none } else { par(n) } }
  let t = n.t
  // a list item: its text, and the lists in it (#1597)
  let item(li) = li.c.map(x => if type(x) == dictionary and x.t in ("ul", "ol") { blk(x) } else { inl(x) }).join()
  if t == "p" and n.c.filter(x => not (type(x) == str and x.trim() == "")).len() > 0 and n.c.all(x => (type(x) == str and x.trim() == "") or (type(x) == dictionary and x.t == "img" and x.at("src", default: "").starts-with("/img-"))) {
    // #1522: a paragraph of pictures: side by side, one height, centred
    // (on a page: each as wide as the column)
    let srcs = n.c.filter(x => type(x) == dictionary).map(x => x.src)
    // (the width is the container's: a column's in `.columns`, else the slide's)
    if not slides { for s in srcs { block(width: 100%, image(s, width: 100%)) } } else { layout(size => {
      let gap = 0.2in
      let avail = size.width
      let aspects = srcs.map(s => measure(image(s, height: 1in)).width / 1in)
      let hh = calc.min(fig-h, (avail - gap * (srcs.len() - 1)) / aspects.sum())
      align(center, stack(dir: ltr, spacing: gap, ..srcs.map(s => image(s, height: hh))))
    }) }
  }
  // on a template's slide, a paragraph all in italics is a tagline: grey
  else if t == "p" and tpl and n.c.filter(x => not (type(x) == str and x.trim() == "")).len() > 0 and n.c.all(x => (type(x) == str and x.trim() == "") or (type(x) == dictionary and x.t == "i")) { par(text(fill: muted-tpl, n.c.map(inl).join())) }
  // a paragraph with a formula set apart: no par (it would drop the block)
  else if t == "p" and n.c.any(x => type(x) == dictionary and x.t == "math" and x.at("display", default: false)) { n.c.map(inl).join() }
  else if t == "p" { par(n.c.map(inl).join()) }
  // #1551: a formula on its own (display math)
  else if t == "math" { inl(n) }
  // on a template's slide: ### a block heading in its title font, #### a label
  else if t == "h" and tpl and n.at("level", default: 2) == 3 { block(above: 1.1em, below: 0.55em, { set par(leading: 0.4em); text(font: sans-head, weight: "bold", size: 1.4em, fill: head-tpl, hyphenate: false, n.c.map(inl).join()) }) }
  else if t == "h" and tpl and n.at("level", default: 2) >= 4 { block(above: 1.2em, below: 0.45em, text(font: sans-head, weight: "bold", size: 0.8em, fill: accent-tpl, tracking: 0.03em, upper(n.c.map(inl).join()))) }
  else if t == "h" { block(above: 1em, below: 0.6em, text(font: sans, weight: "semibold", n.c.map(inl).join())) }
  else if t == "ul" { list(..n.c.filter(x => type(x) == dictionary).map(item)) }
  else if t == "columns" {
    // #1516 S4: side by side, at their widths (the rest shared)
    let given = n.cols.map(c => if c.w == none { 0 } else { c.w }).sum()
    let open = n.cols.filter(c => c.w == none).len()
    let rest = if open > 0 { calc.max(0.05, 1 - given) / open } else { 0 }
    grid(columns: n.cols.map(c => (if c.w == none { rest } else { c.w }) * 10fr), column-gutter: 0.3in,
      ..n.cols.map(c => block(width: 100%, c.c.map(blk).join())))
  }
  else if t == "ol" and slides and numbered-items(n) != none {
    // #1523: on a slide, items that start in bold are big numbers with a
    // title line and a line below it (an agenda)
    grid(columns: (0.7in, 1fr), row-gutter: 0.22in, column-gutter: 0.05in, align: left + horizon,
      ..numbered-items(n).enumerate().map(((i, it)) => (
        text(size: 30pt, weight: "bold", str(i + 1)),
        { text(size: 12pt, weight: "bold", hyphenate: false, it.at(0).c.map(inl).join())
          if it.at(1).len() > 0 { linebreak(); text(size: 12pt, hyphenate: false, it.at(1).map(inl).join()) } },
      )).flatten())
  }
  else if t == "ol" { enum(..n.c.filter(x => type(x) == dictionary).map(item)) }
  else if t == "blockquote" { quote(block: true, n.c.map(inl).join()) }
  else if t == "pre" {
    let code = n.c.map(x => if type(x) == str { x } else { x.c.filter(y => type(y) == str).join(default: "") }).join(default: "")
    // ```{=typst}: the report's own Typst markup, as written (#1479 P3)
    if n.at("raw", default: none) == "typst" { return eval(code, mode: "markup") }
    // ```{=shapes} (#1516): a slide's boxes and arrows, drawn by shapes() below
    if n.at("raw", default: none) == "shapes" { return none }
    block(fill: luma(246), inset: 8pt, radius: 3pt, width: 100%, raw(code, block: true))
  }
  else if t == "hr" { line(length: 100%, stroke: 0.5pt + rule) }
  else if t == "table" {
    // rows directly under the table, or under a head and a body
    let rows = ()
    for part in n.c { if type(part) == dictionary {
      if part.t == "tr" { rows.push(part) }
      else { for r in part.c { if type(r) == dictionary and r.t == "tr" { rows.push(r) } } }
    } }
    let ncol = if rows.len() > 0 { cells(rows.at(0)).len() } else { 1 }
    // on a template's slide: full width, columns as wide as their text
    // needs, the header row in the accent colour, rows banded in its tint
    let plain(x) = if type(x) == str { x } else if type(x) == dictionary { x.at("c", default: ()).map(plain).join(default: "") } else { "" }
    let widths = range(ncol).map(k => {
      let longest = calc.max(0, ..rows.map(r => { let c = cells(r); if k < c.len() { plain(c.at(k)).len() } else { 0 } }))
      calc.min(calc.max(longest, 8), 45) * 1fr
    })
    set text(hyphenate: false) if tpl
    table(
      columns: if tpl { widths } else { ncol }, stroke: none, inset: if tpl { (x: 9pt, y: 6pt) } else { (x: 5pt, y: 3pt) },
      fill: (_, y) => if tpl and y == 0 { accent-tpl } else if tpl and calc.even(y) { accent-tpl.lighten(92%) } else { none },
      align: horizon,
      ..rows.enumerate().map(((i, r)) => cells(r).map(cl => {
        let a = cl.at("align", default: "left")
        let al = if a == "right" { right } else if a == "center" { center } else { left }
        let body = cl.c.map(inl).join()
        if tpl and cl.t == "th" { table.cell(align: al + horizon, text(fill: white, weight: "bold", body)) }
        else if tpl { table.cell(align: al + horizon, body) }
        else { table.cell(align: al, if cl.t == "th" { strong(body) } else { body }) }
      })).flatten()
    )
  }
  else { n.c.map(inl).join() }
}

// ---- boxes and arrows (#1516): ```{=shapes}, places as fractions of the page ----
#let look = if tpl { design.at("look", default: (:)) } else { doc.at("look", default: (:)) }
// a theme name (the report's look, else a plain default) or RRGGBB
#let theme-default = (accent: "1D4ED8", ink: "1F2937", muted: "6B7280", card: "F3F4F6", bg: "FFFFFF", line: "D1D5DB", heading: "111827", success: "15803D", warning: "B45309")
#let shape-colour(c, dflt) = {
  if c == none { return dflt }
  if c == "none" { return none }
  if c in theme-default {
    let l = look.at(c, default: "")
    return rgb("#" + if l == none or l == "" { theme-default.at(c) } else { l })
  }
  if c.match(regex("^[0-9A-Fa-f]{6}$")) != none { return rgb("#" + c) }
  dflt
}
// #1523: a box's icon (Material Symbols) at `size`, in its colour (default
// the accent): the outline as a curve; without its steps (the browser
// build has no icons) a faint ring stands in
#let has-icon(s) = s.at("icon", default: none) != none
#let draw-icon(s, size, dflt) = {
  let fill = shape-colour(s.at("icon_color", default: none), dflt)
  let segs = s.at("icon_segs", default: none)
  if segs == none { return circle(radius: size / 2.6, stroke: 0.75pt + fill.transparentize(55%)) }
  let k = size / 960
  let pt(a, b) = (a * k, b * k)
  box(width: size, height: size, curve(fill: fill, stroke: none, ..segs.map(g => {
    if g.at(0) == "M" { curve.move(pt(g.at(1), g.at(2))) }
    else if g.at(0) == "L" { curve.line(pt(g.at(1), g.at(2))) }
    else if g.at(0) == "Q" { curve.quad(pt(g.at(1), g.at(2)), pt(g.at(3), g.at(4))) }
    else { curve.close() }
  })))
}
// #1523: a card — the round box, its number in a badge, its title (a first
// heading) over a rule, its text, its picture at the foot; as PowerPoint
// draws it (report_pptx's card)
// on a template's slide: a tinted panel with an accent bar on top, the
// number large in the accent colour, the title in the title font over a
// short accent rule, the text in the text font
// where a template card's text starts (below its number, title and rule)
// and the nodes it holds
#let card-tpl-text(s, iw) = {
  let yy = 0.2in + 0.05in
  if s.at("number", default: none) != none or has-icon(s) { yy += 0.55in }
  let nodes = s.c
  if nodes.len() > 0 and type(nodes.at(0)) == dictionary and nodes.at(0).t == "h" {
    let t = block(width: iw, { set par(leading: 0.4em); text(font: sans-head, size: card-pt(s) * 1.2 * 1pt, weight: "bold", hyphenate: false, nodes.at(0).c.map(inl).join()) })
    yy += measure(t).height + 0.1in + 0.16in
    nodes = nodes.slice(1)
  }
  (yy, nodes)
}
#let card-tpl-render(s, nodes, ink, f) = {
  set text(size: card-pt(s) * f * 1pt, fill: ink, hyphenate: false)
  set par(justify: false, spacing: tpl-leading + 0.45em)
  set align(left)
  nodes.map(blk).join()
}
// the share of its text size a template card needs to fit (in context);
// never below the slide's floor of 14 pt (#1549)
#let card-tpl-share(s, w, h, text-y: none) = {
  let iw = w - 0.4in
  let (yy, nodes) = card-tpl-text(s, iw)
  if text-y != none { yy = text-y }
  if nodes.len() == 0 { return 1 }
  fit-share(f => card-tpl-render(s, nodes, black, f), iw, calc.max(0.2in, h - 0.2in - yy), min: floor-share(card-pt(s))).at(0)
}
// how tall a template card is with its text at full size (in context, #1548)
#let card-tpl-need(s, w, text-y: none) = {
  let iw = w - 0.4in
  let (yy, nodes) = card-tpl-text(s, iw)
  if text-y != none { yy = calc.max(yy, text-y) }
  if nodes.len() == 0 { return yy + 0.1in }
  yy + measure(block(width: iw, card-tpl-render(s, nodes, black, 1))).height + 0.25in
}
#let draw-card-tpl(s, w, h, ink, share: none, text-y: none) = box(width: w, height: h, {
  let accent = accent-tpl
  let fill = if s.fill == none { accent.lighten(90%) } else { shape-colour(s.fill, accent.lighten(90%)) }
  place(rect(width: w, height: h, fill: fill))
  place(rect(width: w, height: 0.05in, fill: accent))
  let pad = 0.2in
  let iw = w - 2 * pad
  let yy = pad + 0.05in
  let numbered = s.at("number", default: none) != none
  if numbered {
    place(top + left, dx: pad, dy: yy, text(font: sans-head, size: 26pt, weight: "bold", fill: accent, s.number))
  }
  // #1523: an icon in the number's row, after the number
  if has-icon(s) { place(top + left, dx: pad + if numbered { 0.75in } else { 0in }, dy: yy, draw-icon(s, 0.45in, accent)) }
  if numbered or has-icon(s) { yy += 0.55in }
  let nodes = s.c
  if nodes.len() > 0 and type(nodes.at(0)) == dictionary and nodes.at(0).t == "h" {
    let title = nodes.at(0).c.map(inl).join()
    nodes = nodes.slice(1)
    let t = block(width: iw, { set par(leading: 0.4em); text(font: sans-head, size: card-pt(s) * 1.2 * 1pt, weight: "bold", fill: shape-colour(s.at("title_color", default: none), ink), hyphenate: false, title) })
    place(top + left, dx: pad, dy: yy, t)
    yy += measure(t).height + 0.1in
    place(top + left, dx: pad, dy: yy, rect(width: 0.45in, height: 0.035in, fill: accent))
    yy += 0.16in
  }
  // a row of cards starts its texts at one height
  if text-y != none { yy = calc.max(yy, text-y) }
  if nodes.len() > 0 {
    let room = calc.max(0.2in, h - pad - yy)
    let render(f) = card-tpl-render(s, nodes, ink, f)
    // a row of cards shares one text size (`share`, the smallest any needs)
    let (f, cut) = if share != none { (share, false) } else { fit-share(render, iw, room, min: floor-share(card-pt(s))) }
    // (clipped a little above its first line: accents reach over it)
    place(top + left, dx: pad, dy: yy - 4pt, box(width: iw, height: room + 4pt, clip: true, inset: (top: 4pt), render(f)))
    fit-mark("card #" + s.id + "'s text", f, cut)
  }
})
// a built-in card's text: on a slide at the 14 pt floor (#1549, #1568)
#let card-body-pt = if slides { 14pt } else { 10pt }
// how tall a built-in card is with its text at full size (in context,
// #1568): badge row, title and rule, text, picture, as draw-card lays them
#let card-need(s, w) = {
  let pad = 0.17in
  let iw = w - 2 * pad
  let yy = pad
  if s.at("number", default: none) != none or has-icon(s) { yy += 0.52in }
  let nodes = s.c
  if nodes.len() > 0 and type(nodes.at(0)) == dictionary and nodes.at(0).t == "h" {
    yy += 0.52in
    nodes = nodes.slice(1)
  }
  if nodes.len() > 0 {
    yy += measure(block(width: iw, {
      set text(size: if s.size == none { card-body-pt } else { s.size * 1pt }, hyphenate: false)
      set par(justify: false, leading: 0.5em, spacing: 0.7em)
      nodes.map(blk).join()
    })).height + 0.1in
  }
  let pic = s.at("picture", default: none)
  if pic != none and pic.starts-with("/img-") { yy += calc.min(measure(image(pic, width: iw)).height, 2.2in) + 0.08in }
  yy + pad
}
#let draw-card(s, w, h, fill, stroke, ink) = box(width: w, height: h, {
  place(rect(width: w, height: h, fill: fill, stroke: stroke, radius: if s.kind == "rect" { 0pt } else { 0.06 * calc.min(w, h) }))
  let pad = 0.17in
  let iw = w - 2 * pad
  let yy = pad
  let numbered = s.at("number", default: none) != none
  if numbered {
    place(top + left, dx: pad, dy: yy, circle(width: 0.42in, fill: ink,
      align(center + horizon, text(size: 13pt, weight: "bold", fill: shape-colour("bg", white), s.number))))
  }
  // #1523: an icon in the badge's row, after the badge
  if has-icon(s) { place(top + left, dx: pad + if numbered { 0.52in } else { 0in }, dy: yy, draw-icon(s, 0.42in, shape-colour("accent", blue))) }
  if numbered or has-icon(s) { yy += 0.52in }
  let nodes = s.c
  let title = none
  if nodes.len() > 0 and type(nodes.at(0)) == dictionary and nodes.at(0).t == "h" {
    title = nodes.at(0).c.map(inl).join()
    nodes = nodes.slice(1)
  }
  if title != none {
    // #1529: a long title shrinks to its line
    let render(f) = text(size: 14pt * f, weight: "bold", fill: shape-colour(s.at("title_color", default: none), ink), hyphenate: false, title)
    let (f, cut) = fit-share(render, iw, 0.36in)
    place(top + left, dx: pad, dy: yy, box(width: iw, height: 0.36in, align(left + horizon, render(f))))
    fit-mark("card #" + s.id + "'s title", f, cut)
    yy += 0.42in
    place(top + left, dx: pad, dy: yy, line(length: iw, stroke: 0.75pt + shape-colour("line", luma(220))))
    yy += 0.1in
  }
  let foot = h - pad
  let pic = s.at("picture", default: none)
  let ph = 0pt
  if pic != none and pic.starts-with("/img-") {
    let nat = measure(image(pic, width: iw))
    ph = calc.max(0pt, calc.min(nat.height, h * 0.4, foot - yy - 0.5in))
    if ph > 0.05in { place(top + left, dx: pad, dy: foot - ph, box(width: iw, height: ph, align(center + bottom, image(pic, height: ph, fit: "contain")))) }
  }
  if nodes.len() > 0 {
    // #1529: the text shrinks to the room above the picture
    let room = calc.max(0.2in, foot - ph - 0.08in - yy)
    let render(f) = {
      set text(size: (if s.size == none { card-body-pt } else { s.size * 1pt }) * f, fill: ink, hyphenate: false)
      set par(justify: false, leading: 0.5em, spacing: 0.7em)
      set align(left)
      nodes.map(blk).join()
    }
    let (f, cut) = fit-share(render, iw, room)
    place(top + left, dx: pad, dy: yy - 4pt, box(width: iw, height: room + 4pt, clip: true, inset: (top: 4pt), render(f)))
    fit-mark("card #" + s.id + "'s text", f, cut)
  }
})
#let reserve = state("rp-reserve", 0pt)
#let draw-shapes(n, inline) = context {
  let (W, H) = (page.width, page.height)
  // the content area's corner (the margins of the slides / pages above)
  let (mx, my) = if tpl { (frame.x * 1in, frame.top * 1in) } else if slides { (1.7cm, 1.3cm) } else { (2.5cm, 2.6cm) }
  let free = n.shapes.filter(s => s.x == none or s.y == none)
  // on a template's slide, a row of boxes keeps a gap to the text above it
  let y0 = here().position().y + if (tpl or slides) and free.len() > 0 { 0.12in } else { 0pt }
  // cards sit closer together, as in a slide deck, four to a row (#1523)
  let cards = free.len() > 0 and free.all(s => s.at("card", default: false))
  let k-n = calc.max(if cards { calc.min(free.len(), 4) } else { free.len() }, 1)
  let rows = calc.max(1, calc.ceil(free.len() / k-n))
  let gap = if cards { 0.021 * W } else { 0.04 * W }
  let gap-v = gap
  let row-w = (W - 2 * mx - gap * (k-n - 1)) / k-n
  let row-h = calc.max(0.16 * H, ..free.map(s => if s.h == none { 0pt } else { s.h * H }))
  // a card in a row fills the rest of the slide (#1523)
  let foot = if tpl { frame.bottom * 1in - reserve.get() } else { H - 1.4cm }
  let room-h = (foot - y0 - 0.05in - gap-v * (rows - 1)) / rows
  let cw(s) = if s.w == none { row-w } else { calc.min(s.w * W, row-w) }
  let card-text-y = if tpl and cards and free.len() > 1 { calc.max(..free.map(s => card-tpl-text(s, cw(s) - 0.4in).at(0))) } else { none }
  // on a template, cards are as tall as the tallest one needs, at most the
  // room left (#1548); elsewhere they fill the rest of the slide (#1523)
  if tpl and cards and free.all(s => s.h == none) {
    row-h = calc.min(room-h, calc.max(..free.map(s => card-tpl-need(s, cw(s), text-y: card-text-y))))
  } else if slides and cards and free.all(s => s.h == none) {
    // #1568: as tall as the tallest card needs, at most the room left
    row-h = calc.min(room-h, calc.max(..free.map(s => card-need(s, cw(s)))))
  } else if free.any(s => s.at("card", default: false) and s.h == none) { row-h = calc.max(row-h, room-h) }
  // template cards in rows: one text size for all of them
  let card-share = if tpl and cards {
    calc.min(..free.map(s => card-tpl-share(s, cw(s), if s.h == none { row-h } else { s.h * H }, text-y: card-text-y)))
  } else { none }
  let accent = shape-colour("accent", rgb("#1d4ed8"))
  let card = shape-colour("card", luma(243))
  let ink = shape-colour("ink", luma(30))
  let k = 0
  let rects = (:)
  for s in n.shapes {
    let (x, y, w, h) = if s.x != none and s.y != none {
      (s.x * W, s.y * H, if s.w == none { 3 / 13.333 * W } else { s.w * W }, if s.h == none { 1 / 7.5 * H } else { s.h * H })
    } else {
      let w = if s.w == none { row-w } else { calc.min(s.w * W, row-w) }
      let (col, row) = (calc.rem(k, k-n), calc.floor(k / k-n))
      let x = mx + col * (row-w + gap) + (row-w - w) / 2
      k += 1
      (x, y0 + row * (row-h + gap-v), w, if s.h == none { row-h } else { s.h * H })
    }
    rects.insert(s.id, (x, y, w, h))
    let fill = shape-colour(s.fill, card)
    // a filled box has no border unless it asks for one
    let stroke = { let c = shape-colour(s.line, if s.fill != none { none } else { accent }); if c == none { none } else { 1.25pt + c } }
    let body = {
      set text(size: if s.size == none { if slides { 16pt } else { 10pt } } else { s.size * 1pt }, fill: shape-colour(s.color, ink), hyphenate: false)
      set par(justify: false)
      let al = if s.align == "left" { left } else if s.align == "right" { right } else { center }
      // #1523: an icon above the text
      let icon = if has-icon(s) { align(center, draw-icon(s, calc.min(0.5in, calc.max(0.25in, h * 0.32)), accent)) }
      align(al + horizon, { icon; s.c.map(blk).join() })
    }
    let shape = if s.at("card", default: false) {
      let c-ink = shape-colour(s.color, ink)
      let c-line = shape-colour(s.line, none)
      if tpl { let free-card = s.x == none or s.y == none; draw-card-tpl(s, w, h, c-ink, share: if free-card { card-share } else { none }, text-y: if free-card { card-text-y } else { none }) }
      else { draw-card(s, w, h, shape-colour(s.fill, shape-colour("bg", white)), if c-line == none { none } else { 0.75pt + c-line }, c-ink) }
    } else if s.kind == "ellipse" {
      ellipse(width: w, height: h, fill: fill, stroke: stroke, inset: 8pt, body)
    } else if s.kind == "diamond" {
      box(width: w, height: h, {
        place(polygon(fill: fill, stroke: stroke, (w / 2, 0pt), (w, h / 2), (w / 2, h), (0pt, h / 2)))
        box(width: w, height: h, inset: (x: w / 5, y: h / 5), body)
      })
    } else {
      rect(width: w, height: h, fill: fill, stroke: stroke, radius: if s.kind == "round" { 8pt } else { 0pt }, inset: 8pt, body)
    }
    place(top + left, dx: x - mx, dy: y - my, shape)
    // where the box is, for dragging it on the Reports page
    [#metadata((id: s.id, x: x / W, y: y / H, w: w / W, h: h / H, placed: s.x != none and s.y != none)) <rp-shape>]
  }
  // the arrows: from border to border along the line between the centres
  let cut(r, dx, dy) = {
    let (cx, cy) = (r.at(0) + r.at(2) / 2, r.at(1) + r.at(3) / 2)
    let tx = if calc.abs(dx.pt()) > 0.001 { (r.at(2) / 2).pt() / calc.abs(dx.pt()) } else { 1e9 }
    let ty = if calc.abs(dy.pt()) > 0.001 { (r.at(3) / 2).pt() / calc.abs(dy.pt()) } else { 1e9 }
    let t = calc.min(tx, ty)
    (cx + dx * t, cy + dy * t)
  }
  for a in n.arrows {
    let (ra, rb) = (rects.at(a.from, default: none), rects.at(a.to, default: none))
    if ra == none or rb == none { continue }
    let dx = (rb.at(0) + rb.at(2) / 2) - (ra.at(0) + ra.at(2) / 2)
    let dy = (rb.at(1) + rb.at(3) / 2) - (ra.at(1) + ra.at(3) / 2)
    let p = cut(ra, dx, dy)
    let q = cut(rb, -dx, -dy)
    let col = shape-colour(a.color, shape-colour("muted", luma(90)))
    let len = calc.sqrt(calc.pow((q.at(0) - p.at(0)).pt(), 2) + calc.pow((q.at(1) - p.at(1)).pt(), 2))
    if len < 1 { continue }
    let (ux, uy) = ((q.at(0) - p.at(0)).pt() / len, (q.at(1) - p.at(1)).pt() / len)
    let head = 9
    let back = (q.at(0) - ux * head * 1pt, q.at(1) - uy * head * 1pt)
    let side = (-uy * head * 0.45 * 1pt, ux * head * 0.45 * 1pt)
    let o(pt) = (pt.at(0) - mx, pt.at(1) - my)
    place(top + left, line(start: o(p), end: o(back), stroke: (paint: col, thickness: 1.5pt, dash: if a.dashed { "dashed" } else { none })))
    place(top + left, polygon(fill: col, o(q), o((back.at(0) + side.at(0), back.at(1) + side.at(1))), o((back.at(0) - side.at(0), back.at(1) - side.at(1)))))
    if a.label != none {
      let m = o(((p.at(0) + q.at(0)) / 2, (p.at(1) + q.at(1)) / 2))
      place(top + left, dx: m.at(0) - 2cm, dy: m.at(1) - 0.75cm, box(width: 4cm, align(center, text(size: if slides { 12pt } else { 8pt }, fill: shape-colour("muted", luma(90)), a.label))))
    }
  }
  // the flow continues under a row of unplaced boxes
  if free.len() > 0 { v(rows * row-h + (rows - 1) * gap-v + 0.3cm) }
}

// ---- the title block (on slides: the title slide) ----
#if tpl {
  // the template's title slide: the title, subtitle and date in its
  // placeholders (the date in its own when it has one)
  let has-date = "date" in lay(design.title).ph
  let by = (doc.author, if has-date { none } else { doc.date }).filter(x => x != none)
  let sub = (doc.description, if by.len() > 0 { by.join(" · ") } else { none }).filter(x => x != none)
  [#metadata((kind: "title", layout: design.title, title: doc.title, subtitle: if sub.len() > 0 { sub.join(linebreak()) } else { none }, picture: none, background: none, date: if has-date { doc.date } else { none })) <rp-slide>]
  if not ("title" in lay(design.title).ph) { text(size: 30pt, weight: "bold", doc.title) }
} else if slides {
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
// #1468 R5: a callout — a tinted box with a bar on the left, as in the app
// (a note on a template's slide: its accent colour, the title a label);
// `i` none when only measured
#let callout-box(b, i) = {
  let col = if b.kind == "warning" { rgb("#b45309") } else if b.kind == "success" { rgb("#15803d") } else { accent-tpl }
  block(width: 100%, above: 0.9em, below: 0.9em, inset: if tpl { (left: 14pt, right: 12pt, y: 10pt) } else { (left: 10pt, right: 9pt, y: 7pt) }, radius: if tpl { (right: 3pt) } else { 0pt }, fill: if tpl { col.lighten(85%) } else { col.lighten(93%) }, stroke: (left: (if tpl { 3pt } else { 2.5pt }) + col), {
    if b.title != none and tpl and b.kind == "note" { block(below: 0.45em, text(font: sans-head, weight: "bold", size: 0.8em, fill: col, tracking: 0.03em, upper(b.title))) }
    else if b.title != none { block(below: 0.45em, text(font: sans, weight: "semibold", fill: col.darken(25%), b.title)) }
    for n in b.c { blk(n) }
    if i != none { box-mark(i, "end") }
  })
}
// whether block i ends its slide (the last, or a part or section next)
#let closing(i) = { let next = doc.blocks.at(i + 1, default: none); next == none or next.t in ("part", "section") }
#for (i, b) in doc.blocks.enumerate() {
  // a mark after each heading: where it landed, for the Reports page's
  // scroll sync (#1479 P5)
  if b.t == "part" {
    in-appendix = b.at("appendix", default: false)
    set heading(numbering: none) if in-appendix
    if tpl { pagebreak() }
    heading(level: 1, b.text); [#metadata(b.text) <rp-mark>]
    if tpl { tpl-slide(b) }
    box-mark(i, "end")
  }
  else if b.t == "section" {
    set heading(numbering: none) if in-appendix
    if tpl { pagebreak() }
    heading(level: 2, b.text); [#metadata(b.text) <rp-mark>]
    if tpl { tpl-slide(b) }
    box-mark(i, "end")
  }
  else if b.t == "callout" {
    // on a template's slide, a callout that ends the slide is its takeaway: at its foot
    callout-box(b, i)
  }
  else if b.t == "prose" {
    // the room a closing callout after it needs (cards stop above it)
    if tpl {
      let next = doc.blocks.at(i + 1, default: none)
      if next != none and next.t == "callout" and closing(i + 1) {
        context reserve.update(measure(block(width: frame.w * 1in, callout-box(next, none))).height + 0.25in)
      } else { reserve.update(0pt) }
    }
    let body = {
      if b.title != none { block(below: 0.5em, text(font: sans, weight: "semibold", b.title)) }
      for n in b.c { if type(n) == dictionary and n.t == "shapes" { draw-shapes(n, true) } else { blk(n) } }
    }
    // raw Typst may break the page, which no container allows: its mark
    // follows it (and may travel with the next block)
    // (#1516: boxes are placed on the page, not in a block either)
    if b.c.any(n => type(n) == dictionary and (n.at("raw", default: none) != none or n.t == "shapes")) {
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
      if slides { image(b.src, width: 100%, height: fig-h, fit: "contain") } else { image(b.src, width: 100%) }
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
