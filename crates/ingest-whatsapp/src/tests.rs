//! Tests against the fictional fixtures in [`crate::testkit`].

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{TimeZone, Utc};
use ios_backup::Backup;
use vault_core::{
    ExtractionRecord, KdfParams, MessageExtraction, MessageQuery, SecretString, Service,
    SourceKind, Vault,
};

use crate::testkit::{self, jids, names};
use crate::*;

fn record(kind: SourceKind) -> ExtractionRecord {
    ExtractionRecord {
        id: uuid_like(),
        tool_name: "test".into(),
        tool_version: "0".into(),
        extracted_at_utc: Utc::now(),
        source_kind: kind,
        source_path: "fixture".into(),
        device: None,
        source_files: Vec::new(),
        host: None,
        selection: None,
        notes: Vec::new(),
    }
}

fn uuid_like() -> String {
    format!("rec-{}", std::process::id())
}

/// Every file under `dir` with its bytes, for "the source was not touched" checks.
fn snapshot_dir(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push((p.clone(), fs::read(&p).unwrap()));
            }
        }
    }
    out.sort();
    out
}

struct FromBackup {
    extraction: MessageExtraction,
    threads: Vec<ThreadSummary>,
    _tmp: tempfile::TempDir,
}

fn from_backup(password: Option<&str>, options: &IngestOptions) -> FromBackup {
    let tmp = tempfile::tempdir().unwrap();
    let backup_dir = tmp.path().join("backup");
    testkit::write_backup(&backup_dir, password).unwrap();
    let before = snapshot_dir(&backup_dir);
    let work = tmp.path().join("work");
    let backup = Backup::open(
        &backup_dir,
        password.map(SecretString::from),
        &work.join("manifest"),
    )
    .unwrap();
    assert_eq!(
        apps_in_backup(&backup).unwrap(),
        vec![WhatsAppApp::WhatsApp]
    );
    let mut rec = record(backup.source_kind());
    assert!(
        extract_from_backup(&backup, WhatsAppApp::Business, &work, &mut rec)
            .unwrap()
            .is_none()
    );
    let wa = extract_from_backup(&backup, WhatsAppApp::WhatsApp, &work, &mut rec)
        .unwrap()
        .unwrap();
    let threads = list_threads(&wa.chat_storage, wa.address_book.as_deref(), &work).unwrap();
    let mut extraction = ingest(
        &wa.chat_storage,
        wa.address_book.as_deref(),
        options,
        &wa.media,
        &work,
        rec,
    )
    .unwrap();
    extraction.record.notes.extend(wa.media.take_notes());
    drop(wa);
    drop(backup);
    assert_eq!(before, snapshot_dir(&backup_dir), "the backup was changed");
    FromBackup {
        extraction,
        threads,
        _tmp: tmp,
    }
}

fn msg(ex: &MessageExtraction, rowid: i64) -> &vault_core::Message {
    ex.messages
        .iter()
        .find(|m| m.source_rowid == rowid)
        .unwrap_or_else(|| panic!("no message with row {rowid}"))
}

