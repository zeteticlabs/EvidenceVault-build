//! Tests against the fictional fixtures in [`crate::testkit`].

use std::path::{Path, PathBuf};

use chrono::{Duration, Utc};
use tempfile::TempDir;
use vault_core::hash::{sha256_bytes, sha256_file};
use vault_core::{
    EditVersion, ExtractionRecord, HashedFile, Message, MessageExtraction, Service, SourceKind,
    TapbackKind,
};

use crate::testkit::{self, Scenario, at, attachments, chats, guids, handles, names};
use crate::{
    AttachmentSource, ContactBook, FsAttachmentSource, IngestError, IngestOptions,
    UNKNOWN_SENDER_KEY_PREFIX, handle_matches, ingest, list_threads, list_threads_in,
};

struct Fixture {
    dir: TempDir,
    db: PathBuf,
    book: PathBuf,
    files_root: PathBuf,
    heic_written: bool,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source");
        std::fs::create_dir_all(&src).unwrap();
        let db = src.join("sms.db");
        let book = src.join("AddressBook.sqlitedb");
        testkit::write_sms_db(&db, Scenario::Standard).unwrap();
        testkit::write_address_book(&book).unwrap();
        let files_root = dir.path().join("home");
        let files = testkit::write_attachment_files(&files_root).unwrap();
        Fixture {
            dir,
            db,
            book,
            files_root,
            heic_written: files.heic.is_some(),
        }
    }

    fn work(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn run(&self, options: &IngestOptions) -> MessageExtraction {
        self.try_run(options).unwrap()
    }

    fn try_run(&self, options: &IngestOptions) -> crate::Result<MessageExtraction> {
        let source = FsAttachmentSource::new(&self.files_root);
        ingest(
            &self.db,
            Some(&self.book),
            options,
            &source,
            &self.work("work"),
            record(),
        )
    }
}

fn record() -> ExtractionRecord {
    ExtractionRecord {
        id: "00000000-0000-4000-8000-000000000000".to_string(),
        tool_name: "evidence-vault-test".to_string(),
        tool_version: "0.0.0".to_string(),
        extracted_at_utc: Utc::now(),
        source_kind: SourceKind::RawMessagesDb,
        source_path: "fixture".to_string(),
        device: None,
        source_files: Vec::new(),
        host: None,
        selection: None,
        notes: Vec::new(),
    }
}

fn message<'a>(x: &'a MessageExtraction, guid: &str) -> &'a Message {
    x.messages
        .iter()
        .find(|m| m.guid == guid)
        .unwrap_or_else(|| panic!("message {guid} not extracted"))
}

fn guids_of(x: &MessageExtraction) -> Vec<&str> {
    x.messages.iter().map(|m| m.guid.as_str()).collect()
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

// ---------------------------------------------------------------- fixtures

#[test]
fn fixture_is_a_wal_mode_database_without_side_files() {
    let f = Fixture::new();
    let header = std::fs::read(&f.db).unwrap();
    assert_eq!(&header[..16], b"SQLite format 3\0");
    // Bytes 18 and 19 are 2 for WAL mode.
    assert_eq!((header[18], header[19]), (2, 2));
    for path in [&f.db, &f.book] {
        assert!(!sibling(path, "-wal").exists());
        assert!(!sibling(path, "-shm").exists());
    }
}

// ---------------------------------------------------------------- threads

#[test]
fn list_threads_ranks_by_message_count_without_tapbacks() {
    let f = Fixture::new();
    let threads = list_threads(&f.db, Some(&f.book)).unwrap();
    let order: Vec<&str> = threads.iter().map(|t| t.chat_guid.as_str()).collect();
    assert_eq!(order, [chats::ALEX, chats::GROUP, chats::CLINIC]);
    let counts: Vec<u64> = threads.iter().map(|t| t.message_count).collect();
    assert_eq!(counts, [9, 4, 1]);

    let alex = &threads[0];
    assert!(!alex.is_group);
    assert_eq!(alex.service, Service::IMessage);
    assert_eq!(
        alex.participants.len(),
        1,
        "iMessage + SMS rows are one person"
    );
    assert_eq!(alex.participants[0].key, handles::ALEX);
    assert_eq!(
        alex.participants[0].display_name.as_deref(),
        Some(names::ALEX)
    );
    assert_eq!(alex.first_utc, Some(at(0)));
    assert_eq!(alex.last_utc, Some(at(24 * 60)));
    assert_eq!(alex.label(), names::ALEX);

    let group = &threads[1];
    assert!(group.is_group);
    assert_eq!(group.display_name.as_deref(), Some(chats::GROUP_NAME));
    let people: Vec<Option<&str>> = group
        .participants
        .iter()
        .map(|h| h.display_name.as_deref())
        .collect();
    assert_eq!(
        people,
        [Some(names::ALEX), Some(names::JORDAN), Some(names::SAM)]
    );

    let clinic = &threads[2];
    assert_eq!(clinic.service, Service::Sms);
    assert_eq!(clinic.label(), names::CLINIC);
}

#[test]
fn list_threads_without_address_book_shows_raw_ids() {
    let f = Fixture::new();
    let threads = list_threads(&f.db, None).unwrap();
    assert!(
        threads
            .iter()
            .flat_map(|t| &t.participants)
            .all(|h| h.display_name.is_none())
    );
    assert_eq!(threads[2].label(), handles::CLINIC);
}

// ---------------------------------------------------------------- ingest

#[test]
fn ingest_everything_keeps_tapbacks_off_the_message_list() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    assert_eq!(x.messages.len(), 15);
    for tapback in [
        guids::TAPBACK_LOVE,
        guids::TAPBACK_LIKE,
        guids::TAPBACK_LIKE_REMOVED,
        guids::TAPBACK_EMPHASIZE,
        guids::TAPBACK_EMOJI,
        guids::GROUP_TAPBACK,
    ] {
        assert!(!guids_of(&x).contains(&tapback), "{tapback} is a tapback");
    }
    // Sorted by sent time, then row id.
    assert!(
        x.messages
            .windows(2)
            .all(|w| { (w[0].sent_utc, w[0].source_rowid) <= (w[1].sent_utc, w[1].source_rowid) })
    );
    assert_eq!(x.chats.len(), 3);
}

