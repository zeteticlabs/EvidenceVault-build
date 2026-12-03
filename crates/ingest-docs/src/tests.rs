//! End-to-end tests over the testkit's fictional samples.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use chrono::{DateTime, NaiveDate, Utc};
use vault_core::hash::{sha256_bytes, sha256_file};
use vault_core::{DateSource, Document, DocumentImport, DocumentKind, SourceKind, TextMethod};

use crate::testkit::{self, OCR_SAMPLE_PNG};
use crate::{DocError, DocOptions, DocProgress, DocStage, import_paths, ocr};

fn opts() -> DocOptions {
    DocOptions {
        timezone: Some(chrono_tz::UTC),
        ..DocOptions::default()
    }
}

fn import(paths: &[PathBuf], opts: &DocOptions, work: &Path) -> DocumentImport {
    import_paths(paths, opts, work, &|_| {}).expect("import works")
}

fn by_name<'a>(import: &'a DocumentImport, name: &str) -> &'a Document {
    import
        .documents
        .iter()
        .find(|d| d.original_name == name)
        .unwrap_or_else(|| panic!("no document named {name}"))
}

fn utc(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn has_detected(doc: &Document, date: NaiveDate) -> bool {
    doc.detected_dates.iter().any(|d| d.date == date)
}

/// Lower-cased with whitespace collapsed, for comparing OCR output.
fn squash(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[test]
fn imports_every_kind_from_a_folder() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let samples = testkit::write_samples(src.path()).unwrap();
    let result = import(&[src.path().to_path_buf()], &opts(), work.path());

    assert_eq!(result.record.source_kind, SourceKind::ImportedFiles);
    assert_eq!(result.record.source_files.len(), 9);
    assert!(result.record.notes.is_empty(), "{:?}", result.record.notes);
    // 9 files, the mbox gives 3 messages.
    assert_eq!(result.documents.len(), 11);

    // Every whole-file document is hashed from its original bytes.
    for doc in &result.documents {
        if doc.original_path.contains('#') {
            continue;
        }
        let (sha, size) = sha256_file(Path::new(&doc.original_path)).unwrap();
        assert_eq!(doc.sha256, sha, "{}", doc.original_name);
        assert_eq!(doc.size_bytes, size);
        assert_eq!(
            doc.local_path.as_deref(),
            Some(Path::new(&doc.original_path))
        );
    }

    // Text PDF.
    let pdf = by_name(&result, "parenting-schedule.pdf");
    assert_eq!(pdf.kind, DocumentKind::Pdf);
    assert_eq!(pdf.page_count, Some(1));
    assert_eq!(pdf.title, "Parenting Time Schedule");
    assert_eq!(pdf.text_method, TextMethod::Embedded);
    assert!(
        pdf.text
            .as_deref()
            .unwrap()
            .contains("Example Elementary School")
    );
    assert_eq!(pdf.date_source, Some(DateSource::PdfMetadata));
    assert_eq!(pdf.document_date_utc, Some(utc("2025-03-01T15:00:00Z")));
    assert!(has_detected(pdf, day(2025, 3, 14)));
    assert_eq!(pdf.mime_type.as_deref(), Some("application/pdf"));

    // Email.
    let eml = by_name(&result, "pickup.eml");
    assert_eq!(eml.kind, DocumentKind::Email);
    assert_eq!(eml.title, "Pickup on Friday");
    let meta = eml.email.as_ref().unwrap();
    assert_eq!(
        meta.from.as_deref(),
        Some("Alex Example <alex@example.com>")
    );
    assert_eq!(meta.to, vec!["Jordan Sample <jordan@example.com>"]);
    assert_eq!(meta.cc, vec!["Casey Placeholder <casey@example.com>"]);
    assert_eq!(meta.message_id.as_deref(), Some("pickup-0001@example.com"));
    assert_eq!(meta.attachment_names, vec!["schedule.pdf"]);
    assert_eq!(eml.date_source, Some(DateSource::EmailHeader));
    assert_eq!(eml.document_date_utc, Some(utc("2025-03-03T14:15:00Z")));
    let body = eml.text.as_deref().unwrap();
    assert!(body.contains("pick the kids up on Friday"));
    assert!(!body.contains("JVBERi0"), "attachment bytes are not text");
    assert!(has_detected(eml, day(2025, 3, 7)));

    // Word.
    let docx = by_name(&result, "holiday-schedule.docx");
    assert_eq!(docx.kind, DocumentKind::Docx);
    assert_eq!(docx.title, "Holiday schedule");
    assert_eq!(docx.text_method, TextMethod::Embedded);
    assert!(docx.text.as_deref().unwrap().contains("Spring break"));
    assert_eq!(docx.date_source, Some(DateSource::DetectedInText));
    assert_eq!(docx.document_date_utc, Some(utc("2025-04-14T12:00:00Z")));

    // CSV, Markdown, text.
    let csv = by_name(&result, "expenses.csv");
    assert_eq!(csv.kind, DocumentKind::Csv);
    assert_eq!(csv.title, "expenses");
    assert_eq!(csv.document_date_utc, Some(utc("2025-03-01T12:00:00Z")));
    let md = by_name(&result, "journal.md");
    assert_eq!(md.kind, DocumentKind::Markdown);
    assert_eq!(md.date_source, Some(DateSource::DetectedInText));
    assert!(has_detected(md, day(2025, 3, 10)));
    let txt = by_name(&result, "call-log.txt");
    assert_eq!(txt.kind, DocumentKind::Text);
    // "3/5/25" can be read two ways: listed, noted, but not used as the document date.
    assert!(has_detected(txt, day(2025, 3, 5)));
    assert!(
        txt.notes
            .iter()
            .any(|n| n.contains("3/5/25") && n.contains("two ways"))
    );
    assert_eq!(txt.date_source, Some(DateSource::FileModified));

    // Picture: EXIF date always; OCR text where the platform has OCR.
    let image = by_name(&result, "whiteboard.png");
    assert_eq!(image.kind, DocumentKind::Image);
    assert_eq!(image.date_source, Some(DateSource::Exif));
    assert_eq!(image.document_date_utc, Some(utc("2025-03-03T14:15:00Z")));
    let scanned = by_name(&result, "scanned-note.pdf");
    assert_eq!(scanned.page_count, Some(1));
    if cfg!(target_os = "macos") {
        let engine = TextMethod::Ocr {
            engine: "Apple Vision".to_string(),
        };
        assert_eq!(image.text_method, engine);
        assert!(squash(image.text.as_deref().unwrap()).contains("alex example"));
        assert_eq!(scanned.text_method, engine, "{:?}", scanned.notes);
        let text = squash(scanned.text.as_deref().unwrap());
        assert!(text.contains("pickup moved to saturday"), "{text}");
        // No PDF metadata: the date comes from the words on the page.
        assert_eq!(scanned.date_source, Some(DateSource::DetectedInText));
        assert_eq!(scanned.document_date_utc, Some(utc("2025-03-03T12:00:00Z")));
    } else if ocr::engine_name().is_none() {
        assert_eq!(image.text_method, TextMethod::None);
        assert!(
            image
                .notes
                .iter()
                .any(|n| n.contains("cannot be read on this computer"))
        );
    }

    // Mailbox: one document per message.
    let mbox_bytes = std::fs::read(&samples.mbox).unwrap();
    let messages: Vec<&Document> = result
        .documents
        .iter()
        .filter(|d| d.original_path.contains("inbox.mbox#"))
        .collect();
    assert_eq!(messages.len(), 3);
    let titles: Vec<&str> = messages.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(
        titles,
        ["Weekend plans", "Re: Weekend plans", "inbox message 3"]
    );
    for (i, msg) in messages.iter().enumerate() {
        assert!(
            msg.original_path
                .ends_with(&format!("inbox.mbox#{}", i + 1))
        );
        assert_eq!(msg.date_source, Some(DateSource::EmailHeader));
        let copy = msg.local_path.as_ref().unwrap();
        assert!(
            copy.starts_with(work.path()),
            "copies go to the work folder"
        );
        let raw = std::fs::read(copy).unwrap();
        assert_eq!(sha256_bytes(&raw), msg.sha256);
        assert_eq!(raw.len() as u64, msg.size_bytes);
        // The stored bytes are exactly a slice of the mailbox.
        assert!(mbox_bytes.windows(raw.len()).any(|w| w == raw.as_slice()));
    }
    let html = messages[1].text.as_deref().unwrap();
    assert!(
        html.contains("Pickup at noon") && !html.contains("<b>"),
        "{html}"
    );
    let third = messages[2].text.as_deref().unwrap();
    assert!(
        third.contains("\nFrom the school office"),
        "mboxrd quoting undone: {third}"
    );
    assert!(has_detected(messages[2], day(2025, 3, 12)));
}

#[cfg(target_os = "macos")]
#[test]
fn apple_vision_reads_the_rendered_words_back() {
    let text = ocr::recognize_image(OCR_SAMPLE_PNG).expect("Vision runs");
    let got = squash(&text);
    for line in testkit::OCR_SAMPLE_LINES {
        assert!(got.contains(&squash(line)), "missing {line:?} in {text:?}");
    }
}

/// Windows OCR smoke test. The CI runner installs the en-US OCR language and sets
/// `EV_REQUIRE_OCR=1`, so there a missing engine fails instead of skipping.
#[cfg(windows)]
#[test]
fn windows_ocr_reads_the_rendered_words_back() {
    if ocr::engine_name().is_none() {
        assert!(
            std::env::var_os("EV_REQUIRE_OCR").is_none(),
            "no Windows OCR language is installed"
        );
        return;
    }
    let text = ocr::recognize_image(OCR_SAMPLE_PNG).expect("Windows OCR runs");
    let got = squash(&text);
    for line in testkit::OCR_SAMPLE_LINES {
        assert!(got.contains(&squash(line)), "missing {line:?} in {text:?}");
    }
    // A scanned PDF page is rendered by Windows.Data.Pdf and read the same way.
    let pdf = testkit::scanned_pdf(OCR_SAMPLE_PNG).unwrap();
    let result = ocr::recognize_pdf(&pdf, None, 10, &mut |_, _| true).expect("PDF opens");
    assert_eq!(result.page_count, 1);
    let (page, text) = &result.pages[0];
    assert_eq!(*page, 1);
    assert!(squash(text.as_ref().unwrap()).contains("alex example"));
}

#[cfg(target_os = "macos")]
#[test]
fn scanned_pdf_pages_are_rendered_and_read_with_progress() {
    let pdf = testkit::scanned_pdf(OCR_SAMPLE_PNG).unwrap();
    let mut calls = Vec::new();
    let result = ocr::recognize_pdf(&pdf, None, 10, &mut |done, total| {
        calls.push((done, total));
        true
    })
    .expect("CoreGraphics opens the PDF");
    assert_eq!(result.page_count, 1);
    assert_eq!(calls, vec![(0, 1)]);
    let (page, text) = &result.pages[0];
    assert_eq!(*page, 1);
    assert!(squash(text.as_ref().unwrap()).contains("alex example"));
}

#[test]
fn ocr_progress_is_reported_for_scanned_pdfs() {
    if ocr::engine_name().is_none() {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let path = src.path().join("scan.pdf");
    std::fs::write(&path, testkit::scanned_pdf(OCR_SAMPLE_PNG).unwrap()).unwrap();
    let events = RefCell::new(Vec::<DocProgress>::new());
    import_paths(&[path], &opts(), work.path(), &|p| {
        events.borrow_mut().push(p)
    })
    .unwrap();
    let stages: Vec<DocStage> = events.into_inner().into_iter().map(|p| p.stage).collect();
    assert_eq!(
        stages,
        vec![
            DocStage::Reading,
            DocStage::Ocr { page: 1, pages: 1 },
            DocStage::Finished { documents: 1 }
        ]
    );
}

#[test]
fn pdf_pages_without_text_are_read_by_ocr_one_by_one() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let path = src.path().join("mixed.pdf");
    let pdf = testkit::pdf_with_pages(
        &[
            testkit::SamplePage::Text(&["Typed page about the exchange on 2025-02-01"]),
            testkit::SamplePage::Picture(OCR_SAMPLE_PNG),
            testkit::SamplePage::Text(&["Last typed page"]),
        ],
        "",
        None,
    )
    .unwrap();
    std::fs::write(&path, pdf).unwrap();
    let events = RefCell::new(Vec::<DocProgress>::new());
    let result = import_paths(&[path], &opts(), work.path(), &|p| {
        events.borrow_mut().push(p)
    })
    .unwrap();
    let doc = &result.documents[0];
    assert_eq!(doc.page_count, Some(3));
    assert_eq!(
        doc.text_method,
        TextMethod::Embedded,
        "pages with a text layer keep it"
    );
    let text = doc.text.as_deref().unwrap();
    assert!(text.starts_with("Typed page"), "{text}");
    assert!(text.trim_end().ends_with("Last typed page"), "{text}");
    assert_eq!(doc.date_source, Some(DateSource::DetectedInText));
    assert_eq!(doc.document_date_utc, Some(utc("2025-02-01T12:00:00Z")));
    if ocr::engine_name().is_some() {
        assert!(
            squash(text).contains("alex example"),
            "page 2 read by OCR: {text}"
        );
        assert!(
            doc.notes
                .iter()
                .any(|n| n.starts_with("Page 2 had no text layer and was read by OCR (")),
            "{:?}",
            doc.notes
        );
        let ocr_pages: Vec<DocStage> = events
            .into_inner()
            .into_iter()
            .map(|e| e.stage)
            .filter(|s| matches!(s, DocStage::Ocr { .. }))
            .collect();
        assert_eq!(
            ocr_pages,
            vec![DocStage::Ocr { page: 1, pages: 1 }],
            "only page 2 is OCR'd"
        );
    }
}

#[test]
fn corrupt_pdf_gives_a_note_not_a_crash() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let garbage = src.path().join("damaged.pdf");
    std::fs::write(
        &garbage,
        b"%PDF-1.7\n1 0 obj << /Type /Catalog >> broken stream \x00\xff",
    )
    .unwrap();
    let full = testkit::text_pdf("Cut short", None, &["Alex Example"]).unwrap();
    let truncated = src.path().join("truncated.pdf");
    std::fs::write(&truncated, &full[..full.len() / 2]).unwrap();
    let not_pdf = src.path().join("renamed.pdf");
    std::fs::write(&not_pdf, b"this is a text file with the wrong name").unwrap();

    let result = import(&[src.path().to_path_buf()], &opts(), work.path());
    assert_eq!(
        result.documents.len(),
        3,
        "damaged files are still kept as documents"
    );
    for name in ["damaged.pdf", "renamed.pdf"] {
        let doc = by_name(&result, name);
        assert_eq!(doc.kind, DocumentKind::Pdf);
        assert!(
            doc.notes.iter().any(|n| n.contains("could not be read")),
            "{name}: {:?}",
            doc.notes
        );
        assert_eq!(doc.text, None);
        assert_eq!(doc.text_method, TextMethod::None);
        assert_eq!(doc.date_source, Some(DateSource::FileModified));
    }
    // A truncated PDF may or may not be partly readable; it must simply not crash.
    let cut = by_name(&result, "truncated.pdf");
    assert_eq!(cut.sha256, sha256_bytes(&full[..full.len() / 2]));
}

