//! Emails: `.eml`, Apple Mail `.emlx`, and `.mbox` mailboxes (one document per message).

use std::path::Path;

use chrono::DateTime;
use mail_parser::{AddressList, MessageParser};
use vault_core::hash::sha256_bytes;
use vault_core::{DateSource, DocumentKind, EmailMeta, TextMethod};

use crate::{Extracted, FileCtx, Identity};

const EMAIL_MIME: &str = "message/rfc822";

/// One `.eml` or `.emlx` file.
pub(crate) fn read_single(bytes: &[u8], ctx: &FileCtx) -> Extracted {
    let is_emlx = ctx
        .path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("emlx"));
    if is_emlx {
        match emlx_message(bytes) {
            Some(message) => parse(message),
            None => {
                let mut ex = parse(bytes);
                ex.notes.push(
                    "This Apple Mail file did not start with its usual length line; it was read \
                     as a plain email."
                        .to_string(),
                );
                ex
            }
        }
    } else {
        parse(skip_mbox_from_line(bytes))
    }
}

/// Some `.eml` exports keep the mbox `From ` separator line at the top; it is not a header.
fn skip_mbox_from_line(bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(b"From ")
        && let Some(newline) = bytes.iter().position(|&b| b == b'\n')
    {
        &bytes[newline + 1..]
    } else {
        bytes
    }
}

/// Apple Mail `.emlx`: a decimal byte count on the first line, then the message, then a plist.
fn emlx_message(bytes: &[u8]) -> Option<&[u8]> {
    let newline = bytes.iter().position(|&b| b == b'\n')?;
    let count: usize = std::str::from_utf8(&bytes[..newline])
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let start = newline + 1;
    let end = start.checked_add(count)?.min(bytes.len());
    Some(&bytes[start..end])
}

/// Each message of an mbox, with its own identity. The message's bytes (the part between its
/// `From ` separator line and the blank line before the next separator, exactly as stored in
/// the mbox) are hashed and written to `work_dir` as `.eml` so the vault can keep them.
pub(crate) fn read_mbox(
    bytes: &[u8],
    ctx: &FileCtx,
    work_dir: &Path,
) -> Vec<(Identity, Extracted)> {
    let messages = split_mbox(bytes);
    if messages.is_empty() {
        // Not an mbox after all: keep the file as one email so nothing is lost.
        let mut ex = parse(bytes);
        ex.notes.push(
            "No 'From ' separator lines were found, so this mailbox was read as one email."
                .to_string(),
        );
        let identity = Identity {
            sha256: sha256_bytes(bytes),
            size_bytes: bytes.len() as u64,
            original_name: ctx.name.clone(),
            original_path: ctx.path.display().to_string(),
            local_path: Some(ctx.path.clone()),
        };
        return vec![(identity, ex)];
    }

    let mbox_dir = work_dir.join("mbox");
    let mut out = Vec::with_capacity(messages.len());
    for (index, span) in messages.iter().enumerate() {
        let raw = &bytes[span.start..span.end];
        let sha256 = sha256_bytes(raw);
        let unescaped = unescape_from_lines(raw);
        let mut ex = parse(&unescaped);
        if ex.title.is_none() {
            ex.title = Some(format!("{} message {}", ctx.stem, index + 1));
        }
        let copy = mbox_dir.join(format!("{sha256}.eml"));
        let local_path =
            match std::fs::create_dir_all(&mbox_dir).and_then(|()| std::fs::write(&copy, raw)) {
                Ok(()) => Some(copy),
                Err(e) => {
                    ex.notes
                        .push(format!("Could not save a copy of this message: {e}"));
                    None
                }
            };
        let identity = Identity {
            sha256,
            size_bytes: raw.len() as u64,
            original_name: format!("{} #{}", ctx.name, index + 1),
            original_path: format!("{}#{}", ctx.path.display(), index + 1),
            local_path,
        };
        out.push((identity, ex));
    }
    out
}

/// Byte range of one message inside an mbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
}

/// Splits an mbox at `From ` lines that start the file or follow a blank line. Each span runs
/// from the line after the separator to the start of the next separator, minus the one blank
/// line that belongs to the separator.
///
/// Only lines that look like a real mbox `From_` line (`From sender Mon Mar  3 09:15:00 2025`,
/// as mutt and Thunderbird check) count, so a body paragraph that starts "From here on…" in a
/// mailbox whose writer did not escape it does not cut a message in two. A mailbox with no
/// such line at all falls back to any `From ` line after a blank line.
pub(crate) fn split_mbox(bytes: &[u8]) -> Vec<Span> {
    let strict = separators(bytes, true);
    let separators = if strict.is_empty() {
        separators(bytes, false)
    } else {
        strict
    };
    spans_between(bytes, &separators)
}