#[test]
fn reads_a_plain_backup() {
    let r = from_backup(None, &IngestOptions::default());
    let ex = &r.extraction;

    // Threads: ranked by message count, names from contacts, push names, or nothing.
    assert_eq!(r.threads.len(), 2);
    assert_eq!(r.threads[0].chat_guid, format!("whatsapp:{}", jids::ALEX));
    assert_eq!(r.threads[0].message_count, 10);
    assert_eq!(
        r.threads[0].participants[0].display_name.as_deref(),
        Some(names::ALEX_CONTACT)
    );
    assert_eq!(r.threads[1].display_name.as_deref(), Some(names::GROUP));
    assert!(r.threads[1].is_group);
    assert_eq!(r.threads[1].participants.len(), 3);
    assert_eq!(r.threads[0].service, Service::WhatsApp);

    assert_eq!(
        ex.messages.len(),
        testkit::ONE_TO_ONE_MESSAGES + testkit::GROUP_MESSAGES
    );
    assert!(
        ex.messages
            .windows(2)
            .all(|w| w[0].sent_utc <= w[1].sent_utc)
    );
    assert!(ex.messages.iter().all(|m| {
        m.guid.starts_with("whatsapp:")
            && m.service == Service::WhatsApp
            && m.chat_guid
                .as_deref()
                .is_some_and(|g| g.starts_with("whatsapp:"))
    }));
    assert_eq!(ex.chats.len(), 2);

    let name = |key: &str| {
        ex.handles
            .iter()
            .find(|h| h.key == key)
            .and_then(|h| h.display_name.clone())
    };
    assert_eq!(name(jids::ALEX).as_deref(), Some(names::ALEX_CONTACT));
    assert_eq!(name(jids::JORDAN).as_deref(), Some(names::JORDAN_PUSH));
    assert_eq!(
        name(jids::LID_MEMBER),
        None,
        "privacy ids get no invented name"
    );

    // Text, owner, milliseconds.
    let m1 = msg(ex, 1);
    assert_eq!(m1.text.as_deref(), Some("Can you bring the kids at 5?"));
    assert_eq!(m1.sender.as_deref(), Some(jids::ALEX));
    assert_eq!(m1.sent_utc, testkit::base_time());
    let m2 = msg(ex, 2);
    assert!(m2.is_from_me && m2.sender.is_none());
    assert_eq!(m2.sent_utc.timestamp_subsec_millis(), 500);

    // Photo with caption, hashed.
    let photo = msg(ex, 3);
    assert_eq!(photo.subject.as_deref(), Some("Photo"));
    assert_eq!(photo.text.as_deref(), Some("Their schedule"));
    let att = ex
        .attachments
        .iter()
        .find(|a| a.guid == photo.attachment_guids[0])
        .unwrap();
    assert!(!att.missing);
    assert_eq!(
        att.sha256,
        Some(vault_core::hash::sha256_bytes(&testkit::media_files()[0].1))
    );
    assert_eq!(att.mime_type.as_deref(), Some("image/jpeg"));
    assert!(att.local_path.as_ref().is_some_and(|p| p.is_file()));

    // Reply, voice note, deleted, never-downloaded document, location, contact, sticker.
    assert_eq!(msg(ex, 4).reply_to_guid.as_deref(), Some(m1.guid.as_str()));
    assert_eq!(msg(ex, 5).subject.as_deref(), Some("Voice note (0:42)"));
    let deleted = msg(ex, 6);
    assert!(deleted.unsent && deleted.text.is_none());
    let doc = msg(ex, 7);
    assert_eq!(
        doc.subject.as_deref(),
        Some("Document: Custody schedule.pdf")
    );
    let doc_att = ex
        .attachments
        .iter()
        .find(|a| a.message_guid == doc.guid)
        .unwrap();
    assert!(doc_att.missing && doc_att.device_path.is_none());
    let place = msg(ex, 8);
    assert_eq!(
        place.subject.as_deref(),
        Some("Location: 40.785091, -73.968285")
    );
    assert_eq!(place.text.as_deref(), Some("Riverside Park"));
    assert_eq!(
        msg(ex, 9).subject.as_deref(),
        Some("Contact card: Example Pediatrics (+1 555 010 0199)")
    );
    let sticker = msg(ex, 10);
    assert_eq!(sticker.subject.as_deref(), Some("Sticker"));
    assert!(
        ex.attachments
            .iter()
            .find(|a| a.message_guid == sticker.guid)
            .unwrap()
            .missing
    );

    // Group: notices, senders by member row.
    assert_eq!(msg(ex, 11).sender.as_deref(), Some(SYSTEM_SENDER_KEY));
    assert_eq!(msg(ex, 11).text.as_deref(), Some(names::GROUP));
    assert_eq!(msg(ex, 12).sender.as_deref(), Some(jids::JORDAN));
    assert_eq!(msg(ex, 13).sender.as_deref(), Some(jids::ALEX));
    assert_eq!(msg(ex, 15).sender.as_deref(), Some(jids::LID_MEMBER));
    let code = msg(ex, 16);
    assert!(code.text.is_none());
    assert_eq!(
        code.subject.as_deref(),
        Some("WhatsApp notice (event code 12)")
    );

    // Chain of custody.
    let paths: Vec<&str> = ex
        .record
        .source_files
        .iter()
        .map(|f| f.logical_path.as_str())
        .collect();
    assert!(
        paths.contains(&"AppDomainGroup-group.net.whatsapp.WhatsApp.shared/ChatStorage.sqlite")
    );
    assert!(paths.contains(&"HomeDomain/Library/AddressBook/AddressBook.sqlitedb"));
    assert!(
        ex.record
            .notes
            .iter()
            .any(|n| n.contains("deleted for everyone"))
    );
    assert!(ex.record.notes.iter().any(|n| n.contains("sticker1.webp")));
}