#[test]
fn plain_and_attributed_body_text() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());

    let asks = message(&x, guids::ALEX_ASKS);
    assert_eq!(asks.text.as_deref(), Some("Can you pick up the kids at 5?"));
    assert_eq!(asks.sender.as_deref(), Some(handles::ALEX));
    assert!(!asks.is_from_me);
    assert_eq!(asks.service, Service::IMessage);
    assert_eq!(asks.chat_guid.as_deref(), Some(chats::ALEX));
    assert_eq!(asks.source_rowid, 1);
    assert_eq!(asks.sent_utc, at(0));

    let only_body = message(&x, guids::ATTRIBUTED_ONLY);
    assert_eq!(
        only_body.text.as_deref(),
        Some("Running late, traffic on the bridge.")
    );

    let mine = message(&x, guids::ME_CONFIRMS);
    assert!(mine.is_from_me);
    assert_eq!(mine.sender, None);
    assert_eq!(mine.delivered_utc, Some(at(2) + Duration::seconds(2)));
    assert_eq!(mine.read_utc, Some(at(3)));
    assert_eq!(asks.delivered_utc, None);

    let sms = message(&x, guids::SMS_FALLBACK);
    assert_eq!(sms.service, Service::Sms);
    assert_eq!(sms.sender.as_deref(), Some(handles::ALEX));
}

#[test]
fn long_and_non_ascii_attributed_body_decodes() {
    let f = Fixture::new();
    let long = format!("Pickup moved \u{2014} caf\u{e9} at 5. {}", "x".repeat(300));
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "UPDATE message SET text = NULL, attributedBody = ?1 WHERE guid = ?2",
        rusqlite::params![testkit::attributed_body(&long), guids::ALEX_ASKS],
    )
    .unwrap();
    drop(conn);
    let x = f.run(&IngestOptions::default());
    assert_eq!(
        message(&x, guids::ALEX_ASKS).text.as_deref(),
        Some(long.as_str())
    );
}

#[test]
fn tapbacks_attach_to_their_targets() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());

    let loved = &message(&x, guids::ATTRIBUTED_ONLY).tapbacks;
    assert_eq!(loved.len(), 1);
    assert_eq!(loved[0].kind, TapbackKind::Love);
    assert_eq!(loved[0].from, None, "the device owner reacted");
    assert!(!loved[0].removed);
    assert_eq!(loved[0].at_utc, at(11));

    let liked = &message(&x, guids::ME_CONFIRMS).tapbacks;
    assert_eq!(liked.len(), 2);
    assert_eq!(liked[0].kind, TapbackKind::Like);
    assert!(!liked[0].removed);
    assert_eq!(liked[0].from.as_deref(), Some(handles::ALEX));
    assert_eq!(liked[1].kind, TapbackKind::Like);
    assert!(liked[1].removed, "3000-range type is a removal");
    assert_eq!(liked[1].at_utc, at(13));

    // `bp:` prefix.
    let emphasized = &message(&x, guids::IMAGE).tapbacks;
    assert_eq!(emphasized.len(), 1);
    assert_eq!(emphasized[0].kind, TapbackKind::Emphasize);

    let emoji = &message(&x, guids::EDITED).tapbacks;
    assert_eq!(emoji[0].kind, TapbackKind::Emoji("\u{1f642}".to_string()));

    let group = &message(&x, guids::GROUP_ME).tapbacks;
    assert_eq!(group[0].kind, TapbackKind::Laugh);
    assert_eq!(group[0].from.as_deref(), Some(handles::JORDAN));
}