/// Offsets (start, end) of separator lines.
fn separators(bytes: &[u8], strict: bool) -> Vec<(usize, usize)> {
    let mut separators = Vec::new();
    let mut line_start = 0usize;
    let mut previous_blank = true;
    while line_start < bytes.len() {
        let line_end = bytes[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |i| line_start + i + 1);
        let line = &bytes[line_start..line_end];
        if previous_blank && line.starts_with(b"From ") && (!strict || is_from_line(line)) {
            separators.push((line_start, line_end));
        }
        previous_blank = matches!(line, b"\n" | b"\r\n");
        line_start = line_end;
    }
    separators
}

/// True for `From <sender> <date>` where the date has a month name, a `hh:mm` time and a
/// four-digit year, in any order (asctime, or with a zone such as `+0000`).
fn is_from_line(line: &[u8]) -> bool {
    let Ok(line) = std::str::from_utf8(line) else {
        return false;
    };
    let mut words = line["From ".len()..].split_whitespace();
    if words.next().is_none() {
        return false;
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (mut month, mut time, mut year) = (false, false, false);
    for word in words {
        let word = word.trim_end_matches(',');
        if MONTHS.iter().any(|m| word.eq_ignore_ascii_case(m)) {
            month = true;
        } else if is_clock(word) {
            time = true;
        } else if word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit()) {
            year = true;
        }
    }
    month && time && year
}

/// `h:mm`, `hh:mm` or `hh:mm:ss`.
fn is_clock(word: &str) -> bool {
    let parts: Vec<&str> = word.split(':').collect();
    (2..=3).contains(&parts.len())
        && parts.iter().enumerate().all(|(i, p)| {
            let len_ok = if i == 0 {
                (1..=2).contains(&p.len())
            } else {
                p.len() == 2
            };
            len_ok && p.bytes().all(|b| b.is_ascii_digit())
        })
}

/// The messages between separator lines.
fn spans_between(bytes: &[u8], separators: &[(usize, usize)]) -> Vec<Span> {
    let mut spans = Vec::with_capacity(separators.len());
    for (i, &(_, body_start)) in separators.iter().enumerate() {
        let mut end = separators.get(i + 1).map_or(bytes.len(), |&(next, _)| next);
        if i + 1 < separators.len() {
            // Drop the blank line that separates this message from the next.
            if bytes[body_start..end].ends_with(b"\r\n\r\n") {
                end -= 2;
            } else if bytes[body_start..end].ends_with(b"\n\n") {
                end -= 1;
            }
        }
        if end > body_start {
            spans.push(Span {
                start: body_start,
                end,
            });
        }
    }
    spans
}

/// mboxrd quoting: a body line `>From ` (any number of `>`) loses one `>` when read back.
fn unescape_from_lines(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut at_line_start = true;
    let mut i = 0;
    while i < raw.len() {
        if at_line_start && raw[i] == b'>' {
            let quotes = raw[i..].iter().take_while(|&&b| b == b'>').count();
            if raw[i + quotes..].starts_with(b"From ") {
                i += 1;
            }
        }
        let b = raw[i];
        out.push(b);
        at_line_start = b == b'\n';
        i += 1;
    }
    out
}

/// Parses one RFC 5322 message.
fn parse(raw: &[u8]) -> Extracted {
    let mut ex = Extracted::new(DocumentKind::Email, Some(EMAIL_MIME));
    let Some(message) = MessageParser::new().parse(raw) else {
        ex.notes
            .push("Could not read this email's headers; it is kept as it is.".to_string());
        return ex;
    };

    let from = message
        .from()
        .map(|list| addresses(&list))
        .unwrap_or_default();
    let meta = EmailMeta {
        from: from.into_iter().next(),
        to: message
            .to()
            .map(|list| addresses(&list))
            .unwrap_or_default(),
        cc: message
            .cc()
            .map(|list| addresses(&list))
            .unwrap_or_default(),
        subject: message.subject().map(str::to_string),
        message_id: message.message_id().map(str::to_string),
        attachment_names: message
            .attachments()
            .enumerate()
            .map(|(i, part)| {
                part.attachment_name()
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("attachment {} (no name)", i + 1))
            })
            .collect(),
    };
    ex.title = meta.subject.clone();

    let bodies: Vec<String> = message
        .text_bodies()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if !bodies.is_empty() {
        ex.text = Some(bodies.join("\n\n"));
        ex.text_method = TextMethod::Embedded;
    }

    match message.date() {
        Some(date) => match DateTime::from_timestamp(date.to_timestamp(), 0) {
            Some(when) => ex.strong_date = Some((when, DateSource::EmailHeader)),
            None => ex
                .notes
                .push("The email's Date header could not be understood.".to_string()),
        },
        None => ex.notes.push("The email has no Date header.".to_string()),
    }
    if !meta.attachment_names.is_empty() {
        ex.notes.push(format!(
            "Attachments are listed by name only and not imported separately: {}.",
            meta.attachment_names.join(", ")
        ));
    }
    ex.email = Some(meta);
    ex
}

