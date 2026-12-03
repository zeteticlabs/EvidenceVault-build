//! Fictional sample data for tests and demos (feature `testkit`).
//!
//! Every name, number and address here is made up: people are "Alex Example" and
//! "Jordan Sample", numbers are in the +1 555 01xx range, emails use example.com.

use std::collections::HashMap;

use chrono::{DateTime, Duration, TimeZone, Utc};
use vault_core::hash::sha256_bytes;
use vault_core::model::{
    Attachment, Chat, DateSource, DetectedDate, DeviceInfo, Document, DocumentKind, EditVersion,
    EmailMeta, ExtractionRecord, Handle, HashedFile, Message, Rendition, Service, Sha256Hex,
    SourceKind, Tapback, TapbackKind, TextMethod,
};

use crate::{
    ExhibitExtras, ExportRequest, PacketMessage, PacketRole, TaggedPacket, TranscriptInput,
};

/// Handle key of the fictional co-parent.
pub const ALEX: &str = "+15550101";
/// Handle key of the fictional second contact (an email Apple ID).
pub const JORDAN: &str = "jordan.sample@example.com";
/// Chat GUID of the one-to-one conversation with Alex.
pub const CHAT_ALEX: &str = "iMessage;-;+15550101";

/// A fixed export time, so outputs are reproducible.
pub fn export_time() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 30, 18, 0, 0)
        .single()
        .unwrap_or_default()
}

/// A request for the sample exhibit (time zone America/Los_Angeles, image appendix on).
pub fn sample_request() -> ExportRequest {
    let mut req = ExportRequest::new(
        "In re the Marriage of Example (fictional sample)",
        "A",
        chrono_tz::America::Los_Angeles,
        export_time(),
    );
    req.title = Some("Messages with Alex Example, March 2025 (fictional data)".into());
    req.context_note = Some(
        "Sample exhibit built from made-up data to show the layout. No real person or \
         device is described."
            .into(),
    );
    req.include_image_appendix = true;
    req
}

/// A small RGB PNG (stored, uncompressed deflate) with a simple drawing: sky, sun, grass.
pub fn fictional_png(width: u32, height: u32) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend(&body);
        out.extend(crc32(&body).to_be_bytes());
    }

    let mut raw = Vec::with_capacity(((width * 3 + 1) * height) as usize);
    for y in 0..height {
        raw.push(0); // filter: none
        for x in 0..width {
            let (fx, fy) = (x as f32 / width as f32, y as f32 / height as f32);
            let (dx, dy) = (fx - 0.75, fy - 0.28);
            let pixel = if dx * dx + dy * dy < 0.012 {
                [250, 204, 72]
            } else if fy > 0.68 {
                [74, 140 + (fx * 40.0) as u8, 70]
            } else {
                [120 + (fy * 80.0) as u8, 170 + (fy * 50.0) as u8, 230]
            };
            raw.extend(pixel);
        }
    }

    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(u8::from(i + 1 == blocks.len()));
        let len = block.len() as u16;
        zlib.extend(len.to_le_bytes());
        zlib.extend((!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend(((b << 16) | a).to_be_bytes());

    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);

    let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// Fictional blob store: SHA-256 to bytes.
pub type BlobMap = HashMap<Sha256Hex, Vec<u8>>;

/// A loader closure over a [`BlobMap`], shaped like the one `render_transcript_pdf` takes.
pub fn loader(blobs: &BlobMap) -> impl Fn(&Sha256Hex) -> Option<Vec<u8>> + '_ {
    move |hash| blobs.get(hash).cloned()
}

fn at(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
    // March 2025, given in UTC (Los Angeles is UTC-8 until March 9, then UTC-7).
    Utc.with_ymd_and_hms(2025, 3, day, hour, minute, 0)
        .single()
        .unwrap_or_default()
}

fn handles() -> Vec<Handle> {
    vec![
        Handle {
            key: ALEX.into(),
            raw: ALEX.into(),
            display_name: Some("Alex Example".into()),
            service: Some(Service::IMessage),
        },
        Handle {
            key: JORDAN.into(),
            raw: JORDAN.into(),
            display_name: Some("Jordan Sample".into()),
            service: Some(Service::IMessage),
        },
        Handle {
            key: "+15550188".into(),
            raw: "+15550188".into(),
            display_name: None,
            service: Some(Service::Sms),
        },
    ]
}