#[test]
fn edit_history_is_oldest_first() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    let edited = message(&x, guids::EDITED);
    assert_eq!(edited.text.as_deref(), Some("See you at 6:30."));
    assert_eq!(
        edited.edit_history,
        [EditVersion {
            text: Some("See you at 6.".to_string()),
            at_utc: Some(at(20)),
        }]
    );
    assert_eq!(edited.edited_utc, Some(at(21)));
    assert!(!edited.unsent);
    assert_eq!(edited.unsent_parts, 0);

    // A message never edited has no history.
    let plain = message(&x, guids::ALEX_ASKS);
    assert!(plain.edit_history.is_empty());
    assert_eq!(plain.edited_utc, None);
}

#[test]
fn edit_history_with_several_versions() {
    let f = Fixture::new();
    let summary = testkit::edit_summary(&[
        (at(20), "See you at 6."),
        (at(20) + Duration::seconds(30), "See you at 6:15."),
        (at(21), "See you at 6:30."),
    ])
    .unwrap();
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "UPDATE message SET message_summary_info = ?1 WHERE guid = ?2",
        rusqlite::params![summary, guids::EDITED],
    )
    .unwrap();
    drop(conn);
    let x = f.run(&IngestOptions::default());
    let texts: Vec<Option<&str>> = message(&x, guids::EDITED)
        .edit_history
        .iter()
        .map(|v| v.text.as_deref())
        .collect();
    assert_eq!(texts, [Some("See you at 6."), Some("See you at 6:15.")]);
}

#[test]
fn fully_unsent_message_is_marked() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    let unsent = message(&x, guids::UNSENT);
    assert!(unsent.unsent);
    assert_eq!(unsent.text, None);
    // date_edited on a fully unsent row is the unsend time, not an edit.
    assert_eq!(unsent.unsent_utc, Some(testkit::unsent_at()));
    assert_eq!(unsent.edited_utc, None);
    assert!(unsent.edit_history.is_empty());
    assert!(!unsent.recently_deleted);
    assert_eq!(unsent.sender.as_deref(), Some(handles::ALEX));

    // An edited message is not unsent, so its date_edited stays an edit time.
    let edited = message(&x, guids::EDITED);
    assert_eq!(edited.unsent_utc, None);
    assert_eq!(edited.edited_utc, Some(at(21)));
}

#[test]
fn partly_unsent_message_without_edits_records_the_unsend_time() {
    let f = Fixture::new();
    // Two parts, the second one unsent at minute 3.
    let part = |lo: i64, le: i64| {
        let mut d = imessage_database::plist::Dictionary::new();
        d.insert(
            "lo".into(),
            imessage_database::plist::Value::Integer(lo.into()),
        );
        d.insert(
            "le".into(),
            imessage_database::plist::Value::Integer(le.into()),
        );
        imessage_database::plist::Value::Dictionary(d)
    };
    let mut otr = imessage_database::plist::Dictionary::new();
    otr.insert("0".into(), part(0, 10));
    otr.insert("1".into(), part(10, 8));
    let mut root = imessage_database::plist::Dictionary::new();
    root.insert(
        "otr".into(),
        imessage_database::plist::Value::Dictionary(otr),
    );
    root.insert(
        "rp".into(),
        imessage_database::plist::Value::Array(vec![imessage_database::plist::Value::Integer(
            1.into(),
        )]),
    );
    let mut summary = Vec::new();
    imessage_database::plist::Value::Dictionary(root)
        .to_writer_binary(&mut summary)
        .unwrap();
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "UPDATE message SET message_summary_info = ?1, date_edited = ?2 WHERE guid = ?3",
        rusqlite::params![summary, testkit::apple_nanos(at(3)), guids::ME_CONFIRMS],
    )
    .unwrap();
    drop(conn);
    let x = f.run(&IngestOptions::default());
    let m = message(&x, guids::ME_CONFIRMS);
    assert!(!m.unsent);
    assert_eq!(m.unsent_parts, 1);
    assert_eq!(m.unsent_utc, Some(at(3)));
    assert_eq!(m.edited_utc, None);
}

#[test]
fn inline_reply_points_at_its_originator() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    assert_eq!(
        message(&x, guids::INLINE_REPLY).reply_to_guid.as_deref(),
        Some(guids::ME_CONFIRMS)
    );
    assert_eq!(message(&x, guids::ALEX_ASKS).reply_to_guid, None);
}