#[test]
fn source_files_are_unchanged_by_an_import() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    testkit::write_samples(src.path()).unwrap();
    let snapshot = |dir: &Path| {
        let mut entries: Vec<(String, String, u64, std::time::SystemTime)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| {
                let path = e.unwrap().path();
                let (sha, size) = sha256_file(&path).unwrap();
                let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
                (path.display().to_string(), sha.0, size, modified)
            })
            .collect();
        entries.sort();
        entries
    };
    let before = snapshot(src.path());
    let result = import(&[src.path().to_path_buf()], &opts(), work.path());
    assert_eq!(result.documents.len(), 11);
    assert_eq!(
        snapshot(src.path()),
        before,
        "hashes, sizes, times and file list unchanged"
    );
}

#[test]
fn hidden_files_bundles_and_unsupported_files() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let root = src.path();
    std::fs::write(root.join(".hidden.txt"), "secret 2025-01-01").unwrap();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/notes.txt"), "x").unwrap();
    std::fs::create_dir_all(root.join("Tool.app/Contents")).unwrap();
    std::fs::write(root.join("Tool.app/Contents/readme.txt"), "x").unwrap();
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/kept.txt"), "kept on 2025-02-02").unwrap();
    std::fs::write(root.join("old.doc"), b"\xd0\xcf\x11\xe0").unwrap();
    std::fs::write(root.join("Thumbs.db"), b"x").unwrap();

    let result = import(&[root.to_path_buf()], &opts(), work.path());
    let names: Vec<&str> = result
        .documents
        .iter()
        .map(|d| d.original_name.as_str())
        .collect();
    assert_eq!(names, ["kept.txt"]);
    let notes = result.record.notes.join("\n");
    assert!(
        notes.contains("old.doc") && notes.contains("not supported"),
        "{notes}"
    );
    assert!(notes.contains("Tool.app"), "{notes}");
    assert!(!notes.contains("hidden"), "{notes}");
    assert!(!notes.contains("Thumbs.db"), "{notes}");
}