#[test]
fn reads_an_encrypted_backup() {
    let r = from_backup(Some("fixture-password"), &IngestOptions::default());
    let ex = &r.extraction;
    assert_eq!(
        ex.messages.len(),
        testkit::ONE_TO_ONE_MESSAGES + testkit::GROUP_MESSAGES
    );
    assert_eq!(ex.attachments.iter().filter(|a| !a.missing).count(), 2);
    // Both the stored (encrypted) bytes and the plaintext are hashed.
    let db_entries = ex
        .record
        .source_files
        .iter()
        .filter(|f| f.logical_path.contains("ChatStorage.sqlite"))
        .count();
    assert!(db_entries >= 2, "plaintext and ciphertext hashes");
}

#[test]
fn selects_by_chat_person_and_date() {
    let only_group = IngestOptions {
        chat_guids: vec![format!("whatsapp:{}", jids::GROUP)],
        ..Default::default()
    };
    let r = from_backup(None, &only_group);
    assert_eq!(r.extraction.messages.len(), testkit::GROUP_MESSAGES);
    assert_eq!(r.extraction.chats.len(), 1);

    let jordan = IngestOptions {
        handles: vec!["(555) 010-0456".into()],
        ..Default::default()
    };
    let r = from_backup(None, &jordan);
    assert_eq!(r.extraction.messages.len(), testkit::GROUP_MESSAGES);

    let first_hour = IngestOptions {
        since: Some(testkit::base_time()),
        until: Some(testkit::base_time() + chrono::Duration::minutes(5)),
        ..Default::default()
    };
    let r = from_backup(None, &first_hour);
    assert_eq!(r.extraction.messages.len(), 2);
    assert!(
        r.extraction
            .record
            .selection
            .as_deref()
            .is_some_and(|s| s.starts_with("WhatsApp: all chats; sent from"))
    );
}

#[test]
fn unknown_chat_and_wrong_database_are_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("ChatStorage.sqlite");
    testkit::write_chat_storage(&db).unwrap();
    let source = FsAttachmentSource::new(tmp.path());
    let err = ingest(
        &db,
        None,
        &IngestOptions {
            chat_guids: vec!["whatsapp:nobody@s.whatsapp.net".into()],
            ..Default::default()
        },
        &source,
        &tmp.path().join("work"),
        record(SourceKind::RawMessagesDb),
    )
    .unwrap_err();
    assert!(matches!(err, WhatsAppError::UnknownChat(_)));

    let other = tmp.path().join("other.sqlite");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE message (ROWID INTEGER PRIMARY KEY);")
        .unwrap();
    let err = list_threads(&other, None, &tmp.path().join("work")).unwrap_err();
    assert!(
        err.to_string()
            .contains("not a WhatsApp ChatStorage.sqlite")
    );
}

