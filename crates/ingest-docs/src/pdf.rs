//! PDFs: text layer page by page (`pdf-extract` over `lopdf`), page count, title and creation
//! date from the document info; pages without a text layer are OCR'd when the platform can.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use lopdf::Object;
use vault_core::{DateSource, DocumentKind, TextMethod};

use crate::{
    DocError, DocOptions, DocStage, Extracted, implausible_date_note, naive_to_utc, ocr,
    plausible_file_date,
};

/// A page with fewer letters or digits than this is treated as having no text layer.
const MIN_PAGE_CHARS: usize = 3;

pub(crate) fn read(
    bytes: &[u8],
    opts: &DocOptions,
    report: &dyn Fn(DocStage),
) -> Result<Extracted, DocError> {
    let mut ex = Extracted::new(DocumentKind::Pdf, Some("application/pdf"));
    // Text per page number (1-based); a page with no usable text has no entry.
    let mut embedded: BTreeMap<u32, String> = BTreeMap::new();
    let mut page_numbers: Option<Vec<u32>> = None;
    let mut locked = false;

    // lopdf decrypts while loading and then drops `/Encrypt` from the trailer, so whether the
    // file was encrypted is `was_encrypted()`; when it could not decrypt, `/Encrypt` is still
    // in the trailer but no objects (and no pages) were loaded.
    let mut encrypted = false;
    match catch_unwind(|| lopdf::Document::load_mem(bytes)) {
        Ok(Ok(mut doc)) => {
            encrypted = doc.was_encrypted() || doc.trailer.get(b"Encrypt").is_ok();
            if doc.is_encrypted() {
                // Not decrypted while loading: try the empty user password once more.
                let _ = doc.decrypt("");
            }
            let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
            if pages.is_empty() {
                // Nothing usable came out (typically an encrypted PDF this reader cannot
                // decrypt): handled like a PDF that could not be parsed, so the platform
                // reader and OCR get their turn.
                if !encrypted {
                    ex.notes.push(
                        "This PDF's pages could not be read; it may be damaged. The file is \
                         kept as it is."
                            .to_string(),
                    );
                }
            } else {
                ex.page_count = u32::try_from(pages.len()).ok();
                read_info(&doc, opts, &mut ex);
                for &page in &pages {
                    if let Some(text) = page_text(&doc, page).filter(|t| has_text(t)) {
                        embedded.insert(page, text);
                    }
                }
                if encrypted {
                    ex.notes.push(ENCRYPTED_OPEN_NOTE.to_string());
                }
                page_numbers = Some(pages);
            }
        }
        Ok(Err(e)) => ex.notes.push(format!(
            "This PDF could not be read; it may be damaged or not really a PDF ({e}). The file \
             is kept as it is."
        )),
        Err(_) => ex.notes.push(
            "This PDF could not be read; it may be damaged. The file is kept as it is.".to_string(),
        ),
    }
    if page_numbers.is_none() {
        // Ask the platform's PDF reader (CoreGraphics on macOS), which opens encrypted PDFs
        // that need no password and says when one does.
        match ocr::pdf_facts(bytes) {
            Some(facts) => {
                ex.page_count = Some(facts.page_count);
                if facts.locked {
                    locked = true;
                    ex.notes.push(LOCKED_NOTE.to_string());
                } else {
                    if facts.encrypted || encrypted {
                        ex.notes.push(ENCRYPTED_OPEN_NOTE.to_string());
                    }
                    use_platform_info(&facts, opts, &mut ex);
                }
            }
            None if encrypted => ex.notes.push(
                "This PDF is encrypted in a way this computer could not open without the \
                 password, so its pages, text and date could not be read. The file itself is \
                 kept unchanged."
                    .to_string(),
            ),
            None => {}
        }
    }

    // Pages that need OCR: those without text (all of them when the PDF could not be parsed).
    let missing: Option<Vec<u32>> = page_numbers.as_ref().map(|pages| {
        pages
            .iter()
            .copied()
            .filter(|p| !embedded.contains_key(p))
            .collect()
    });
    let wants_ocr = !locked && missing.as_ref().is_none_or(|m| !m.is_empty());

    let mut ocr_text: BTreeMap<u32, String> = BTreeMap::new();
    let mut engine_used = None;
    if wants_ocr {
        let no_layer_note = if embedded.is_empty() && page_numbers.is_some() {
            "This PDF has no text layer (it looks like a scan or photo)."
        } else {
            ""
        };
        if !opts.ocr {
            ex.notes.push(
                format!("{no_layer_note} Reading text from pictures (OCR) was turned off.")
                    .trim()
                    .to_string(),
            );
        } else if let Some(engine) = ocr::engine_name() {
            let mut wanted = missing.clone();
            if let Some(list) = wanted.as_mut()
                && list.len() > opts.max_ocr_pages as usize
            {
                ex.notes.push(format!(
                    "Only the first {} pages without text were read by OCR; {} more were not.",
                    opts.max_ocr_pages,
                    list.len() - opts.max_ocr_pages as usize
                ));
                list.truncate(opts.max_ocr_pages as usize);
            }
            let mut stopped = false;
            let result = ocr::recognize_pdf(
                bytes,
                wanted.as_deref(),
                opts.max_ocr_pages,
                &mut |done, total| {
                    if opts.cancelled() {
                        stopped = true;
                        return false;
                    }
                    report(DocStage::Ocr {
                        page: done + 1,
                        pages: total,
                    });
                    true
                },
            );
            if stopped {
                return Err(DocError::Cancelled);
            }
            match result {
                Ok(done) => {
                    if ex.page_count.is_none() {
                        ex.page_count = Some(done.page_count);
                    }
                    let mut failed = Vec::new();
                    for (page, outcome) in done.pages {
                        match outcome {
                            Ok(text) if has_text(&text) => {
                                ocr_text.insert(page, text);
                            }
                            Ok(_) => {}
                            Err(e) => failed.push(format!("page {page}: {e}")),
                        }
                    }
                    if !failed.is_empty() {
                        ex.notes
                            .push(format!("OCR failed on some pages ({}).", failed.join("; ")));
                    }
                    if done.truncated > 0 && missing.is_none() {
                        ex.notes.push(format!(
                            "Only the first {} pages were read by OCR; {} more were not.",
                            opts.max_ocr_pages, done.truncated
                        ));
                    }
                    engine_used = Some(engine);
                }
                // When the PDF could not be parsed at all, the note above already says so.
                Err(e) if page_numbers.is_some() => {
                    ex.notes.push(format!("OCR could not open this PDF: {e}"))
                }
                Err(_) => {}
            }
        } else {
            ex.notes.push(
                format!("{no_layer_note} {}", ocr::UNAVAILABLE_NOTE)
                    .trim()
                    .to_string(),
            );
        }
    }

    // Join pages in order, each from its text layer or from OCR.
    let mut all: BTreeMap<u32, &str> = BTreeMap::new();
    for (page, text) in &embedded {
        all.insert(*page, text);
    }
    for (page, text) in &ocr_text {
        all.entry(*page).or_insert(text);
    }
    if !all.is_empty() {
        ex.text = Some(
            all.values()
                .map(|t| t.trim())
                .collect::<Vec<_>>()
                .join("\n\n"),
        );
        ex.text_method = match (embedded.is_empty(), engine_used) {
            (true, Some(engine)) => TextMethod::Ocr {
                engine: engine.to_string(),
            },
            _ => TextMethod::Embedded,
        };
        if !embedded.is_empty() && !ocr_text.is_empty() {
            let pages: Vec<String> = ocr_text.keys().map(u32::to_string).collect();
            let engine = engine_used.unwrap_or("OCR");
            ex.notes.push(if pages.len() == 1 {
                format!(
                    "Page {} had no text layer and was read by OCR ({engine}).",
                    pages[0]
                )
            } else {
                format!(
                    "Pages {} had no text layer and were read by OCR ({engine}).",
                    pages.join(", ")
                )
            });
        }
    } else if wants_ocr && engine_used.is_some() {
        ex.notes
            .push("No text was found in this PDF, even by OCR.".to_string());
    }
    Ok(ex)
}

