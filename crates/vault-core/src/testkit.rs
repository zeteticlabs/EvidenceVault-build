//! Test fixtures for this crate and (with the `testkit` feature) for other crates' tests.
//! All people, numbers and addresses are fictional (+1 555 01xx, example.com).

use std::fs;
use std::path::Path;

use chrono::{DateTime, TimeZone, Utc};

use crate::crypto::KdfParams;
use crate::hash::sha256_bytes;
use crate::model::*;

/// Cheap Argon2id parameters for tests. Never use for a real case.
pub fn fast_kdf() -> KdfParams {
    KdfParams::INSECURE_FAST_FOR_TESTS
}

/// A fixed UTC instant on 2024-03-`day` at `h:m:s`.
pub fn at(day: u32, h: u32, m: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2024, 3, day, h, m, s)
        .single()
        .expect("valid fixture time")
}

/// Bytes of the sample photo attachment.
pub const PHOTO_BYTES: &[u8] = b"\xFF\xD8\xFF\xE0fictional jpeg bytes for Alex Example";
/// Bytes of the sample photo's rendition.
pub const RENDITION_BYTES: &[u8] = b"\x89PNGfictional rendition";

fn message(
    guid: &str,
    rowid: i64,
    chat: &str,
    sender: Option<&str>,
    sent: DateTime<Utc>,
    text: &str,
) -> Message {
    Message {
        guid: guid.to_string(),
        source_rowid: rowid,
        chat_guid: Some(chat.to_string()),
        sender: sender.map(str::to_string),
        is_from_me: sender.is_none(),
        service: Service::IMessage,
        sent_utc: sent,
        delivered_utc: Some(sent + chrono::Duration::seconds(2)),
        read_utc: None,
        edited_utc: None,
        text: Some(text.to_string()),
        subject: None,
        edit_history: Vec::new(),
        unsent: false,
        unsent_parts: 0,
        unsent_utc: None,
        recently_deleted: false,
        deleted_utc: None,
        reply_to_guid: None,
        tapbacks: Vec::new(),
        attachment_guids: Vec::new(),
    }
}