#[test]
fn a_file_chosen_twice_is_read_once_and_missing_paths_are_noted() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("note.md");
    std::fs::write(&file, "# Note\n\nMarch 3, 2025").unwrap();
    let missing = src.path().join("gone.pdf");
    let result = import(
        &[src.path().to_path_buf(), file.clone(), missing.clone()],
        &opts(),
        work.path(),
    );
    assert_eq!(result.documents.len(), 1);
    assert!(result.record.notes.iter().any(|n| n.contains("gone.pdf")));
    assert_eq!(result.record.source_files.len(), 1);
}

#[test]
fn ambiguous_dates_follow_the_day_first_option() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("text.txt");
    std::fs::write(&file, "Sent 03/04/25 at noon.").unwrap();

    let us = import(std::slice::from_ref(&file), &opts(), work.path());
    let doc = &us.documents[0];
    assert_eq!(doc.detected_dates[0].date, day(2025, 3, 4));
    assert!(
        doc.notes
            .iter()
            .any(|n| n.contains("03/04/25 was read as March 4, 2025"))
    );
    assert_eq!(doc.date_source, Some(DateSource::FileModified));

    let day_first = DocOptions {
        day_first: true,
        ..opts()
    };
    let eu = import(&[file], &day_first, work.path());
    assert_eq!(eu.documents[0].detected_dates[0].date, day(2025, 4, 3));
}

