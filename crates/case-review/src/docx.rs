//! "Save a copy" of the morning review as a Word file (docs/OVERNIGHT.md section 5). The copy is
//! an AI draft, not evidence: the AI notice is in the header of every page. The file is created
//! new, never overwritten (" (2)", " (3)", ... when the name is taken).

use std::fs::OpenOptions;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use docx_rs::{Docx, Header, PageMargin, Paragraph, Run, RunFonts};

use crate::assemble::AI_NOTICE;
use crate::types::{CandidateState, MorningReview, PatternCategoryId};

/// Fixed Patterns words (section 4.1).
pub const PATTERNS_INTRO: &str = "These describe what the messages say. Whether they amount to \
     abuse or anything else is for the court to decide.";
/// Fixed Patterns words (section 4.1).
pub const PATTERNS_CAUTION: &str = "The AI helper picked these out, and it can get things wrong: \
     it can miss sarcasm or jokes. Treat this list as a starting point. Nothing is tagged until \
     you press Keep this.";
/// Fixed Patterns words (section 4.1).
pub const PATTERNS_PEOPLE: &str = "Talk these through with your lawyer. A domestic violence \
     advocate can also help: call 1-800-799-7233 or text START to 88788.";
/// On each of her own messages in Patterns.
pub const OWN_MESSAGE_NOTE: &str = "Your lawyer should see these too.";
/// On a quote that comes from a voice note's machine transcript.
pub const TRANSCRIPT_QUOTE_NOTE: &str = "(From a voice note. The app wrote down what it heard \
     and may have misheard: listen to the voice note before you rely on these words.)";

/// Characters XML 1.0 cannot carry are dropped.
fn xml_safe(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            matches!(c, '\t' | '\n' | '\r') || (c >= ' ' && c != '\u{FFFE}' && c != '\u{FFFF}')
        })
        .collect()
}

fn para(text: &str) -> Paragraph {
    Paragraph::new().add_run(Run::new().add_text(xml_safe(text)).size(22))
}

fn heading(text: &str) -> Paragraph {
    Paragraph::new().add_run(Run::new().add_text(xml_safe(text)).bold().size(28))
}

fn small(text: &str) -> Paragraph {
    Paragraph::new().add_run(Run::new().add_text(xml_safe(text)).italic().size(18))
}

/// The review as a Word document's bytes. `date_local` is shown under the title.
/// One line of an answer: a `**Heading**` line becomes a bold heading, other `**` marks go.
fn answer_line(line: &str) -> Paragraph {
    let t = line.trim();
    if let Some(inner) = t.strip_prefix("**").and_then(|r| r.strip_suffix("**")) {
        return Paragraph::new().add_run(Run::new().add_text(xml_safe(inner)).bold().size(22));
    }
    para(&t.replace("**", ""))
}