/// A hand-built extraction: a 1:1 chat with Alex Example and a small group chat, with
/// tapbacks, an edited message, an unsent message, an inline reply, a stored photo (with a
/// rendition) and a missing video. Attachment files are written under `work_dir`.
pub fn sample_extraction(work_dir: &Path, record_id: &str) -> MessageExtraction {
    fs::create_dir_all(work_dir).expect("create work dir");
    let photo_path = work_dir.join("IMG_0001.JPG");
    fs::write(&photo_path, PHOTO_BYTES).expect("write photo");
    let rendition_path = work_dir.join("IMG_0001.png");
    fs::write(&rendition_path, RENDITION_BYTES).expect("write rendition");

    let alex = "+15550100";
    let sam = "sam@example.com";
    let one_to_one = "iMessage;-;+15550100";
    let group = "iMessage;+;chat-example-001";

    let mut m1 = message(
        "MSG-0001",
        101,
        one_to_one,
        Some(alex),
        at(1, 17, 0, 0),
        "Pickup is at 5:30 on Friday, don't be late.",
    );
    m1.tapbacks = vec![
        Tapback {
            from: None,
            kind: TapbackKind::Like,
            removed: false,
            at_utc: at(1, 17, 1, 0),
        },
        Tapback {
            from: None,
            kind: TapbackKind::Emoji("👍".into()),
            removed: true,
            at_utc: at(1, 17, 2, 0),
        },
    ];
    m1.read_utc = Some(at(1, 17, 0, 30));

    let mut m2 = message(
        "MSG-0002",
        102,
        one_to_one,
        None,
        at(1, 17, 5, 0),
        "OK, I'll be there at 5:45",
    );
    m2.edited_utc = Some(at(1, 17, 6, 0));
    m2.edit_history = vec![
        EditVersion {
            text: Some("OK, I'll be there at 6".into()),
            at_utc: Some(at(1, 17, 5, 0)),
        },
        EditVersion {
            text: Some("OK, I'll be there at 5:45".into()),
            at_utc: Some(at(1, 17, 6, 0)),
        },
    ];
    m2.reply_to_guid = Some("MSG-0001".into());

    let mut m3 = message("MSG-0003", 103, one_to_one, Some(alex), at(2, 9, 0, 0), "");
    m3.text = None;
    m3.unsent = true;
    m3.service = Service::Sms;

    let mut m4 = message(
        "MSG-0004",
        104,
        one_to_one,
        Some(alex),
        at(2, 9, 30, 0),
        "Here's the photo from the \"school\" event",
    );
    m4.attachment_guids = vec!["ATT-0001".into(), "ATT-0002".into()];
    m4.subject = Some("Re: café receipts".into());

    let mut m5 = message(
        "MSG-0005",
        105,
        group,
        Some(sam),
        at(3, 12, 0, 0),
        "Practice moved to Saturday.",
    );
    m5.unsent_parts = 1;
    // Same instant as m5: order must fall back to source_rowid.
    let m6 = message(
        "MSG-0006",
        106,
        group,
        None,
        at(3, 12, 0, 0),
        "Thanks Sam, noted.",
    );

    MessageExtraction {
        record: ExtractionRecord {
            id: record_id.to_string(),
            tool_name: "ios-evidence-vault".into(),
            tool_version: "0.1.0-test".into(),
            extracted_at_utc: at(10, 8, 0, 0),
            source_kind: SourceKind::IosBackup { encrypted: true },
            source_path:
                "/Users/example/Library/Application Support/MobileSync/Backup/00008101-EXAMPLE"
                    .into(),
            device: Some(DeviceInfo {
                device_name: Some("Example iPhone".into()),
                product_type: Some("iPhone16,2".into()),
                ios_version: Some("18.1".into()),
                phone_number: Some("+15550199".into()),
                ..DeviceInfo::default()
            }),
            source_files: vec![HashedFile {
                logical_path: "HomeDomain/Library/SMS/sms.db".into(),
                sha256: sha256_bytes(b"fictional sms.db"),
                size_bytes: 16,
            }],
            host: Some("macOS 27.2 arm64".into()),
            selection: Some("Alex Example and the practice group, March 2024".into()),
            notes: vec![],
        },
        handles: vec![
            Handle {
                key: alex.into(),
                raw: alex.into(),
                display_name: Some("Alex Example".into()),
                service: Some(Service::IMessage),
            },
            Handle {
                key: sam.into(),
                raw: sam.into(),
                display_name: None,
                service: Some(Service::IMessage),
            },
        ],
        chats: vec![
            Chat {
                guid: one_to_one.into(),
                display_name: None,
                participants: vec![alex.into()],
                is_group: false,
                service: Service::IMessage,
            },
            Chat {
                guid: group.into(),
                display_name: Some("Practice carpool".into()),
                participants: vec![sam.into(), alex.into()],
                is_group: true,
                service: Service::IMessage,
            },
        ],
        messages: vec![m1, m2, m3, m4, m5, m6],
        attachments: vec![
            Attachment {
                guid: "ATT-0001".into(),
                message_guid: "MSG-0004".into(),
                device_path: Some("~/Library/SMS/Attachments/ab/11/ATT-0001/IMG_0001.JPG".into()),
                transfer_name: Some("IMG_0001.JPG".into()),
                mime_type: Some("image/jpeg".into()),
                uti: Some("public.jpeg".into()),
                size_bytes: Some(PHOTO_BYTES.len() as u64),
                sha256: Some(sha256_bytes(PHOTO_BYTES)),
                local_path: Some(photo_path),
                rendition: Some(Rendition {
                    path: rendition_path,
                    mime_type: "image/png".into(),
                    sha256: sha256_bytes(RENDITION_BYTES),
                }),
                missing: false,
            },
            Attachment {
                guid: "ATT-0002".into(),
                message_guid: "MSG-0004".into(),
                device_path: Some("~/Library/SMS/Attachments/cd/22/ATT-0002/clip.MOV".into()),
                transfer_name: Some("clip.MOV".into()),
                mime_type: Some("video/quicktime".into()),
                uti: Some("com.apple.quicktime-movie".into()),
                size_bytes: Some(1234),
                sha256: None,
                local_path: None,
                rendition: None,
                missing: true,
            },
        ],
    }
}

/// Bytes of the sample PDF document.
pub const PDF_BYTES: &[u8] = b"%PDF-1.7\nfictional parenting schedule for Alex Example\n%%EOF\n";
/// Bytes of the sample email.
pub const EMAIL_BYTES: &[u8] =
    b"From: Alex Example <alex@example.com>\r\nTo: owner@example.com\r\nSubject: Spring break\r\n\r\nCan we swap the first week?\r\n";
/// Bytes of the sample screenshot.
pub const SCREENSHOT_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nfictional screenshot of a practice notice";
/// Bytes of the sample undated note.
pub const NOTE_BYTES: &[u8] = b"Exchange at the library went fine. Sam was ten minutes early.";

/// Text of the sample PDF: long enough (over 300 characters) to be cut in timeline previews.
pub const PDF_TEXT: &str = "Parenting schedule for the spring term. Alex Example picks up \
    the children at the school gate every Friday at 5:30 PM and returns them on Sunday at \
    6:00 PM. Holidays alternate each year. Either parent may ask for a swap with seven days' \
    notice in writing. Medical appointments are shared on the family calendar. This schedule \
    replaces the one dated January 5, 2024. Signed by both parties; all names are fictional.";