#[test]
fn ocr_can_be_turned_off() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("photo.png");
    std::fs::write(&file, OCR_SAMPLE_PNG).unwrap();
    let off = DocOptions {
        ocr: false,
        ..opts()
    };
    let result = import(&[file], &off, work.path());
    let doc = &result.documents[0];
    assert_eq!(doc.text, None);
    assert_eq!(doc.text_method, TextMethod::None);
    assert!(doc.notes.iter().any(|n| n.contains("turned off")));
}

#[test]
fn picture_without_exif_takes_its_date_from_ocr_text() {
    if ocr::engine_name().is_none() {
        return;
    }
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("screenshot.png");
    std::fs::write(&file, OCR_SAMPLE_PNG).unwrap();
    let result = import(&[file], &opts(), work.path());
    let doc = &result.documents[0];
    assert_eq!(
        doc.date_source,
        Some(DateSource::DetectedInText),
        "{:?}",
        doc.text
    );
    assert_eq!(doc.document_date_utc, Some(utc("2025-03-03T12:00:00Z")));
}

#[test]
fn large_files_are_skipped_with_a_note() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("big.txt");
    std::fs::write(&file, "x".repeat(2048)).unwrap();
    let small = DocOptions {
        max_file_bytes: 1024,
        ..opts()
    };
    let result = import(&[file], &small, work.path());
    assert!(result.documents.is_empty());
    assert!(result.record.notes[0].contains("big.txt"));
}