#[test]
fn group_participants_and_senders() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    let group = x.chats.iter().find(|c| c.guid == chats::GROUP).unwrap();
    assert!(group.is_group);
    assert_eq!(group.display_name.as_deref(), Some(chats::GROUP_NAME));
    assert_eq!(
        group.participants,
        [handles::ALEX, handles::JORDAN, handles::SAM]
    );
    let alex_chat = x.chats.iter().find(|c| c.guid == chats::ALEX).unwrap();
    assert!(!alex_chat.is_group);
    assert_eq!(alex_chat.display_name, None);
    assert_eq!(alex_chat.participants, [handles::ALEX]);

    assert_eq!(
        message(&x, guids::GROUP_SAM).sender.as_deref(),
        Some(handles::SAM)
    );
    assert!(message(&x, guids::GROUP_ME).is_from_me);
}

#[test]
fn contacts_resolve_with_digit_fallback_and_email_case() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    let name = |key: &str| {
        x.handles
            .iter()
            .find(|h| h.key == key)
            .unwrap_or_else(|| panic!("handle {key} missing"))
            .display_name
            .clone()
    };
    assert_eq!(name(handles::ALEX).as_deref(), Some(names::ALEX));
    assert_eq!(name(handles::JORDAN).as_deref(), Some(names::JORDAN));
    assert_eq!(name(handles::SAM).as_deref(), Some(names::SAM));
    assert_eq!(name(handles::CLINIC).as_deref(), Some(names::CLINIC));
    assert_eq!(x.handles.len(), 4, "Alex's two rows are one handle");

    let alex = x.handles.iter().find(|h| h.key == handles::ALEX).unwrap();
    assert_eq!(alex.raw, handles::ALEX);
    assert_eq!(alex.service, None, "Alex has both iMessage and SMS rows");
    let jordan = x.handles.iter().find(|h| h.key == handles::JORDAN).unwrap();
    assert_eq!(jordan.service, Some(Service::IMessage));
}

#[test]
fn mac_address_book_resolves_the_same_names() {
    let f = Fixture::new();
    let mac = f.work("AddressBook-v22.abcddb");
    testkit::write_mac_address_book(&mac).unwrap();
    let book = ContactBook::open(&mac).unwrap();
    assert_eq!(book.name_for(handles::ALEX), Some(names::ALEX));
    assert_eq!(book.name_for(handles::JORDAN), Some(names::JORDAN));
    assert_eq!(
        book.name_for("SAM.placeholder@EXAMPLE.com"),
        Some(names::SAM)
    );
    assert_eq!(book.name_for(handles::CLINIC), Some(names::CLINIC));
    assert_eq!(book.name_for("+12025550142"), None);
    assert!(!sibling(&mac, "-wal").exists());
    assert!(!sibling(&mac, "-shm").exists());
}

#[test]
fn address_book_rejects_unknown_layout() {
    let f = Fixture::new();
    match ContactBook::open(&f.db) {
        Err(IngestError::AddressBook { .. }) => {}
        other => panic!("expected an address book error, got {other:?}"),
    }
}

#[test]
fn attachments_are_fetched_hashed_and_rendered() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());

    assert_eq!(
        message(&x, guids::IMAGE).attachment_guids,
        [attachments::PNG_GUID]
    );
    assert_eq!(
        message(&x, guids::HEIC_AND_AUDIO).attachment_guids,
        [attachments::HEIC_GUID, attachments::AUDIO_GUID]
    );
    assert_eq!(message(&x, guids::IMAGE).text, None, "placeholder removed");
    assert_eq!(x.attachments.len(), 3);

    let png = x
        .attachments
        .iter()
        .find(|a| a.guid == attachments::PNG_GUID)
        .unwrap();
    assert!(!png.missing);
    assert_eq!(png.message_guid, guids::IMAGE);
    assert_eq!(png.device_path.as_deref(), Some(attachments::PNG_PATH));
    assert_eq!(png.transfer_name.as_deref(), Some("IMG_0001.PNG"));
    assert_eq!(png.mime_type.as_deref(), Some("image/png"));
    assert_eq!(png.uti.as_deref(), Some("public.png"));
    assert_eq!(png.size_bytes, Some(testkit::PNG_1X1.len() as u64));
    assert_eq!(png.sha256, Some(sha256_bytes(testkit::PNG_1X1)));
    let local = png.local_path.as_ref().unwrap();
    assert!(local.starts_with(f.work("work").join("attachments")));
    assert_eq!(std::fs::read(local).unwrap(), testkit::PNG_1X1);
    assert_eq!(png.rendition, None, "PNG needs no rendition");

    let heic = x
        .attachments
        .iter()
        .find(|a| a.guid == attachments::HEIC_GUID)
        .unwrap();
    if f.heic_written {
        assert!(!heic.missing);
        let rendition = heic.rendition.as_ref().expect("sips made a JPEG");
        assert_eq!(rendition.mime_type, "image/jpeg");
        let jpeg = std::fs::read(&rendition.path).unwrap();
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(rendition.sha256, sha256_bytes(&jpeg));
    } else {
        assert!(heic.missing);
        assert_eq!(heic.rendition, None);
    }

    let audio = x
        .attachments
        .iter()
        .find(|a| a.guid == attachments::AUDIO_GUID)
        .unwrap();
    assert!(audio.missing);
    assert_eq!(audio.sha256, None);
    assert_eq!(audio.local_path, None);
    assert_eq!(audio.mime_type, None);
    assert!(
        x.record
            .notes
            .iter()
            .any(|n| n.contains(attachments::AUDIO_GUID) && n.contains("not in the source"))
    );
}