fn record() -> ExtractionRecord {
    let hash = |s: &str| sha256_bytes(s.as_bytes());
    ExtractionRecord {
        id: "6f1c2b9e-0000-4000-8000-000000000001".into(),
        tool_name: "iOS Evidence Vault".into(),
        tool_version: "0.1.0".into(),
        extracted_at_utc: Utc
            .with_ymd_and_hms(2026, 11, 29, 21, 15, 0)
            .single()
            .unwrap_or_default(),
        source_kind: SourceKind::IosBackup { encrypted: true },
        source_path:
            "/Users/example/Library/Application Support/MobileSync/Backup/00008110-EXAMPLE".into(),
        device: Some(DeviceInfo {
            device_name: Some("Example iPhone".into()),
            product_type: Some("iPhone16,2".into()),
            ios_version: Some("18.1".into()),
            build_version: Some("22B83".into()),
            serial_number: Some("EXAMPLE0SERIAL".into()),
            udid: Some("00008110-000000000EXAMPLE".into()),
            phone_number: Some("+1 555 0100".into()),
            last_backup_utc: Some(
                Utc.with_ymd_and_hms(2026, 11, 29, 20, 40, 0)
                    .single()
                    .unwrap_or_default(),
            ),
        }),
        source_files: vec![
            HashedFile {
                logical_path: "Manifest.db (on disk, encrypted)".into(),
                sha256: hash("fictional manifest ciphertext"),
                size_bytes: 1_843_200,
            },
            HashedFile {
                logical_path: "Manifest.db (decrypted)".into(),
                sha256: hash("fictional manifest plaintext"),
                size_bytes: 1_843_184,
            },
            HashedFile {
                logical_path: "HomeDomain/Library/SMS/sms.db".into(),
                sha256: hash("fictional sms.db"),
                size_bytes: 52_428_800,
            },
        ],
        host: Some("macOS 27.2 arm64".into()),
        selection: Some("Conversation with Alex Example, March 3–10, 2025".into()),
        notes: vec!["1 attachment named by the database was not in the backup.".into()],
    }
}

