// iOS Evidence Vault transcript template.
//
// Every piece of case data comes from /data.json as plain values. Values are placed as
// strings, so nothing a message says is ever parsed as Typst markup or code.

#let d = json("/data.json")
#let m = d.meta

#let muted = luma(85)
#let hair = 0.4pt + luma(165)
#let owner-color = rgb("#2f5d8a")
#let other-color = luma(140)
// Context messages in a packet: lighter than black, still well above 4.5:1 on white.
#let context-ink = luma(92)
#let emoji = "Noto Emoji"

#let pad(n, w) = {
  let s = str(n)
  if s.len() < w { "0" * (w - s.len()) + s } else { s }
}
#let bates(p) = m.bates_prefix + pad(m.bates_start + p - 1, m.bates_digits)
#let mono(s, size: 0.84em) = text(font: ("DejaVu Sans Mono", emoji), size: size, s)
#let small(s) = text(8.5pt, fill: muted, s)

#set document(title: m.doc_title, author: m.tool)
#set text(font: ("Libertinus Serif", "New Computer Modern", emoji), size: 10pt, lang: "en", hyphenate: false)
#set par(justify: false, leading: 0.55em, spacing: 0.75em)
#set page(
  paper: "us-letter",
  margin: (top: 0.95in, bottom: 0.95in, x: 0.85in),
  header: context {
    set text(8.5pt, fill: muted)
    grid(columns: (1fr, auto), column-gutter: 12pt, m.case_name, m.exhibit_heading)
    v(-5pt)
    line(length: 100%, stroke: hair)
  },
  footer: context {
    let p = counter(page).get().first()
    let total = counter(page).final().first()
    set text(8.5pt, fill: muted)
    line(length: 100%, stroke: hair)
    v(-5pt)
    grid(
      columns: (1fr, 1fr),
      align(left, text(fill: black, weight: "bold", font: "DejaVu Sans Mono", size: 8pt, bates(p))),
      align(right, "Page " + str(p) + " of " + str(total)),
    )
  },
)

#let section(title) = block(above: 1.3em, below: 0.6em, sticky: true, width: 100%, {
  text(10.5pt, weight: "bold", title)
  v(-7pt)
  line(length: 100%, stroke: 0.6pt)
})

#let value(r) = if r.mono { mono(r.v) } else { r.v }
#let kv(rows) = grid(
  columns: (1.55in, 1fr),
  column-gutter: 10pt,
  row-gutter: 5.5pt,
  ..rows.map(r => (text(fill: muted, r.k), value(r))).flatten(),
)

// ------------------------------------------------------------------ Cover certificate

#align(center, block(below: 0.5em, text(16pt, weight: "bold", "Chain-of-Custody & SHA-256 Verification Certificate")))
#align(center, block(below: 1.2em, text(11.5pt, d.cover.title)))

#if d.cover.context_note != none {
  block(width: 100%, inset: 8pt, stroke: hair, below: 1em, d.cover.context_note)
}

#section("Case and export")
#kv(d.cover.case_rows)
#v(5.5pt, weak: true)
#context {
  let total = counter(page).final().first()
  kv(((k: "Bates range", v: bates(1) + " to " + bates(total) + " (" + str(total) + " pages)", mono: false),))
}
#block(above: 0.9em, width: 100%, inset: 8pt, fill: luma(238), text(weight: "bold", d.cover.pdf_hash_note))

#if d.cover.packet_rows.len() > 0 {
  section("Exhibit packet")
  kv(d.cover.packet_rows)
}

#section("Contents")
#kv(d.cover.count_rows)

#for rec in d.cover.records {
  section(rec.heading)
  kv(rec.rows)
  if rec.files.len() > 0 {
    block(above: 0.9em, below: 0.4em, sticky: true, text(weight: "bold", "Source files and SHA-256 digests"))
    for f in rec.files {
      block(above: 0.45em, below: 0.45em, breakable: false, {
        text(f.path)
        h(6pt)
        small(f.size)
        linebreak()
        mono(f.sha256, size: 7.6pt)
      })
    }
  }
  if rec.notes.len() > 0 {
    block(above: 0.9em, below: 0.4em, sticky: true, text(weight: "bold", "Notes recorded at extraction"))
    for n in rec.notes { block(above: 0.35em, below: 0.35em, "• " + n) }
  }
}