#[test]
fn heic_without_a_converter_keeps_going() {
    // The rendition step only runs when the original was found; a source that hands back a
    // HEIC that is not a real image makes `sips` fail, which must only add a note.
    struct BrokenHeic;
    impl AttachmentSource for BrokenHeic {
        fn fetch(&self, device_path: &str, dest_dir: &Path) -> crate::FetchResult {
            std::fs::create_dir_all(dest_dir)?;
            let dest = dest_dir.join("broken.heic");
            std::fs::write(&dest, b"not an image")?;
            Ok(Some((
                dest,
                HashedFile {
                    logical_path: device_path.to_string(),
                    sha256: sha256_bytes(b"not an image"),
                    size_bytes: 12,
                },
            )))
        }
    }
    let f = Fixture::new();
    let x = ingest(
        &f.db,
        None,
        &IngestOptions {
            chat_guids: vec![chats::ALEX.to_string()],
            ..IngestOptions::default()
        },
        &BrokenHeic,
        &f.work("work"),
        record(),
    )
    .unwrap();
    let heic = x
        .attachments
        .iter()
        .find(|a| a.guid == attachments::HEIC_GUID)
        .unwrap();
    assert!(!heic.missing);
    assert_eq!(heic.rendition, None);
    if crate::convert::sips_path().is_some() {
        assert!(x.record.notes.iter().any(|n| n.contains("No JPEG copy")));
    } else {
        // Windows with HEIC codecs reports the broken picture; without them, no converter.
        assert!(
            x.record
                .notes
                .iter()
                .any(|n| n.contains("No JPEG copy") || n.contains("no HEIC converter")),
            "{:?}",
            x.record.notes
        );
    }
}

#[test]
fn source_errors_mark_attachments_missing() {
    struct Failing;
    impl AttachmentSource for Failing {
        fn fetch(&self, _device_path: &str, _dest_dir: &Path) -> crate::FetchResult {
            Err("backup file could not be decrypted".into())
        }
    }
    let f = Fixture::new();
    let x = ingest(
        &f.db,
        None,
        &IngestOptions::default(),
        &Failing,
        &f.work("work"),
        record(),
    )
    .unwrap();
    assert!(x.attachments.iter().all(|a| a.missing));
    assert!(
        x.record
            .notes
            .iter()
            .any(|n| n.contains("could not be decrypted"))
    );
}

#[test]
fn recently_deleted_messages_are_kept_and_noted() {
    let f = Fixture::new();
    testkit::add_received_recently_deleted(&f.db).unwrap();
    let x = f.run(&IngestOptions::default());
    let deleted = message(&x, guids::RECENTLY_DELETED);
    assert_eq!(deleted.chat_guid.as_deref(), Some(chats::ALEX));
    assert!(deleted.recently_deleted);
    assert!(deleted.is_from_me);
    // delete_date stored in whole seconds.
    assert_eq!(deleted.deleted_utc, Some(at(testkit::RECENTLY_DELETED_AT)));
    // Being deleted is not an edit or an unsend.
    assert_eq!(deleted.edited_utc, None);
    assert!(!deleted.unsent);
    assert_eq!(deleted.unsent_utc, None);

    let received = message(&x, guids::RECENTLY_DELETED_RECEIVED);
    assert!(received.recently_deleted);
    assert!(!received.is_from_me);
    assert_eq!(received.sender.as_deref(), Some(handles::ALEX));
    assert_eq!(received.chat_guid.as_deref(), Some(chats::ALEX));
    assert_eq!(
        received.text.as_deref(),
        Some("Forget what I said about Saturday.")
    );
    // delete_date stored in nanoseconds, sub-second part kept.
    assert_eq!(
        received.deleted_utc,
        Some(at(testkit::RECEIVED_DELETED_AT) + Duration::milliseconds(250))
    );

    // Messages still in their chat are not marked.
    let plain = message(&x, guids::ALEX_ASKS);
    assert!(!plain.recently_deleted);
    assert_eq!(plain.deleted_utc, None);
    assert!(
        x.record
            .notes
            .iter()
            .any(|n| n.starts_with("2 included message(s)"))
    );
    assert!(
        x.record
            .notes
            .iter()
            .any(|n| n.contains("Recently Deleted"))
    );
}