/// The review as a `.docx`; dates are shown in the case time zone `tz`.
pub fn review_docx(
    review: &MorningReview,
    date_local: &str,
    tz: chrono_tz::Tz,
) -> Result<Vec<u8>, String> {
    let mut doc = Docx::new()
        .page_margin(PageMargin {
            top: 1080,
            left: 1080,
            bottom: 1080,
            right: 1080,
            header: 500,
            footer: 500,
            gutter: 0,
        })
        .default_fonts(RunFonts::new().ascii("Calibri").hi_ansi("Calibri"))
        .header(Header::new().add_paragraph(small(&format!("AI draft, not evidence. {AI_NOTICE}"))))
        .add_paragraph(heading("Morning review (AI draft)"))
        .add_paragraph(small(&format!("{date_local}. {AI_NOTICE}")));
    if review.safety {
        for line in review.safety_block.lines() {
            doc = doc.add_paragraph(
                Paragraph::new().add_run(Run::new().add_text(xml_safe(line)).bold().size(22)),
            );
        }
    }
    doc = doc.add_paragraph(para(&review.summary.headline));
    for f in &review.summary.found {
        doc = doc.add_paragraph(para(&format!("- {f}")));
    }
    if let Some(p) = &review.partial {
        doc = doc.add_paragraph(para(p));
    }
    if let Some(n) = &review.left_out_note {
        doc = doc.add_paragraph(small(n));
    }

    doc = doc.add_paragraph(heading("Answers to your questions"));
    for a in &review.answers {
        doc = doc.add_paragraph(
            Paragraph::new().add_run(Run::new().add_text(xml_safe(&a.question)).bold().size(22)),
        );
        for line in a.text.lines().filter(|l| !l.trim().is_empty()) {
            doc = doc.add_paragraph(answer_line(line));
        }
        for s in &a.sources {
            doc = doc.add_paragraph(small(&format!(
                "[{}] {} {}: {}",
                s.label,
                s.when_utc
                    .map(|t| t.with_timezone(&tz).format("%Y-%m-%d").to_string())
                    .unwrap_or_default(),
                s.who,
                s.excerpt
            )));
        }
    }

    doc = doc.add_paragraph(heading("Month by month"));
    for m in &review.months {
        doc = doc.add_paragraph(
            Paragraph::new().add_run(Run::new().add_text(xml_safe(&m.label)).bold().size(22)),
        );
        if m.notes.is_empty() {
            doc = doc.add_paragraph(para("Nothing to note."));
        }
        for n in &m.notes {
            doc = doc.add_paragraph(para(&n.text));
            if n.sources.iter().any(|s| s.kind == "voice note") {
                doc = doc.add_paragraph(small(TRANSCRIPT_QUOTE_NOTE));
            }
        }
    }

    doc = doc.add_paragraph(heading("Patterns in the messages"));
    doc = doc
        .add_paragraph(para(PATTERNS_INTRO))
        .add_paragraph(small(PATTERNS_CAUTION))
        .add_paragraph(small(PATTERNS_PEOPLE));
    for c in &review.patterns.candidates {
        let state = match c.state {
            CandidateState::Pending => "Worth a look",
            CandidateState::Kept => "You kept this",
            CandidateState::NotRelevant => "Not relevant",
        };
        let name = PatternCategoryId::info(c.category).name;
        let mut who = vec![c.sender_name.clone()];
        if let Some(chat) = c.chat_name.as_ref().filter(|n| !n.trim().is_empty()) {
            who.push(chat.clone());
        }
        let mut line = format!(
            "{} ({}, {name}, {state}): \"{}\"",
            c.sent_utc.with_timezone(&tz).format("%Y-%m-%d"),
            who.join(", "),
            c.quote
        );
        if c.from_me {
            line.push(' ');
            line.push_str(OWN_MESSAGE_NOTE);
        }
        if c.from_transcript {
            line.push(' ');
            line.push_str(TRANSCRIPT_QUOTE_NOTE);
        }
        doc = doc.add_paragraph(para(&line));
    }

    doc = doc.add_paragraph(heading("Voice notes listened to"));
    doc = doc.add_paragraph(small(&review.voice_notes.notice));
    for v in &review.voice_notes.items {
        doc = doc.add_paragraph(para(&format!(
            "{} {}: {}",
            v.sent_utc.with_timezone(&tz).format("%Y-%m-%d %-I:%M %p"),
            v.sender_name,
            v.excerpt
        )));
    }

    doc = doc.add_paragraph(heading("Things to check"));
    for c in &review.checks {
        let text = match &c.detail {
            Some(d) => format!("{}: {d}", c.label),
            None => c.label.clone(),
        };
        doc = doc.add_paragraph(para(&text));
    }

    let mut out = Cursor::new(Vec::new());
    doc.build().pack(&mut out).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// Writes `bytes` as `<stem>.docx` in `dir`, or `<stem> (2).docx`, ... when taken. Never
/// overwrites. Returns the path written.
pub fn write_new(dir: &Path, stem: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    for n in 1..1000u32 {
        let name = if n == 1 {
            format!("{stem}.docx")
        } else {
            format!("{stem} ({n}).docx")
        };
        let path = dir.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)?;
                f.sync_all()?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many copies with that name"))
}

/// `Morning review (AI draft) YYYY-MM-DD`.
pub fn file_stem(date: &str) -> String {
    format!("Morning review (AI draft) {date}")
}