#if d.cover.chats.len() > 0 {
  section("Conversations")
  for c in d.cover.chats { block(below: 0.8em, kv(c.rows)) }
}

#if d.cover.documents.len() > 0 {
  section("Documents included")
  for doc in d.cover.documents {
    block(above: 0.6em, below: 0.6em, breakable: false, {
      text(weight: "bold", doc.reference)
      h(6pt)
      text(weight: "bold", doc.title)
      linebreak()
      small(doc.line)
      linebreak()
      text(9pt, "Date: " + doc.date)
      if doc.email != none {
        linebreak()
        text(9pt, doc.email)
      }
      linebreak()
      small(doc.text_method)
      linebreak()
      mono(doc.sha256, size: 7.6pt)
    })
  }
}

#section("Method")
#for p in d.cover.method { par(p) }

#pagebreak()

// ------------------------------------------------------------------ Transcript

// "… 42 messages not included …" between packet messages.
#let gap(s) = block(above: 0.9em, below: 0.9em, width: 100%, breakable: false, sticky: false,
  grid(
    columns: (1fr, auto, 1fr),
    column-gutter: 8pt,
    align: horizon,
    line(length: 100%, stroke: (paint: luma(150), thickness: 0.5pt, dash: "dashed")),
    text(9pt, style: "italic", fill: muted, s),
    line(length: 100%, stroke: (paint: luma(150), thickness: 0.5pt, dash: "dashed")),
  ))

#let role-mark(role) = if role == "selected" {
  box(inset: (x: 4pt, y: 2pt), stroke: 0.8pt + black,
    text(7.5pt, weight: "bold", tracking: 0.06em, fill: black, "SELECTED"))
  h(6pt)
} else if role == "context" {
  text(8pt, fill: muted, "Context")
  h(6pt)
}

#let message-body(msg) = block(
  width: 100%,
  breakable: true,
  above: 0.7em,
  below: 0.7em,
  inset: (left: 8pt, top: 1pt, bottom: 1pt),
  stroke: (left: if msg.role == "selected" { 3.2pt + black }
    else if msg.from_me { 1.8pt + owner-color } else { 1.8pt + other-color }),
  {
    set text(fill: if msg.role == "context" { context-ink } else { black })
    [#metadata(msg.idx) <evmsg>]
    grid(
      columns: (1fr, auto),
      column-gutter: 8pt,
      {
        text(weight: "bold", msg.sender_name)
        if msg.sender_handle != none {
          h(6pt)
          mono(msg.sender_handle)
        }
      },
      {
        role-mark(msg.role)
        small(msg.direction)
      },
    )
    v(-3pt)
    small(msg.when)
    if msg.subject != none {
      block(above: 5pt, below: 0pt, text(weight: "bold", "Subject: ") + msg.subject)
    }
    if msg.reply != none {
      block(above: 5pt, below: 2pt, inset: (left: 6pt), stroke: (left: 0.8pt + luma(175)), {
        small(msg.reply.header)
        linebreak()
        text(9pt, style: "italic", msg.reply.snippet)
      })
    }
    if msg.text != none {
      block(above: 5pt, below: 2pt, text(10.5pt, msg.text))
    }
    if msg.unsent != none {
      block(above: 5pt, below: 2pt, text(style: "italic", weight: "bold", msg.unsent))
    }
    if msg.deleted != none {
      block(above: 5pt, below: 2pt, text(style: "italic", weight: "bold", msg.deleted))
    }
    if msg.tags != none {
      block(above: 5pt, below: 2pt, text(9pt, weight: "bold", msg.tags))
    }
    if msg.edited != none {
      block(above: 5pt, below: 2pt, {
        text(9pt, weight: "bold", msg.edited)
        if msg.edits.len() > 0 {
          linebreak()
          small("Earlier versions, oldest first:")
          for e in msg.edits {
            block(above: 3pt, below: 0pt, inset: (left: 8pt), {
              small(e.when)
              linebreak()
              text(9.5pt, e.text)
            })
          }
        }
      })
    }
    if msg.unshown != none {
      block(above: 4pt, below: 2pt, text(8.5pt, style: "italic", msg.unshown))
    }
    if msg.tapbacks.len() > 0 {
      block(above: 5pt, below: 2pt, {
        small("Reactions:")
        for t in msg.tapbacks {
          linebreak()
          text(9pt, t)
        }
      })
    }
    for a in msg.attachments {
      block(above: 6pt, below: 2pt, breakable: false, {
        text(9pt, weight: "bold", "Attachment " + a.reference)
        h(5pt)
        text(9pt, a.line)
        linebreak()
        mono(a.hash, size: 7.4pt)
        if a.status != "" {
          linebreak()
          small(a.status)
        }
        if a.thumb != none {
          block(above: 4pt, below: 0pt, stroke: hair,
            image(a.thumb.path, width: a.thumb.w * 1pt, height: a.thumb.h * 1pt))
        }
      })
      if a.transcript != none {
        block(above: 4pt, below: 2pt, breakable: true, inset: (left: 7pt, top: 2pt, bottom: 2pt),
          stroke: (left: 0.8pt + luma(175)), {
          text(8.5pt, weight: "bold", a.transcript.heading)
          linebreak()
          text(7.5pt, fill: muted, style: "italic", a.transcript.notice)
          for l in a.transcript.lines {
            linebreak()
            if l.at != "" {
              mono(l.at, size: 7.4pt)
              h(5pt)
            }
            text(9pt, l.text)
          }
        })
      }
    }
    block(above: 4pt, below: 0pt, text(7.5pt, fill: muted, msg.status))
  },
)