#[test]
fn recently_deleted_without_a_delete_date_column_is_still_marked() {
    let f = Fixture::new();
    testkit::add_received_recently_deleted(&f.db).unwrap();
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute_batch("ALTER TABLE chat_recoverable_message_join DROP COLUMN delete_date;")
        .unwrap();
    drop(conn);
    let x = f.run(&IngestOptions::default());
    for guid in [guids::RECENTLY_DELETED, guids::RECENTLY_DELETED_RECEIVED] {
        let m = message(&x, guid);
        assert!(m.recently_deleted, "{guid}");
        assert_eq!(m.deleted_utc, None, "{guid}");
    }
}

#[test]
fn recently_deleted_messages_follow_the_chat_selection() {
    let f = Fixture::new();
    testkit::add_received_recently_deleted(&f.db).unwrap();
    let x = f.run(&IngestOptions {
        chat_guids: vec![chats::ALEX.to_string()],
        ..IngestOptions::default()
    });
    assert!(guids_of(&x).contains(&guids::RECENTLY_DELETED_RECEIVED));
    let x = f.run(&IngestOptions {
        chat_guids: vec![chats::GROUP.to_string()],
        ..IngestOptions::default()
    });
    assert!(!guids_of(&x).contains(&guids::RECENTLY_DELETED_RECEIVED));
    assert!(x.messages.iter().all(|m| !m.recently_deleted));
}

// ---------------------------------------------------------------- filters

#[test]
fn filter_by_phone_digits_selects_every_chat_with_that_person() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions {
        handles: vec!["+1 555 0100".to_string()],
        ..IngestOptions::default()
    });
    let chats: Vec<&str> = x.chats.iter().map(|c| c.guid.as_str()).collect();
    assert_eq!(chats, [chats::ALEX, chats::GROUP]);
    assert_eq!(x.messages.len(), 10 + 4);
    assert!(!guids_of(&x).contains(&guids::CLINIC_NOTICE));
}

#[test]
fn filter_by_last_ten_digits_and_email() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions {
        handles: vec!["202.555.0101".to_string()],
        ..IngestOptions::default()
    });
    assert_eq!(x.chats.len(), 1);
    assert_eq!(x.chats[0].guid, chats::GROUP);
    assert_eq!(x.messages.len(), 4);

    let x = f.run(&IngestOptions {
        handles: vec!["SAM.Placeholder@example.COM".to_string()],
        ..IngestOptions::default()
    });
    assert_eq!(x.chats[0].guid, chats::GROUP);
}

#[test]
fn filter_with_no_match_yields_nothing_and_a_note() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions {
        handles: vec!["+1 (202) 555-0142".to_string()],
        ..IngestOptions::default()
    });
    assert!(x.messages.is_empty());
    assert!(x.chats.is_empty());
    assert!(x.record.notes.iter().any(|n| n.contains("555-0142")));
}

#[test]
fn filter_by_chat_guid() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions {
        chat_guids: vec![chats::CLINIC.to_string()],
        ..IngestOptions::default()
    });
    assert_eq!(guids_of(&x), [guids::CLINIC_NOTICE]);
    assert_eq!(x.handles.len(), 1);
    assert_eq!(x.handles[0].display_name.as_deref(), Some(names::CLINIC));

    match f.try_run(&IngestOptions {
        chat_guids: vec!["iMessage;-;+15550177".to_string()],
        ..IngestOptions::default()
    }) {
        Err(IngestError::UnknownChat(guid)) => assert_eq!(guid, "iMessage;-;+15550177"),
        other => panic!("expected UnknownChat, got {other:?}"),
    }
}

#[test]
fn since_is_inclusive_and_until_is_exclusive() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions {
        since: Some(at(24 * 60)),
        until: Some(at(2 * 24 * 60 + 4)),
        ..IngestOptions::default()
    });
    assert_eq!(
        guids_of(&x),
        [guids::SMS_FALLBACK, guids::GROUP_ALEX, guids::GROUP_JORDAN]
    );
    // Tapbacks on included messages come along even when the selection is narrow.
    let x = f.run(&IngestOptions {
        since: Some(at(2)),
        until: Some(at(3)),
        ..IngestOptions::default()
    });
    assert_eq!(guids_of(&x), [guids::ME_CONFIRMS]);
    assert_eq!(x.messages[0].tapbacks.len(), 2);
    let selection = x.record.selection.as_deref().unwrap();
    assert!(selection.contains("not including"));
}

// ---------------------------------------------------------------- custody