/// Note for an encrypted PDF that opens without a password.
const ENCRYPTED_OPEN_NOTE: &str =
    "This PDF is encrypted but opens without a password (it may limit printing or copying).";

/// Note for a PDF that needs a password to open.
const LOCKED_NOTE: &str = "This PDF is protected by a password, so its text could not be read. \
                           The file itself is kept unchanged.";

/// Title and dates from the platform reader's view of the document info.
fn use_platform_info(facts: &ocr::PdfFacts, opts: &DocOptions, ex: &mut Extracted) {
    if ex.title.is_none() {
        ex.title = facts.title.clone().filter(|t| !t.trim().is_empty());
    }
    if ex.strong_date.is_none() {
        let created = facts
            .creation_date
            .as_deref()
            .and_then(|d| parse_pdf_date(d, opts.timezone));
        let modified = facts
            .mod_date
            .as_deref()
            .and_then(|d| parse_pdf_date(d, opts.timezone));
        choose_metadata_date(created, modified, ex);
    }
}

/// Picks the PDF's creation date, else its last-modified date, skipping implausible ones.
fn choose_metadata_date(
    created: Option<DateTime<Utc>>,
    modified: Option<DateTime<Utc>>,
    ex: &mut Extracted,
) {
    let created = match created {
        Some(when) if plausible_file_date(when) => Some(when),
        Some(when) => {
            ex.notes.push(implausible_date_note(
                "The PDF's recorded creation date",
                when,
            ));
            None
        }
        None => None,
    };
    let modified = match modified {
        Some(when) if plausible_file_date(when) => Some(when),
        Some(when) => {
            ex.notes.push(implausible_date_note(
                "The PDF's recorded last-modified date",
                when,
            ));
            None
        }
        None => None,
    };
    if let Some(when) = created {
        ex.strong_date = Some((when, DateSource::PdfMetadata));
    } else if let Some(when) = modified {
        ex.strong_date = Some((when, DateSource::PdfMetadata));
        ex.notes.push(
            "The PDF records no usable creation date; its last-modified date is used.".to_string(),
        );
    }
}