#[test]
fn cancel_stops_the_import() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    testkit::write_samples(src.path()).unwrap();
    let flag = Arc::new(AtomicBool::new(true));
    let cancelled = DocOptions {
        cancel: Some(flag),
        ..opts()
    };
    let err = import_paths(
        &[src.path().to_path_buf()],
        &cancelled,
        work.path(),
        &|_| {},
    );
    assert!(matches!(err, Err(DocError::Cancelled)));
}

#[test]
fn progress_counts_every_file() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    testkit::write_samples(src.path()).unwrap();
    std::fs::write(src.path().join("unknown.xyz"), "?").unwrap();
    let events = RefCell::new(Vec::<DocProgress>::new());
    let no_ocr = DocOptions {
        ocr: false,
        ..opts()
    };
    import_paths(&[src.path().to_path_buf()], &no_ocr, work.path(), &|p| {
        events.borrow_mut().push(p)
    })
    .unwrap();
    let events = events.into_inner();
    let last = events.last().unwrap();
    assert_eq!((last.done, last.total), (10, 10));
    let finished = events
        .iter()
        .filter(|e| matches!(e.stage, DocStage::Finished { .. }))
        .count();
    let skipped = events
        .iter()
        .filter(|e| matches!(e.stage, DocStage::Skipped { .. }))
        .count();
    assert_eq!((finished, skipped), (9, 1));
    let json = serde_json::to_value(&events[0]).unwrap();
    assert_eq!(json["stage"], "reading", "{json}");
    assert_eq!(json["total"], 10, "{json}");
    let back: DocProgress = serde_json::from_value(json).unwrap();
    assert_eq!(back, events[0]);
}

