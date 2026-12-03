// iOS Evidence Vault: a document (picture or text) laid out as Bates-stamped pages.
//
// Every piece of case data comes from /data.json as plain values, placed as strings, so
// nothing a document says is ever parsed as Typst markup or code.

#let d = json("/data.json")
#let m = d.meta
#let emoji = "Noto Emoji"
#let muted = luma(85)

#let pad(n, w) = {
  let s = str(n)
  if s.len() < w { "0" * (w - s.len()) + s } else { s }
}
#let bates(p) = m.bates_prefix + pad(m.bates_start + p - 1, m.bates_digits)

#set document(title: m.doc_title, author: m.tool)
#set text(font: ("Libertinus Serif", "New Computer Modern", emoji), size: 10.5pt, lang: "en", hyphenate: false)
#set par(justify: false, leading: 0.55em, spacing: 0.75em)
#set page(
  paper: "us-letter",
  margin: (top: 0.6in, bottom: 0.75in, x: 0.75in),
  footer: context {
    let p = counter(page).get().first()
    set text(8pt)
    grid(
      columns: (1fr, auto),
      column-gutter: 12pt,
      align(left + bottom, text(fill: muted, font: ("DejaVu Sans Mono", emoji), m.stamp_left)),
      align(right + bottom, text(weight: "bold", font: "DejaVu Sans Mono", size: 9pt, bates(p))),
    )
  },
)

#let original = block(below: 0.8em, text(8pt, fill: muted, font: ("DejaVu Sans Mono", emoji), d.original_line))

#if d.kind == "image" {
  original
  align(center, image(d.image.path, width: d.image.w * 1pt, height: d.image.h * 1pt))
} else {
  block(below: 0.6em, text(13pt, weight: "bold", d.title))
  if d.rows.len() > 0 {
    block(below: 0.8em, grid(
      columns: (0.9in, 1fr),
      column-gutter: 8pt,
      row-gutter: 5pt,
      ..d.rows.map(r => (text(fill: muted, r.k), r.v)).flatten(),
    ))
  }
  original
  line(length: 100%, stroke: 0.4pt + luma(165))
  v(4pt)
  // The text comes in chunks of lines; `gap` marks a blank line before the chunk.
  if d.chunks.len() == 0 {
    text(fill: muted, "(This document has no text that could be shown.)")
  } else {
    set text(font: ("DejaVu Sans Mono", emoji), size: 8.5pt) if d.mono
    set par(leading: 0.45em) if d.mono
    for c in d.chunks {
      if c.gap { v(0.7em) }
      block(above: 0pt, below: 0.45em, c.lines.map(l => [#l]).join(linebreak()))
    }
  }
}