/// Text of one page; `pdf-extract` first, `lopdf`'s simpler extractor if that fails.
fn page_text(doc: &lopdf::Document, page: u32) -> Option<String> {
    let extracted = catch_unwind(AssertUnwindSafe(|| {
        let mut text = String::new();
        let mut output = pdf_extract::PlainTextOutput::new(&mut text);
        pdf_extract::output_doc_page(doc, &mut output, page).map(|()| text)
    }));
    match extracted {
        Ok(Ok(text)) => Some(text),
        _ => catch_unwind(AssertUnwindSafe(|| doc.extract_text(&[page])))
            .ok()
            .and_then(Result::ok),
    }
}

fn has_text(text: &str) -> bool {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .take(MIN_PAGE_CHARS)
        .count()
        >= MIN_PAGE_CHARS
}

/// Title and creation date from the trailer's `/Info` dictionary.
fn read_info(doc: &lopdf::Document, opts: &DocOptions, ex: &mut Extracted) {
    let Ok(info) = doc
        .trailer
        .get(b"Info")
        .and_then(|obj| doc.dereference(obj))
        .and_then(|(_, obj)| obj.as_dict())
    else {
        return;
    };
    let string = |key: &[u8]| -> Option<String> {
        let (_, obj) = doc.dereference(info.get(key).ok()?).ok()?;
        match obj {
            Object::String(bytes, _) => Some(pdf_text_string(bytes)),
            _ => None,
        }
    };
    ex.title = string(b"Title").filter(|t| !t.trim().is_empty());
    let created = string(b"CreationDate").and_then(|d| parse_pdf_date(&d, opts.timezone));
    let modified = string(b"ModDate").and_then(|d| parse_pdf_date(&d, opts.timezone));
    choose_metadata_date(created, modified, ex);
}