#[allow(clippy::too_many_arguments)]
fn sample_document(
    work_dir: &Path,
    id: &str,
    file: &str,
    bytes: Option<&[u8]>,
    kind: DocumentKind,
    title: &str,
    text: Option<&str>,
    date: Option<(DateTime<Utc>, DateSource)>,
) -> Document {
    let local_path = bytes.map(|b| {
        let path = work_dir.join(file);
        fs::write(&path, b).expect("write sample document");
        path
    });
    let content = bytes.unwrap_or(file.as_bytes());
    Document {
        id: id.to_string(),
        sha256: sha256_bytes(content),
        size_bytes: content.len() as u64,
        original_name: file.to_string(),
        original_path: format!("/Users/example/Documents/Case/{file}"),
        kind,
        mime_type: None,
        title: title.to_string(),
        text: text.map(str::to_string),
        text_method: if text.is_some() {
            TextMethod::Embedded
        } else {
            TextMethod::None
        },
        document_date_utc: date.as_ref().map(|(d, _)| *d),
        date_source: date.map(|(_, s)| s),
        detected_dates: Vec::new(),
        email: None,
        page_count: None,
        local_path,
        notes: Vec::new(),
    }
}

/// A hand-built document import (the shape `ingest-docs` produces): a dated PDF with a long
/// text layer, an email sent at the same instant as sample message `MSG-0001`, an OCR'd
/// screenshot at the same instant as `MSG-0005`/`MSG-0006`, an undated note, and a CSV whose
/// bytes were not given. Files are written under `work_dir`. Ids are `DOC-PDF`, `DOC-EMAIL`,
/// `DOC-SHOT`, `DOC-NOTE`, `DOC-CSV`.
pub fn sample_document_import(work_dir: &Path, record_id: &str) -> DocumentImport {
    fs::create_dir_all(work_dir).expect("create work dir");
    let mut pdf = sample_document(
        work_dir,
        "DOC-PDF",
        "parenting-schedule.pdf",
        Some(PDF_BYTES),
        DocumentKind::Pdf,
        "Parenting schedule",
        Some(PDF_TEXT),
        Some((at(2, 10, 0, 0), DateSource::PdfMetadata)),
    );
    pdf.mime_type = Some("application/pdf".into());
    pdf.page_count = Some(2);
    pdf.detected_dates = vec![DetectedDate {
        date: chrono::NaiveDate::from_ymd_opt(2024, 1, 5).expect("valid date"),
        snippet: "replaces the one dated January 5, 2024".into(),
    }];

    let mut email = sample_document(
        work_dir,
        "DOC-EMAIL",
        "spring-break.eml",
        Some(EMAIL_BYTES),
        DocumentKind::Email,
        "Spring break",
        Some("Can we swap the first week?"),
        Some((at(1, 17, 0, 0), DateSource::EmailHeader)),
    );
    email.mime_type = Some("message/rfc822".into());
    email.email = Some(EmailMeta {
        from: Some("Alex Example <alex@example.com>".into()),
        to: vec!["owner@example.com".into()],
        cc: Vec::new(),
        subject: Some("Spring break".into()),
        message_id: Some("<fictional-0001@example.com>".into()),
        attachment_names: vec!["calendar.ics".into()],
    });

    let mut shot = sample_document(
        work_dir,
        "DOC-SHOT",
        "IMG_2001.PNG",
        Some(SCREENSHOT_BYTES),
        DocumentKind::Image,
        "IMG_2001",
        Some("Soccer practice moved to the north field"),
        Some((at(3, 12, 0, 0), DateSource::Exif)),
    );
    shot.text_method = TextMethod::Ocr {
        engine: "Apple Vision".into(),
    };

    let mut note = sample_document(
        work_dir,
        "DOC-NOTE",
        "exchange-notes.txt",
        Some(NOTE_BYTES),
        DocumentKind::Text,
        "exchange-notes",
        Some(std::str::from_utf8(NOTE_BYTES).expect("utf-8 note")),
        None,
    );
    note.notes = vec!["no date found".into()];

    let csv = sample_document(
        work_dir,
        "DOC-CSV",
        "expenses.csv",
        None,
        DocumentKind::Csv,
        "expenses",
        Some("date,item,amount\n2024-03-04,school shoes,40.00"),
        Some((at(4, 0, 0, 0), DateSource::DetectedInText)),
    );

    DocumentImport {
        record: ExtractionRecord {
            id: record_id.to_string(),
            tool_name: "ios-evidence-vault".into(),
            tool_version: "0.2.0-test".into(),
            extracted_at_utc: at(10, 9, 0, 0),
            source_kind: SourceKind::ImportedFiles,
            source_path: "/Users/example/Documents/Case".into(),
            device: None,
            source_files: vec![HashedFile {
                logical_path: "/Users/example/Documents/Case/parenting-schedule.pdf".into(),
                sha256: sha256_bytes(PDF_BYTES),
                size_bytes: PDF_BYTES.len() as u64,
            }],
            host: Some("macOS 27.2 arm64".into()),
            selection: Some("5 files from the Case folder".into()),
            notes: vec![],
        },
        documents: vec![pdf, email, shot, note, csv],
    }
}

/// Runs raw SQL on an unlocked vault, for tests that tamper with rows on purpose (to check
/// that `verify()` notices). Never call this outside tests.
pub fn tamper(vault: &crate::Vault, sql: &str) {
    vault.conn.execute_batch(sql).expect("tamper sql");
}