/// `Name <address>` (or just the address) for every mailbox, groups flattened.
fn addresses(list: &AddressList<'_>) -> Vec<String> {
    list.mailboxes()
        .filter_map(|mailbox| match (mailbox.name(), mailbox.address()) {
            (Some(name), Some(address)) if !name.trim().is_empty() => {
                Some(format!("{} <{address}>", name.trim()))
            }
            (_, Some(address)) => Some(address.to_string()),
            (Some(name), None) => Some(name.to_string()),
            (None, None) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mbox_splits_at_separator_lines_only() {
        let mbox = b"From a@example.com Mon Mar  3 09:15:00 2025\nSubject: one\n\nHello\nFrom the start\n\nFrom b@example.com Tue Mar  4 10:00:00 2025\nSubject: two\n\nbody\n";
        let spans = split_mbox(mbox);
        assert_eq!(
            spans.len(),
            2,
            "a 'From' line not after a blank line is body text"
        );
        let first = &mbox[spans[0].start..spans[0].end];
        assert_eq!(first, b"Subject: one\n\nHello\nFrom the start\n");
        let second = &mbox[spans[1].start..spans[1].end];
        assert_eq!(second, b"Subject: two\n\nbody\n");
    }

    #[test]
    fn unescaped_from_paragraph_does_not_split_a_message() {
        let mbox = b"From alex@example.com Mon Mar  3 09:15:00 2025\nSubject: one\n\nLine one\n\nFrom here on, we use the new plan.\n\nFrom jordan@example.com Tue Mar  4 18:30:00 2025\nSubject: two\n\nB\n\nFrom MAILER-DAEMON Wed Mar  5 08:00:00 +0000 2025\nSubject: three\n\nC\n";
        let spans = split_mbox(mbox);
        assert_eq!(spans.len(), 3);
        assert_eq!(
            &mbox[spans[0].start..spans[0].end],
            &b"Subject: one\n\nLine one\n\nFrom here on, we use the new plan.\n"[..]
        );
        assert!(is_from_line(
            b"From 1234@xxx Sat Jan 04 10:00:00 +0000 2025\n"
        ));
        assert!(is_from_line(b"From a@example.com Mon Mar  3 9:15 2025\r\n"));
        assert!(!is_from_line(b"From here on, we use the new plan.\n"));
        assert!(!is_from_line(b"From the 3rd of March 2025 onward\n"));
    }

    #[test]
    fn mbox_with_crlf() {
        let mbox = b"From x\r\nSubject: a\r\n\r\nA\r\n\r\nFrom y\r\nSubject: b\r\n\r\nB\r\n";
        let spans = split_mbox(mbox);
        assert_eq!(spans.len(), 2);
        assert_eq!(
            &mbox[spans[0].start..spans[0].end],
            b"Subject: a\r\n\r\nA\r\n"
        );
    }

    #[test]
    fn not_an_mbox_has_no_spans() {
        assert!(split_mbox(b"Subject: hi\n\nhello\n").is_empty());
    }

    #[test]
    fn from_quoting_is_undone_for_reading() {
        assert_eq!(
            unescape_from_lines(b"a\n>From here\n>>From there\n> quoted\n"),
            b"a\nFrom here\n>From there\n> quoted\n"
        );
    }

    #[test]
    fn eml_with_a_leading_separator_line() {
        let raw = b"From alex@example.com Mon Mar  3 09:15:00 2025\nSubject: Hi\n\nBody\n";
        assert_eq!(parse(skip_mbox_from_line(raw)).title.as_deref(), Some("Hi"));
        assert_eq!(
            skip_mbox_from_line(b"From: a@example.com\n"),
            b"From: a@example.com\n"
        );
    }

    #[test]
    fn emlx_length_line() {
        let raw = b"24\nSubject: hi\n\nhello there<?xml plist?>";
        assert_eq!(emlx_message(raw), Some(&b"Subject: hi\n\nhello there"[..]));
    }

    #[test]
    fn html_only_email_becomes_text() {
        let raw = b"From: Alex Example <alex@example.com>\r\nSubject: Hi\r\nDate: Mon, 03 Mar 2025 09:15:00 -0500\r\nContent-Type: text/html\r\n\r\n<p>See you <b>Friday</b></p>";
        let ex = parse(raw);
        let text = ex.text.unwrap();
        assert!(text.contains("See you"));
        assert!(text.contains("Friday"));
        assert!(!text.contains("<b>"));
        assert_eq!(
            ex.email.unwrap().from.as_deref(),
            Some("Alex Example <alex@example.com>")
        );
        let (when, source) = ex.strong_date.unwrap();
        assert_eq!(source, DateSource::EmailHeader);
        assert_eq!(when.to_rfc3339(), "2025-03-03T14:15:00+00:00");
    }
}