/// PDF text strings: UTF-16BE with a byte-order mark, UTF-8 with a BOM (PDF 2.0), else
/// PDFDocEncoding (read as Latin-1, which matches it for letters and digits).
pub(crate) fn pdf_text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_be_bytes(pair))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// `D:YYYYMMDDHHmmSSOHH'mm'` with every part after the year optional. Without an offset the
/// time is read in `tz` (or this computer's zone).
pub(crate) fn parse_pdf_date(text: &str, tz: Option<chrono_tz::Tz>) -> Option<DateTime<Utc>> {
    let s = text.trim();
    let s = s.strip_prefix("D:").unwrap_or(s);
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 4 {
        return None;
    }
    let part = |from: usize, len: usize, default: u32| -> u32 {
        digits
            .get(from..from + len)
            .and_then(|p| p.parse().ok())
            .unwrap_or(default)
    };
    let year: i32 = digits.get(0..4)?.parse().ok()?;
    let date = NaiveDate::from_ymd_opt(year, part(4, 2, 1), part(6, 2, 1))?;
    let naive = date.and_hms_opt(part(8, 2, 0), part(10, 2, 0), part(12, 2, 0))?;

    let rest = &s[digits.len()..];
    let offset = match rest.chars().next() {
        Some('Z') => FixedOffset::east_opt(0),
        Some(sign @ ('+' | '-')) => {
            let nums: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
            let hours: i32 = nums.get(0..2).and_then(|h| h.parse().ok()).unwrap_or(0);
            let minutes: i32 = nums.get(2..4).and_then(|m| m.parse().ok()).unwrap_or(0);
            let secs = (hours * 3600 + minutes * 60) * if sign == '-' { -1 } else { 1 };
            FixedOffset::east_opt(secs)
        }
        _ => None,
    };
    match offset {
        Some(offset) => naive
            .and_local_timezone(offset)
            .single()
            .map(|d| d.with_timezone(&Utc)),
        None => naive_to_utc(naive, tz),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_dates() {
        let utc = |s: &str| parse_pdf_date(s, Some(chrono_tz::UTC)).map(|d| d.to_rfc3339());
        assert_eq!(
            utc("D:20250303091500-05'00'").as_deref(),
            Some("2025-03-03T14:15:00+00:00")
        );
        assert_eq!(
            utc("D:20250303091500+05'30").as_deref(),
            Some("2025-03-03T03:45:00+00:00")
        );
        assert_eq!(
            utc("D:20250303091500Z").as_deref(),
            Some("2025-03-03T09:15:00+00:00")
        );
        assert_eq!(utc("D:2025").as_deref(), Some("2025-01-01T00:00:00+00:00"));
        assert_eq!(
            parse_pdf_date("D:20250303120000", Some(chrono_tz::America::New_York))
                .map(|d| d.to_rfc3339())
                .as_deref(),
            Some("2025-03-03T17:00:00+00:00")
        );
        assert_eq!(utc("garbage"), None);
        assert_eq!(utc("D:20251399"), None);
    }

    #[test]
    fn pdf_strings() {
        assert_eq!(pdf_text_string(b"Plan"), "Plan");
        assert_eq!(pdf_text_string(b"\xfe\xff\x00P\x00\xe9"), "Pé");
        assert_eq!(pdf_text_string(b"caf\xe9"), "café");
    }

    #[test]
    fn text_threshold() {
        assert!(!has_text("  \n\x0c . "));
        assert!(has_text("abc"));
    }
}