fn message(guid: &str, rowid: i64, from_alex: bool, sent: DateTime<Utc>, text: &str) -> Message {
    Message {
        guid: guid.into(),
        source_rowid: rowid,
        chat_guid: Some(CHAT_ALEX.into()),
        sender: from_alex.then(|| ALEX.to_string()),
        is_from_me: !from_alex,
        service: Service::IMessage,
        sent_utc: sent,
        delivered_utc: Some(sent + Duration::seconds(2)),
        read_utc: Some(sent + Duration::minutes(3)),
        edited_utc: None,
        text: Some(text.into()),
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

/// The fictional sample transcript and its blob store.
pub fn sample_input() -> (TranscriptInput, BlobMap) {
    let photo = fictional_png(320, 240);
    let photo_hash = sha256_bytes(&photo);
    let pdf_hash = sha256_bytes(b"fictional school calendar PDF");

    let mut m = vec![
        message(
            "MSG-0001",
            1001,
            true,
            at(3, 22, 14),
            "Can you confirm pickup Friday at 5:30 at the school?",
        ),
        message(
            "MSG-0002",
            1002,
            false,
            at(3, 22, 20),
            "Yes, 5:30 at the front office. I will bring the soccer bag.",
        ),
        message("MSG-0003", 1003, true, at(3, 22, 21), "Ok \u{1F44D}"),
        message(
            "MSG-0004",
            1004,
            true,
            at(7, 1, 5),
            "Running late, can we do 6 instead?",
        ),
        message(
            "MSG-0005",
            1005,
            false,
            at(7, 1, 9),
            "6 works. Here is the photo from the game.",
        ),
        message("MSG-0006", 1006, true, at(7, 1, 30), "I said 6:15, not 6."),
        message("MSG-0007", 1007, true, at(7, 1, 31), ""),
        message(
            "MSG-0008",
            1008,
            false,
            at(10, 16, 2),
            "Sending the school calendar so we both have it: https://example.com/school/calendar/2025/spring/fictional-district-calendar-0123456789abcdef0123456789abcdef0123456789?ref=sample",
        ),
        message(
            "MSG-0009",
            1009,
            true,
            at(10, 16, 40),
            "Thanks.\nI will check the dates tonight.\n  Indented line kept as typed.",
        ),
        message(
            "MSG-0010",
            1010,
            true,
            at(10, 17, 5),
            "Forget the weekend plan, I am keeping them Saturday.",
        ),
        message(
            "MSG-0011",
            1011,
            true,
            at(8, 18, 0),
            "Practice moved to 4 on Tuesday.",
        ),
        message("MSG-0012", 1012, false, at(8, 18, 4), "Noted."),
        message(
            "MSG-0013",
            1013,
            true,
            at(8, 18, 30),
            "Can you send the insurance card photo?",
        ),
    ];

    // Tapbacks on the pickup confirmation.
    m[1].tapbacks = vec![
        Tapback {
            from: Some(ALEX.into()),
            kind: TapbackKind::Like,
            removed: false,
            at_utc: at(3, 22, 22),
        },
        Tapback {
            from: Some(ALEX.into()),
            kind: TapbackKind::Emoji("👍".into()),
            removed: true,
            at_utc: at(3, 22, 23),
        },
    ];
    m[2].tapbacks = vec![Tapback {
        from: None,
        kind: TapbackKind::Love,
        removed: false,
        at_utc: at(3, 22, 25),
    }];
    // An inline reply.
    m[3].reply_to_guid = Some("MSG-0001".into());
    // Attachments: a photo with bytes, a HEIC whose file is missing.
    m[4].attachment_guids = vec!["ATT-0001".into(), "ATT-0002".into()];
    // An edited message.
    m[5].edited_utc = Some(at(7, 1, 34));
    m[5].edit_history = vec![
        EditVersion {
            text: Some("I said 6:00.".into()),
            at_utc: Some(at(7, 1, 30)),
        },
        EditVersion {
            text: Some("I said 6:15.".into()),
            at_utc: Some(at(7, 1, 32)),
        },
    ];
    // An unsent message, with the time it was unsent.
    m[6].unsent = true;
    m[6].unsent_utc = Some(at(7, 1, 33));
    m[6].text = None;
    m[6].delivered_utc = None;
    m[6].read_utc = None;
    // A received message the owner deleted, still in Recently Deleted.
    m[9].recently_deleted = true;
    m[9].deleted_utc = Some(at(10, 17, 30));
    // A PDF attachment whose bytes are in the vault.
    m[7].attachment_guids = vec!["ATT-0003".into()];
    m[7].service = Service::Sms;

    let attachments = vec![
        Attachment {
            guid: "ATT-0001".into(),
            message_guid: "MSG-0005".into(),
            device_path: Some("~/Library/SMS/Attachments/aa/10/ATT-0001/IMG_0001.PNG".into()),
            transfer_name: Some("IMG_0001.PNG".into()),
            mime_type: Some("image/png".into()),
            uti: Some("public.png".into()),
            size_bytes: Some(photo.len() as u64),
            sha256: Some(photo_hash.clone()),
            local_path: None,
            rendition: None,
            missing: false,
        },
        Attachment {
            guid: "ATT-0002".into(),
            message_guid: "MSG-0005".into(),
            device_path: Some("~/Library/SMS/Attachments/bb/11/ATT-0002/IMG_0002.HEIC".into()),
            transfer_name: Some("IMG_0002.HEIC".into()),
            mime_type: Some("image/heic".into()),
            uti: Some("public.heic".into()),
            size_bytes: Some(2_203_456),
            sha256: None,
            local_path: None,
            rendition: None,
            missing: true,
        },
        Attachment {
            guid: "ATT-0003".into(),
            message_guid: "MSG-0008".into(),
            device_path: Some(
                "~/Library/SMS/Attachments/cc/12/ATT-0003/Spring calendar.pdf".into(),
            ),
            transfer_name: Some("Spring calendar.pdf".into()),
            mime_type: Some("application/pdf".into()),
            uti: Some("com.adobe.pdf".into()),
            size_bytes: Some(48_213),
            sha256: Some(pdf_hash),
            local_path: None,
            rendition: None,
            missing: false,
        },
    ];

    let records = vec![record()];
    let input = TranscriptInput {
        owner_handle: crate::owner_number(&records),
        records,
        handles: handles(),
        chats: vec![Chat {
            guid: CHAT_ALEX.into(),
            display_name: None,
            participants: vec![ALEX.into()],
            is_group: false,
            service: Service::IMessage,
        }],
        messages: m,
        attachments,
        owner_label: "Device owner".into(),
        attachment_problems: Default::default(),
        transcripts: Default::default(),
    };
    let mut blobs = BlobMap::new();
    blobs.insert(photo_hash, photo);
    (input, blobs)
}

/// Fictional documents for the sample exhibit: a PDF dated by its metadata and an email
/// dated by its header.
pub fn sample_documents() -> Vec<Document> {
    let pdf_bytes = b"fictional spring school calendar PDF bytes";
    let eml_bytes = b"fictional email about the spring break schedule";
    vec![
        Document {
            id: "9a1d7c3e-0000-4000-8000-0000000000d1".into(),
            sha256: sha256_bytes(pdf_bytes),
            size_bytes: 48_213,
            original_name: "Spring calendar 2025.pdf".into(),
            original_path: "/Users/example/Documents/Case/Spring calendar 2025.pdf".into(),
            kind: DocumentKind::Pdf,
            mime_type: Some("application/pdf".into()),
            title: "Example School District, Spring 2025 calendar".into(),
            text: Some("Spring break March 17 to March 21, 2025.".into()),
            text_method: TextMethod::Embedded,
            document_date_utc: Some(at(1, 17, 0)),
            date_source: Some(DateSource::PdfMetadata),
            detected_dates: vec![DetectedDate {
                date: chrono::NaiveDate::from_ymd_opt(2025, 3, 17).unwrap_or_default(),
                snippet: "Spring break March 17 to March 21, 2025.".into(),
            }],
            email: None,
            page_count: Some(2),
            local_path: None,
            notes: Vec::new(),
        },
        Document {
            id: "9a1d7c3e-0000-4000-8000-0000000000d2".into(),
            sha256: sha256_bytes(eml_bytes),
            size_bytes: 6_120,
            original_name: "Re spring break.eml".into(),
            original_path: "/Users/example/Documents/Case/Re spring break.eml".into(),
            kind: DocumentKind::Email,
            mime_type: Some("message/rfc822".into()),
            title: "Re: Spring break schedule".into(),
            text: Some("I will have them the first half of spring break.".into()),
            text_method: TextMethod::Embedded,
            document_date_utc: Some(at(5, 3, 12)),
            date_source: Some(DateSource::EmailHeader),
            detected_dates: Vec::new(),
            email: Some(EmailMeta {
                from: Some("Alex Example <alex.example@example.com>".into()),
                to: vec!["owner@example.com".into()],
                cc: Vec::new(),
                subject: Some("Re: Spring break schedule".into()),
                message_id: Some("<fictional-0001@example.com>".into()),
                attachment_names: Vec::new(),
            }),
            page_count: None,
            local_path: None,
            notes: Vec::new(),
        },
    ]
}

/// The sample exhibit's packet and documents: three selected messages (a schedule change,
/// the unsent message and the Recently Deleted one) with ±1 message of context, two gaps,
/// and the two [`sample_documents`].
pub fn sample_extras() -> ExhibitExtras {
    let pm = |guid: &str, role, tags: &[&str], before: u64| PacketMessage {
        guid: guid.into(),
        role,
        tags: tags.iter().map(|t| t.to_string()).collect(),
        omitted_before: before,
        omitted_after: 0,
    };
    use PacketRole::{Context, Selected};
    ExhibitExtras {
        packet: Some(TaggedPacket {
            context_messages: 1,
            selected_by_tags: vec!["Custody / Parenting Time".into(), "Contradiction".into()],
            messages: vec![
                pm("MSG-0003", Context, &["Agreement / Promise"], 2),
                pm("MSG-0004", Selected, &["Custody / Parenting Time"], 0),
                pm("MSG-0005", Context, &[], 0),
                pm("MSG-0006", Context, &[], 0),
                pm(
                    "MSG-0007",
                    Selected,
                    &["Contradiction", "Custody / Parenting Time"],
                    0,
                ),
                pm("MSG-0011", Context, &[], 0),
                pm("MSG-0009", Context, &[], 3),
                pm("MSG-0010", Selected, &["Custody / Parenting Time"], 0),
            ],
        }),
        documents: sample_documents(),
        recordings: Vec::new(),
    }
}

/// A transcript of `count` fictional messages over several weeks, for load tests.
pub fn large_input(count: usize) -> TranscriptInput {
    let (mut input, _) = sample_input();
    input.attachments.clear();
    input.messages = (0..count)
        .map(|i| {
            let sent = at(1, 8, 0) + Duration::minutes(17 * i as i64);
            let mut msg = message(
                &format!("BULK-{i:06}"),
                10_000 + i as i64,
                i % 3 != 0,
                sent,
                &format!(
                    "Fictional message number {i}. Checking in about the schedule for this \
                     week, school pickup, and the weekend plan. Please confirm when you can."
                ),
            );
            if i % 50 == 0 {
                msg.edited_utc = Some(sent + Duration::minutes(1));
                msg.edit_history = vec![EditVersion {
                    text: Some(format!("Fictional message {i} before the edit.")),
                    at_utc: Some(sent),
                }];
            }
            msg
        })
        .collect();
    input
}

/// Rendition helper for tests that need an image converted from HEIC.
pub fn rendition_of(bytes: &[u8]) -> Rendition {
    Rendition {
        path: "rendition.png".into(),
        mime_type: "image/png".into(),
        sha256: sha256_bytes(bytes),
    }
}