#[test]
fn nothing_chosen_is_an_error() {
    let work = tempfile::tempdir().unwrap();
    assert!(matches!(
        import_paths(&[], &opts(), work.path(), &|_| {}),
        Err(DocError::NoPaths)
    ));
}

#[test]
fn import_serializes_for_the_app() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let samples = testkit::write_samples(src.path()).unwrap();
    let result = import(&[samples.eml, samples.csv], &opts(), work.path());
    let json = serde_json::to_string(&result).unwrap();
    let back: DocumentImport = serde_json::from_str(&json).unwrap();
    assert_eq!(back, result);
}

// ------------------------------------------------------------------ review round 2

const OWNER_ONLY_PDF: &[u8] = include_bytes!("../testdata/encrypted-owner-only.pdf");
const USER_PASSWORD_PDF: &[u8] = include_bytes!("../testdata/encrypted-user-password.pdf");

#[test]
fn encrypted_pdf_that_opens_without_a_password_is_read() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("statement.pdf");
    std::fs::write(&file, OWNER_ONLY_PDF).unwrap();
    let result = import(&[file], &opts(), work.path());
    let doc = &result.documents[0];
    let Some(facts) = ocr::pdf_facts(OWNER_ONLY_PDF) else {
        // No platform reader here opens this encryption (Windows.Data.Pdf does not): the file
        // is still kept, and the note says this computer could not open it.
        assert!(
            doc.notes
                .iter()
                .any(|n| n.contains("could not open without the password")),
            "{:?}",
            doc.notes
        );
        return;
    };
    assert!(
        doc.notes
            .iter()
            .any(|n| n.contains("opens without a password")),
        "{:?}",
        doc.notes
    );
    assert_eq!(doc.page_count, Some(3));
    if facts.title.is_some() {
        // macOS's reader also gives the document info (Windows.Data.Pdf does not).
        assert_eq!(doc.title, "Parenting plan");
        assert_eq!(doc.date_source, Some(DateSource::PdfMetadata));
        assert_eq!(doc.document_date_utc, Some(utc("2025-03-03T14:15:00Z")));
    }
    if ocr::engine_name().is_some() {
        let text = squash(doc.text.as_deref().unwrap_or_default());
        assert!(text.contains("pickup schedule"), "{text}");
        assert!(matches!(doc.text_method, TextMethod::Ocr { .. }));
    }
}