#[test]
fn sources_are_never_modified() {
    let f = Fixture::new();
    let (db_hash, _) = sha256_file(&f.db).unwrap();
    let (book_hash, _) = sha256_file(&f.book).unwrap();
    let db_modified = std::fs::metadata(&f.db).unwrap().modified().unwrap();

    list_threads(&f.db, Some(&f.book)).unwrap();
    f.run(&IngestOptions::default());

    assert_eq!(sha256_file(&f.db).unwrap().0, db_hash);
    assert_eq!(sha256_file(&f.book).unwrap().0, book_hash);
    assert_eq!(
        std::fs::metadata(&f.db).unwrap().modified().unwrap(),
        db_modified
    );
    for path in [&f.db, &f.book] {
        for suffix in ["-wal", "-shm", "-journal"] {
            assert!(
                !sibling(path, suffix).exists(),
                "{suffix} appeared next to {}",
                path.display()
            );
        }
    }
    // Only the files we wrote are in the source folder.
    let mut names: Vec<String> = std::fs::read_dir(f.db.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["AddressBook.sqlitedb", "sms.db"]);
}

#[test]
fn record_lists_source_hashes_once_and_describes_the_selection() {
    let f = Fixture::new();
    let x = f.run(&IngestOptions::default());
    let (db_hash, db_size) = sha256_file(&f.db).unwrap();
    let (book_hash, _) = sha256_file(&f.book).unwrap();
    let db_entry = x
        .record
        .source_files
        .iter()
        .find(|h| h.sha256 == db_hash)
        .unwrap();
    assert_eq!(db_entry.logical_path, f.db.display().to_string());
    assert_eq!(db_entry.size_bytes, db_size);
    assert!(x.record.source_files.iter().any(|h| h.sha256 == book_hash));
    assert_eq!(x.record.selection.as_deref(), Some("all chats; all dates"));

    // The CLI may already have listed the database under its backup path.
    let mut pre = record();
    pre.source_files.push(HashedFile {
        logical_path: "HomeDomain/Library/SMS/sms.db".to_string(),
        sha256: db_hash.clone(),
        size_bytes: db_size,
    });
    pre.selection = Some("Alex, March".to_string());
    let x = ingest(
        &f.db,
        None,
        &IngestOptions::default(),
        &FsAttachmentSource::new(&f.files_root),
        &f.work("work2"),
        pre,
    )
    .unwrap();
    let matching: Vec<&HashedFile> = x
        .record
        .source_files
        .iter()
        .filter(|h| h.sha256 == db_hash)
        .collect();
    assert_eq!(matching.len(), 1);
    assert_eq!(matching[0].logical_path, "HomeDomain/Library/SMS/sms.db");
    assert_eq!(x.record.selection.as_deref(), Some("Alex, March"));
}

#[test]
fn work_dir_keeps_only_attachments_and_renditions() {
    let f = Fixture::new();
    f.run(&IngestOptions::default());
    let mut entries: Vec<String> = std::fs::read_dir(f.work("work"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    entries.sort();
    let expected: Vec<&str> = if f.heic_written {
        vec!["attachments", "renditions"]
    } else {
        vec!["attachments"]
    };
    assert_eq!(entries, expected, "database snapshots are removed");
}

#[test]
fn minimal_scenario() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sms.db");
    testkit::write_sms_db(&db, Scenario::Minimal).unwrap();
    let threads = list_threads(&db, None).unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].message_count, 2);
    let x = ingest(
        &db,
        None,
        &IngestOptions::default(),
        &FsAttachmentSource::new(dir.path()),
        &dir.path().join("work"),
        record(),
    )
    .unwrap();
    assert_eq!(guids_of(&x), [guids::ALEX_ASKS, guids::ME_CONFIRMS]);
    assert!(x.record.notes.is_empty());
}

#[test]
fn not_a_messages_database_is_an_error() {
    let f = Fixture::new();
    match list_threads(&f.book, None) {
        Err(IngestError::Database { path, .. }) => assert_eq!(path, f.book),
        other => panic!("expected a database error, got {other:?}"),
    }
    match list_threads(&f.work("nope.db"), None) {
        Err(IngestError::Io { .. }) => {}
        other => panic!("expected an io error, got {other:?}"),
    }
}

// ---------------------------------------------------------------- units

#[test]
fn handle_matching_rules() {
    assert!(handle_matches("+1 (202) 555-0101", "+12025550101"));
    assert!(handle_matches("202-555-0101", "+12025550101"));
    assert!(handle_matches("+15550100", "+15550100"));
    assert!(handle_matches("+1 555 0100", "+15550100"));
    assert!(
        !handle_matches("555-0100", "+15550100"),
        "short numbers need all digits"
    );
    assert!(!handle_matches("+12025550102", "+12025550101"));
    assert!(handle_matches(
        "Sam.Placeholder@Example.com",
        "sam.placeholder@example.com"
    ));
    assert!(!handle_matches(
        "sam@example.com",
        "sam.placeholder@example.com"
    ));
    assert!(!handle_matches("", "+15550100"));
    assert!(!handle_matches("+15550100", "alex@example.com"));
}