#[test]
fn older_layouts_with_few_columns_still_read() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("ChatStorage.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE ZWACHATSESSION (Z_PK INTEGER PRIMARY KEY, ZCONTACTJID VARCHAR);
         CREATE TABLE ZWAMESSAGE (Z_PK INTEGER PRIMARY KEY, ZCHATSESSION INTEGER,
           ZMESSAGEDATE TIMESTAMP, ZTEXT VARCHAR, ZISFROMME INTEGER);
         INSERT INTO ZWACHATSESSION VALUES (1, '15550100999@s.whatsapp.net');
         INSERT INTO ZWAMESSAGE VALUES (1, 1, 762537600, 'hello', 0);
         INSERT INTO ZWAMESSAGE VALUES (2, 1, NULL, 'no date', 1);
         INSERT INTO ZWAMESSAGE VALUES (3, 1, '762537660', 'text date', 1);",
    )
    .unwrap();
    drop(conn);
    let ex = ingest(
        &db,
        None,
        &IngestOptions::default(),
        &FsAttachmentSource::new(tmp.path()),
        &tmp.path().join("work"),
        record(SourceKind::RawMessagesDb),
    )
    .unwrap();
    assert_eq!(ex.messages.len(), 2);
    assert_eq!(
        ex.messages[0].guid,
        "whatsapp:15550100999@s.whatsapp.net:pk1"
    );
    assert!(
        ex.record
            .notes
            .iter()
            .any(|n| n.contains("no readable date"))
    );
    // The source folder holds only what was there.
    let names: Vec<String> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names
            .iter()
            .any(|n| n.ends_with("-wal") || n.ends_with("-shm"))
    );
}

#[test]
fn imports_into_a_vault() {
    let r = from_backup(None, &IngestOptions::default());
    let tmp = tempfile::tempdir().unwrap();
    let pass = SecretString::from("fixture vault pass");
    let mut vault = Vault::create_with_params(
        &tmp.path().join("vault"),
        "Fixture case",
        &pass,
        KdfParams::INSECURE_FAST_FOR_TESTS,
    )
    .unwrap();
    let first = vault.import_extraction(&r.extraction).unwrap();
    assert_eq!(first.messages_added, 16);
    assert_eq!(first.attachments_added, 4);
    let again = vault.import_extraction(&r.extraction).unwrap();
    assert_eq!(again.messages_added, 0);
    let stored = vault.messages(&MessageQuery::default()).unwrap();
    assert!(stored.iter().all(|m| m.service == Service::WhatsApp));
    assert!(vault.verify().unwrap().is_ok());
}

fn export_options(owner: Option<&str>) -> ChatExportOptions {
    ChatExportOptions {
        owner_name: owner.map(str::to_string),
        time_zone: chrono_tz::America::New_York,
        date_order: None,
        since: None,
        until: None,
    }
}