#let message(msg) = {
  if msg.gap_before != none { gap(msg.gap_before) }
  message-body(msg)
  if msg.gap_after != none { gap(msg.gap_after) }
}

#if d.days.len() == 0 {
  block(above: 2em, text(style: "italic", "No messages match the selection."))
}

#for day in d.days {
  if day.gap_before != none { gap(day.gap_before) }
  block(above: 1.2em, below: 0.7em, sticky: true, width: 100%, fill: luma(236), inset: (x: 7pt, y: 5pt),
    text(10.5pt, weight: "bold", day.header))
  for msg in day.messages { message(msg) }
}

// ------------------------------------------------------------------ Recorded conversations

#if d.recordings.len() > 0 {
  pagebreak()
  section("Recorded conversations")
  for r in d.recordings {
    block(above: 1em, below: 0.4em, sticky: true, width: 100%, fill: luma(236), inset: (x: 7pt, y: 5pt), {
      text(10.5pt, weight: "bold", r.reference + "  " + r.title)
    })
    block(above: 0.3em, below: 0.3em, text(9pt, r.time))
    for line in r.details { small(line); linebreak() }
    mono(r.sha256, size: 7.6pt)
    block(above: 0.6em, below: 0.2em, text(8.5pt, weight: "bold", r.heading))
    block(above: 0.2em, below: 0.4em, text(7.5pt, fill: muted, style: "italic", r.notice))
    for k in r.speaker_key {
      block(above: 0.15em, below: 0.15em, text(8.5pt, k))
    }
    if r.stale_line != none {
      block(above: 0.3em, below: 0.3em, text(8.5pt, style: "italic", r.stale_line))
    }
    for l in r.lines {
      block(above: 0.25em, below: 0.25em, breakable: true, {
        mono(l.at, size: 7.4pt)
        h(5pt)
        if l.who != "" { text(9pt, weight: "bold", l.who + ":"); h(3pt) }
        text(9pt, l.text)
      })
    }
  }
}

// ------------------------------------------------------------------ Appendices

#if d.attachment_index.len() > 0 {
  pagebreak()
  section("Appendix A — Attachment index with full SHA-256 digests")
  for a in d.attachment_index {
    block(above: 0.6em, below: 0.6em, breakable: false, {
      text(weight: "bold", a.reference)
      h(6pt)
      a.title
      linebreak()
      small(a.details)
      linebreak()
      mono(a.sha256, size: 7.6pt)
      linebreak()
      small(a.status)
    })
  }
}

#if d.images.len() > 0 {
  pagebreak()
  section("Appendix B — Images at full size")
  for (i, img) in d.images.enumerate() {
    if i > 0 { pagebreak() }
    block(below: 6pt, text(9pt, img.caption))
    image(img.path, width: img.w * 1pt, height: img.h * 1pt)
  }
}