#[test]
fn pdf_that_needs_a_password_says_so() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let file = src.path().join("locked.pdf");
    std::fs::write(&file, USER_PASSWORD_PDF).unwrap();
    let result = import(&[file], &opts(), work.path());
    let doc = &result.documents[0];
    assert_eq!(doc.text, None);
    assert!(
        doc.notes
            .iter()
            .any(|n| n.contains("protected by a password") || n.contains("without the password")),
        "{:?}",
        doc.notes
    );
    assert_eq!(doc.date_source, Some(DateSource::FileModified));
}

#[test]
fn implausible_pdf_and_photo_dates_are_not_used() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    for (name, date) in [
        ("year0.pdf", "D:00000101000000Z"),
        ("y1601.pdf", "D:16010101000000Z"),
    ] {
        let pdf =
            testkit::text_pdf("Odd", Some(date), &["Odd metadata, no date in the text"]).unwrap();
        std::fs::write(src.path().join(name), pdf).unwrap();
    }
    let good = testkit::text_pdf("Fine", Some("D:20250303091500Z"), &["A plain page"]).unwrap();
    std::fs::write(src.path().join("good.pdf"), good).unwrap();
    let photo = testkit::png_with_exif_date(OCR_SAMPLE_PNG, "1601:01:01 00:00:00", None).unwrap();
    std::fs::write(src.path().join("photo.png"), photo).unwrap();
    let mut o = opts();
    o.ocr = false;
    let result = import(&[src.path().to_path_buf()], &o, work.path());
    for name in ["year0.pdf", "y1601.pdf", "photo.png"] {
        let doc = by_name(&result, name);
        assert_ne!(doc.date_source, Some(DateSource::PdfMetadata), "{name}");
        assert_ne!(doc.date_source, Some(DateSource::Exif), "{name}");
        assert!(
            doc.document_date_utc
                .is_some_and(|d| d > utc("1980-01-02T00:00:00Z")),
            "{name}: {:?}",
            doc.document_date_utc
        );
        assert!(
            doc.notes.iter().any(|n| n.contains("not a plausible date")),
            "{name}: {:?}",
            doc.notes
        );
    }
    let good = by_name(&result, "good.pdf");
    assert_eq!(good.date_source, Some(DateSource::PdfMetadata));
    assert_eq!(good.document_date_utc, Some(utc("2025-03-03T09:15:00Z")));
}

#[test]
fn apple_mail_mailbox_export_folder_is_read_as_one_mailbox() {
    let src = tempfile::tempdir().unwrap();
    let work = tempfile::tempdir().unwrap();
    let folder = src.path().join("Kids.mbox");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("mbox"), testkit::SAMPLE_MBOX).unwrap();
    std::fs::write(folder.join("table_of_contents"), b"\x00\x01binary index").unwrap();
    std::fs::write(folder.join("Info.plist"), b"<plist/>").unwrap();
    let mut o = opts();
    o.ocr = false;
    // Dropped as the folder itself, and found inside a chosen folder.
    for chosen in [folder.clone(), src.path().to_path_buf()] {
        let result = import(&[chosen], &o, work.path());
        assert_eq!(result.documents.len(), 3, "{:?}", result.record.notes);
        assert!(
            result
                .record
                .notes
                .iter()
                .all(|n| !n.contains("Not imported")),
            "{:?}",
            result.record.notes
        );
        assert_eq!(result.documents[0].original_name, "Kids.mbox #1");
        assert!(
            result
                .documents
                .iter()
                .all(|d| d.kind == DocumentKind::Email)
        );
    }
    // A loose extensionless file that is an mbox is recognised too.
    let loose = src.path().join("exported-mail");
    std::fs::write(&loose, testkit::SAMPLE_MBOX).unwrap();
    let result = import(&[loose], &o, work.path());
    assert_eq!(result.documents.len(), 3);
}