#[test]
fn apple_times_keep_nanoseconds_and_read_old_seconds() {
    use crate::convert::{apple_time, optional_apple_time};
    let t = at(0) + Duration::nanoseconds(123_456_789);
    assert_eq!(apple_time(testkit::apple_nanos(t)), Some(t));
    assert_eq!(apple_time(testkit::apple_secs(at(0))), Some(at(0)));
    assert_eq!(optional_apple_time(0), None);
    assert_eq!(
        apple_time(0).map(|t| t.to_rfc3339()),
        Some("2001-01-01T00:00:00+00:00".to_string())
    );
}

#[test]
fn fs_source_accepts_several_roots_and_refuses_parent_dirs() {
    let f = Fixture::new();
    let dest = f.work("dest");
    let roots = [
        f.files_root.clone(),
        f.files_root.join("Library/SMS"),
        f.files_root.join("Library/SMS/Attachments"),
    ];
    for root in roots {
        let source = FsAttachmentSource::new(&root);
        let (path, hashed) = source
            .fetch(attachments::PNG_PATH, &dest)
            .unwrap()
            .unwrap_or_else(|| panic!("not found under {}", root.display()));
        assert_eq!(std::fs::read(&path).unwrap(), testkit::PNG_1X1);
        assert_eq!(hashed.sha256, sha256_bytes(testkit::PNG_1X1));
    }
    let source = FsAttachmentSource::new(&f.files_root);
    let mac_path = "/Users/example/Library/SMS/Attachments/3a/10/\
                    E1000000-0000-4000-8000-000000000101/IMG_0001.PNG";
    assert!(source.fetch(mac_path, &dest).unwrap().is_some());
    assert!(
        source
            .fetch(attachments::AUDIO_PATH, &dest)
            .unwrap()
            .is_none()
    );
    assert!(
        source
            .fetch("~/Library/SMS/Attachments/../../../etc/hosts", &dest)
            .is_err()
    );
}

#[test]
fn text_cleanup_only_touches_placeholders() {
    use crate::convert::clean_text;
    assert_eq!(
        clean_text(Some("  spaced  ".into())).as_deref(),
        Some("  spaced  ")
    );
    assert_eq!(clean_text(Some("\u{FFFC}".into())), None);
    assert_eq!(
        clean_text(Some("\u{FFFC}\nLook at this".into())).as_deref(),
        Some("Look at this")
    );
    assert_eq!(clean_text(Some(String::new())), None);
}

#[test]
fn undecodable_edit_history_keeps_the_edit_time_and_adds_a_note() {
    let f = Fixture::new();
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "UPDATE message SET message_summary_info = X'00010203' WHERE guid = ?1",
        [guids::EDITED],
    )
    .unwrap();
    drop(conn);
    let x = f.run(&IngestOptions::default());
    let edited = message(&x, guids::EDITED);
    assert_eq!(edited.text.as_deref(), Some("See you at 6:30."));
    assert!(edited.edit_history.is_empty());
    assert_eq!(edited.edited_utc, Some(at(21)));
    assert!(
        x.record
            .notes
            .iter()
            .any(|n| n.contains(guids::EDITED) && n.contains("could not be decoded"))
    );
}

#[test]
fn unidentified_group_senders_get_no_invented_raw_id() {
    let f = Fixture::new();
    let conn = rusqlite::Connection::open(&f.db).unwrap();
    conn.execute(
        "UPDATE message SET handle_id = 0 WHERE guid = ?1",
        [guids::GROUP_SAM],
    )
    .unwrap();
    conn.execute(
        "UPDATE message SET handle_id = 99 WHERE guid = ?1",
        [guids::GROUP_JORDAN],
    )
    .unwrap();
    drop(conn);
    let x = f.run(&IngestOptions::default());
    for (guid, id) in [(guids::GROUP_SAM, 0), (guids::GROUP_JORDAN, 99)] {
        let key = format!("{UNKNOWN_SENDER_KEY_PREFIX}{id}");
        assert_eq!(message(&x, guid).sender.as_deref(), Some(key.as_str()));
        let h = x
            .handles
            .iter()
            .find(|h| h.key == key)
            .unwrap_or_else(|| panic!("handle {key}"));
        assert_eq!(h.raw, "", "nothing was stored on the device for {key}");
        assert_eq!(h.display_name, None);
    }
}

#[test]
fn thread_listing_copies_into_the_given_scratch_folder() {
    let f = Fixture::new();
    let scratch = f.work("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let threads = list_threads_in(&f.db, Some(&f.book), Some(&scratch)).unwrap();
    assert!(!threads.is_empty());
    // Copies live only inside the given folder and are gone afterwards.
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);

    // A scratch "folder" that is a file cannot hold copies, so the listing fails instead of
    // quietly using the system temp folder.
    let not_a_dir = f.work("not-a-dir");
    std::fs::write(&not_a_dir, b"x").unwrap();
    assert!(list_threads_in(&f.db, None, Some(&not_a_dir)).is_err());
    assert!(list_threads_in(&f.db, Some(&f.book), Some(&not_a_dir)).is_err());
}