#[test]
fn reads_an_iphone_export_zip() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = testkit::write_iphone_export_zip(&tmp.path().join("in")).unwrap();
    let before = fs::read(&zip).unwrap();

    let preview = preview_chat_export(&zip).unwrap();
    assert_eq!(preview.layout, ExportLayout::Iphone);
    assert_eq!(preview.date_order, DateOrder::MonthFirst);
    assert!(preview.date_order_note.contains("1/14/25"));
    let found: Vec<&str> = preview.names.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(found, vec![names::EXPORT_OTHER, names::EXPORT_OWNER]);
    assert_eq!(
        preview.message_count as usize,
        testkit::IPHONE_EXPORT_MESSAGES
    );
    assert_eq!(preview.chat_name.as_deref(), Some("Alex Example"));
    assert_eq!(preview.media_files, 1);

    let ex = ingest_chat_export(
        &zip,
        &export_options(Some(names::EXPORT_OWNER)),
        &tmp.path().join("work"),
        record(SourceKind::RawMessagesDb),
    )
    .unwrap();
    assert_eq!(fs::read(&zip).unwrap(), before);
    assert_eq!(ex.record.source_kind, SourceKind::WhatsAppChatExport);
    assert!(
        ex.record
            .notes
            .iter()
            .any(|n| n.contains("weaker than a phone backup"))
    );
    assert_eq!(ex.record.source_files.len(), 2);
    assert!(
        ex.record.source_files[1]
            .logical_path
            .ends_with("!/_chat.txt")
    );
    assert_eq!(ex.messages.len(), testkit::IPHONE_EXPORT_MESSAGES);

    let m = &ex.messages;
    assert_eq!(m[0].sender.as_deref(), Some(SYSTEM_SENDER_KEY));
    assert!(
        m[0].text
            .as_deref()
            .unwrap()
            .starts_with("Messages and calls")
    );
    // 9:15:03 AM in New York on 3 January 2025 is 14:15:03 UTC.
    assert_eq!(
        m[1].sent_utc,
        Utc.with_ymd_and_hms(2025, 1, 3, 14, 15, 3).unwrap()
    );
    assert_eq!(m[1].sender.as_deref(), Some("whatsapp-export:Alex Example"));
    assert!(m[2].is_from_me);
    assert_eq!(
        m[2].text.as_deref(),
        Some("Yes, 5 works.\nRunning a bit late maybe.")
    );
    assert_eq!(m[3].subject.as_deref(), Some("Photo"));
    let att = &ex.attachments[0];
    assert!(!att.missing);
    assert_eq!(
        att.sha256,
        Some(vault_core::hash::sha256_bytes(testkit::EXPORT_PHOTO_BYTES))
    );
    assert!(m[4].unsent);
    assert!(
        m[5].subject
            .as_deref()
            .unwrap()
            .starts_with("Media not included")
    );
    assert_eq!(m[6].subject.as_deref(), Some("Call: Missed voice call"));
    assert_eq!(
        m[6].sent_utc,
        Utc.with_ymd_and_hms(2025, 1, 15, 0, 5, 0).unwrap()
    );
    assert_eq!(m[7].text.as_deref(), Some("Call me back please"));
    assert!(m[7].subject.as_deref().unwrap().starts_with("Edited"));

    // The same file again gives the same GUIDs (no duplicates in the vault).
    let again = ingest_chat_export(
        &zip,
        &export_options(None),
        &tmp.path().join("work2"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    let a: Vec<&str> = ex.messages.iter().map(|m| m.guid.as_str()).collect();
    let b: Vec<&str> = again.messages.iter().map(|m| m.guid.as_str()).collect();
    assert_eq!(a, b);
    assert!(again.messages.iter().all(|m| !m.is_from_me));
}

#[test]
fn reads_an_android_export_and_a_loose_txt() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = testkit::write_android_export_zip(&tmp.path().join("in")).unwrap();
    let preview = preview_chat_export(&zip).unwrap();
    assert_eq!(preview.layout, ExportLayout::Android);
    assert_eq!(preview.date_order, DateOrder::DayFirst);
    let ex = ingest_chat_export(
        &zip,
        &export_options(Some(names::EXPORT_OWNER)),
        &tmp.path().join("work"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    assert_eq!(ex.messages.len(), testkit::ANDROID_EXPORT_MESSAGES);
    assert_eq!(ex.messages[0].sender.as_deref(), Some(SYSTEM_SENDER_KEY));
    assert!(!ex.attachments[0].missing);
    assert_eq!(
        ex.messages.last().unwrap().sent_utc,
        Utc.with_ymd_and_hms(2025, 1, 15, 0, 6, 0).unwrap()
    );

    // A .txt with the photo next to it, and one without.
    let folder = tmp.path().join("loose");
    fs::create_dir_all(&folder).unwrap();
    let txt = folder.join("WhatsApp Chat with Alex Example.txt");
    fs::write(&txt, testkit::ANDROID_EXPORT_TXT).unwrap();
    let ex = ingest_chat_export(
        &txt,
        &export_options(Some(names::EXPORT_OWNER)),
        &tmp.path().join("work3"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    assert!(ex.attachments[0].missing);
    assert!(
        ex.record
            .notes
            .iter()
            .any(|n| n.contains("IMG-20250103-WA0003.jpg"))
    );
    fs::write(
        folder.join("IMG-20250103-WA0003.jpg"),
        testkit::EXPORT_PHOTO_BYTES,
    )
    .unwrap();
    let ex = ingest_chat_export(
        &txt,
        &export_options(Some(names::EXPORT_OWNER)),
        &tmp.path().join("work4"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    assert!(!ex.attachments[0].missing);
}

#[test]
fn unknown_owner_and_empty_files_are_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = testkit::write_android_export_zip(tmp.path()).unwrap();
    let err = ingest_chat_export(
        &zip,
        &export_options(Some("Nobody")),
        &tmp.path().join("work"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap_err();
    assert!(matches!(err, WhatsAppError::UnknownOwner { .. }));
    assert!(err.to_string().contains("Sam Parent"));

    let empty = tmp.path().join("empty.txt");
    fs::write(&empty, "just some notes\nnot a chat\n").unwrap();
    assert!(preview_chat_export(&empty).is_err());
}

#[test]
fn date_order_from_chronology_or_default() {
    let tmp = tempfile::tempdir().unwrap();
    // Every number is 12 or less; day/month reads 3 Feb then 2 Mar (in order), month/day
    // reads 2 Mar then 3 Feb (backwards).
    let by_order = "03/02/2025, 09:00 - A: one\n02/03/2025, 09:00 - B: two\n";
    let path = tmp.path().join("a.txt");
    fs::write(&path, by_order).unwrap();
    let p = preview_chat_export(&path).unwrap();
    assert_eq!(p.date_order, DateOrder::DayFirst);
    assert!(p.date_order_note.contains("time order"));

    let undecidable = "[1/2/25, 09:00:00] A: one\n[1/2/25, 10:00:00] B: two\n";
    fs::write(&path, undecidable).unwrap();
    let p = preview_chat_export(&path).unwrap();
    assert_eq!(p.date_order, DateOrder::MonthFirst);
    assert!(p.date_order_note.contains("US style"));
    assert_eq!(
        p.first_local,
        chrono::NaiveDate::from_ymd_opt(2025, 1, 2).and_then(|d| d.and_hms_opt(9, 0, 0))
    );

    let iso = "2025-01-02, 21:30 - A: one\n";
    fs::write(&path, iso).unwrap();
    assert_eq!(
        preview_chat_export(&path).unwrap().date_order,
        DateOrder::YearFirst
    );

    // The user can override the guess.
    fs::write(&path, undecidable).unwrap();
    let ex = ingest_chat_export(
        &path,
        &ChatExportOptions {
            date_order: Some(DateOrder::DayFirst),
            time_zone: chrono_tz::UTC,
            ..export_options(None)
        },
        &tmp.path().join("work"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    assert_eq!(
        ex.messages[0].sent_utc,
        Utc.with_ymd_and_hms(2025, 2, 1, 9, 0, 0).unwrap()
    );
    assert!(
        ex.record
            .notes
            .iter()
            .any(|n| n.contains("set by the user"))
    );
}

#[test]
fn other_locales_parse() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("chat.txt");
    // Android, 12-hour with a narrow no-break space, US dates.
    fs::write(
        &path,
        "1/3/25, 9:15\u{202f}PM - Alex: hi\n1/13/25, 12:05\u{202f}AM - Sam: late reply\n",
    )
    .unwrap();
    let ex = ingest_chat_export(
        &path,
        &ChatExportOptions {
            time_zone: chrono_tz::UTC,
            ..export_options(Some("Sam"))
        },
        &tmp.path().join("w1"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    assert_eq!(
        ex.messages[0].sent_utc,
        Utc.with_ymd_and_hms(2025, 1, 3, 21, 15, 0).unwrap()
    );
    assert_eq!(
        ex.messages[1].sent_utc,
        Utc.with_ymd_and_hms(2025, 1, 13, 0, 5, 0).unwrap()
    );
    assert!(ex.messages[1].is_from_me);

    // iPhone, German style: dotted dates, 24-hour.
    fs::write(
        &path,
        "[03.01.25, 21:15:09] Alex: hallo\n[14.01.25, 08:00:00] Sam: ja\n",
    )
    .unwrap();
    let p = preview_chat_export(&path).unwrap();
    assert_eq!(
        (p.layout, p.date_order),
        (ExportLayout::Iphone, DateOrder::DayFirst)
    );
    assert_eq!(
        p.first_local,
        chrono::NaiveDate::from_ymd_opt(2025, 1, 3).and_then(|d| d.and_hms_opt(21, 15, 9))
    );
}

/// A German iPhone export: photo, deletion and omitted image in German, under the other
/// parent's name, stay his (not WhatsApp notices) and the photo is linked.
#[test]
fn non_english_iphone_markers_keep_their_sender() {
    let tmp = tempfile::tempdir().unwrap();
    let text = "\u{200e}[03.01.25, 09:15:03] Alex Example: \u{200e}Nachrichten und Anrufe sind Ende-zu-Ende-verschlüsselt.\n\
[03.01.25, 09:16:00] Sam Parent: Hallo\n\
\u{200e}[03.01.25, 09:17:00] Alex Example: \u{200e}<Anhang: 00000003-PHOTO-2025-01-03-09-17-00.jpg>\n\
[03.01.25, 09:18:00] Alex Example: \u{200e}Diese Nachricht wurde gelöscht.\n\
\u{200e}[03.01.25, 09:19:00] Alex Example: \u{200e}Bild weggelassen\n\
[14.01.25, 19:05:00] Alex Example: \u{200e}Verpasster Sprachanruf\n\
[14.01.25, 19:06:00] Alex Example: \u{200e}Etwas ganz Neues\n";
    let zip = tmp.path().join("WhatsApp Chat - Alex Example.zip");
    testkit::write_zip(
        &zip,
        &[
            ("_chat.txt", text.as_bytes()),
            (
                "00000003-PHOTO-2025-01-03-09-17-00.jpg",
                testkit::EXPORT_PHOTO_BYTES,
            ),
        ],
    )
    .unwrap();
    let preview = preview_chat_export(&zip).unwrap();
    let found: Vec<&str> = preview.names.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(found, vec![names::EXPORT_OTHER, names::EXPORT_OWNER]);
    assert_eq!(preview.unrecognized_lines, 1);

    let ex = ingest_chat_export(
        &zip,
        &export_options(Some(names::EXPORT_OWNER)),
        &tmp.path().join("work"),
        record(SourceKind::WhatsAppChatExport),
    )
    .unwrap();
    let m = &ex.messages;
    let alex = Some("whatsapp-export:Alex Example");
    assert_eq!(m[0].sender.as_deref(), Some(SYSTEM_SENDER_KEY));
    assert_eq!(m[2].sender.as_deref(), alex);
    assert_eq!(m[2].subject.as_deref(), Some("Photo"));
    assert_eq!(ex.attachments.len(), 1);
    assert!(!ex.attachments[0].missing);
    assert_eq!(m[3].sender.as_deref(), alex);
    assert!(m[3].unsent);
    assert_eq!(m[4].sender.as_deref(), alex);
    assert!(
        m[4].subject
            .as_deref()
            .unwrap()
            .starts_with("Media not included")
    );
    assert_eq!(
        m[5].subject.as_deref(),
        Some("Call: Verpasster Sprachanruf")
    );
    // Unknown words: kept as his text, and the record says so.
    assert_eq!(m[6].sender.as_deref(), alex);
    assert_eq!(m[6].text.as_deref(), Some("Etwas ganz Neues"));
    assert!(
        ex.record
            .notes
            .iter()
            .any(|n| n.contains("Line 7") && n.contains("does not know"))
    );
}

/// Typed messages that begin like a call or end like a missing-media line stay messages.
#[test]
fn typed_messages_are_not_calls_or_omitted_media() {
    let tmp = tempfile::tempdir().unwrap();
    let sentences = [
        "Video call with the kids at 7 tonight is fine",
        "Voice call me when you land",
        "The pickup address was omitted",
        "This message was deleted",
    ];
    for (layout, line) in [
        ("iphone", "[1/3/25, 9:15:03 AM] Alex: "),
        ("android", "1/3/25, 9:15 AM - Alex: "),
    ] {
        let text: String = sentences
            .iter()
            .map(|s| format!("{line}{s}\n"))
            .collect::<String>()
            + &format!("{line}hi\n").replace("Alex", "Sam");
        let path = tmp.path().join(format!("{layout}.txt"));
        fs::write(&path, text).unwrap();
        let ex = ingest_chat_export(
            &path,
            &export_options(Some("Sam")),
            &tmp.path().join(format!("w-{layout}")),
            record(SourceKind::WhatsAppChatExport),
        )
        .unwrap();
        for (m, s) in ex.messages.iter().zip(&sentences[..3]) {
            assert_eq!(m.text.as_deref(), Some(*s), "{layout}");
            assert_eq!(m.subject, None, "{layout}: {s}");
        }
        // Android writes deletions without a mark; iPhone always marks them.
        assert_eq!(ex.messages[3].unsent, layout == "android", "{layout}");
    }
}

/// The same chat saved twice ("... (1).txt", as Windows names a second download) is one chat.
#[test]
fn same_export_under_a_copy_name_has_the_same_guids() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("WhatsApp Chat - Alex Example.txt");
    let b = tmp.path().join("WhatsApp Chat - Alex Example (1).txt");
    fs::write(&a, testkit::IPHONE_EXPORT_TXT).unwrap();
    fs::write(&b, testkit::IPHONE_EXPORT_TXT).unwrap();
    let read = |p: &Path, w: &str| {
        ingest_chat_export(
            p,
            &export_options(Some(names::EXPORT_OWNER)),
            &tmp.path().join(w),
            record(SourceKind::WhatsAppChatExport),
        )
        .unwrap()
    };
    let (x, y) = (read(&a, "wa"), read(&b, "wb"));
    assert_eq!(x.chats[0].guid, y.chats[0].guid);
    let gx: Vec<&str> = x.messages.iter().map(|m| m.guid.as_str()).collect();
    let gy: Vec<&str> = y.messages.iter().map(|m| m.guid.as_str()).collect();
    assert_eq!(gx, gy);
    assert_eq!(
        preview_chat_export(&b).unwrap().chat_name.as_deref(),
        Some("Alex Example")
    );
}

/// A file whose dates all read both ways offers an example to confirm.
#[test]
fn guessed_date_order_offers_an_example() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.txt");
    fs::write(
        &path,
        "05/03/2025, 09:00 - A: one\n05/03/2025, 10:00 - B: two\n",
    )
    .unwrap();
    let p = preview_chat_export(&path).unwrap();
    assert!(p.date_order_guessed);
    let ex = p.date_example.unwrap();
    assert_eq!(ex.written, "05/03/2025, 09:00");
    assert_eq!(
        ex.month_first,
        chrono::NaiveDate::from_ymd_opt(2025, 5, 3).unwrap()
    );
    assert_eq!(
        ex.day_first,
        chrono::NaiveDate::from_ymd_opt(2025, 3, 5).unwrap()
    );

    fs::write(&path, "13/03/2025, 09:00 - A: one\n").unwrap();
    let p = preview_chat_export(&path).unwrap();
    assert!(!p.date_order_guessed && p.date_example.is_none());
}

/// An iPhone group's notices are written under the group's name: they stay notices.
#[test]
fn group_notices_under_the_group_name() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("WhatsApp Chat - Pickup Group.txt");
    fs::write(
        &path,
        "[1/3/25, 9:15:03 AM] Pickup Group: \u{200e}Alex hat Sam hinzugefügt\n\
         [1/3/25, 9:16:00 AM] Alex: hi\n\
         [1/3/25, 9:17:00 AM] Sam: hello\n",
    )
    .unwrap();
    let p = preview_chat_export(&path).unwrap();
    let found: Vec<&str> = p.names.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(found, vec!["Alex", "Sam"]);
    assert_eq!(p.unrecognized_lines, 0);
}
