//! Vault tests. All data is fictional.

use std::fs;
use std::path::Path;

use rusqlite::params;
use secrecy::SecretString;

use crate::testkit::{PHOTO_BYTES, RENDITION_BYTES, at, fast_kdf, sample_extraction};
use crate::*;

fn pass(s: &str) -> SecretString {
    SecretString::from(s.to_string())
}

fn new_vault(root: &Path) -> Vault {
    Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &pass("correct horse battery"),
        fast_kdf(),
    )
    .expect("create vault")
}

fn guids(msgs: &[Message]) -> Vec<&str> {
    msgs.iter().map(|m| m.guid.as_str()).collect()
}

fn search(v: &Vault, text: &str) -> Vec<String> {
    v.messages(&MessageQuery {
        text: Some(text.to_string()),
        ..MessageQuery::default()
    })
    .unwrap_or_else(|e| panic!("search {text:?} failed: {e}"))
    .into_iter()
    .map(|m| m.guid)
    .collect()
}

#[test]
fn create_open_and_wrong_passphrase() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    {
        let v = new_vault(root.path());
        assert_eq!(v.case_name(), "Example v. Example");
        assert_eq!(v.config().kdf.params, fast_kdf());
    }
    assert!(dir.join(VAULT_JSON).is_file());
    assert!(dir.join(VAULT_DB).is_file());
    assert!(dir.join(BLOBS_DIR).is_dir());

    let json = fs::read_to_string(dir.join(VAULT_JSON)).expect("read vault.json");
    assert!(!json.contains("correct horse"));
    assert!(json.contains("argon2id"));

    let v = Vault::open(&dir, &pass("correct horse battery")).expect("open");
    assert_eq!(v.case_name(), "Example v. Example");
    drop(v);

    match Vault::open(&dir, &pass("wrong horse battery")) {
        Err(VaultError::WrongPassphrase) => {}
        other => panic!("expected WrongPassphrase, got {other:?}"),
    }
    // The vault still opens after a failed attempt.
    Vault::open(&dir, &pass("correct horse battery")).expect("reopen");

    // Creating over a vault, or opening a non-vault, fails clearly.
    assert!(matches!(
        Vault::create_with_params(&dir, "x", &pass("p"), fast_kdf()),
        Err(VaultError::FolderNotEmpty(_))
    ));
    assert!(matches!(
        Vault::open(root.path(), &pass("p")),
        Err(VaultError::NotAVault(_))
    ));
    assert!(matches!(
        Vault::create_with_params(&root.path().join("empty-pass"), "x", &pass(""), fast_kdf()),
        Err(VaultError::InvalidInput(_))
    ));
}

#[test]
fn default_kdf_params_are_strong() {
    assert_eq!(KdfParams::default().m_cost_kib, 64 * 1024);
    assert_eq!(KdfParams::default().t_cost, 3);
    assert_eq!(KdfParams::default().p_cost, 1);
}

#[test]
fn database_is_encrypted_and_has_fts5() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = new_vault(root.path());

    let cipher: String = v
        .conn()
        .query_row("PRAGMA cipher_version", [], |r| r.get(0))
        .expect("cipher_version");
    assert!(!cipher.is_empty());
    let fts5: i64 = v
        .conn()
        .query_row("SELECT sqlite_compileoption_used('ENABLE_FTS5')", [], |r| {
            r.get(0)
        })
        .expect("compile option");
    assert_eq!(fts5, 1);
    v.conn()
        .execute_batch("CREATE VIRTUAL TABLE temp.probe USING fts5(x); INSERT INTO temp.probe VALUES ('hello world');")
        .expect("fts5 works");
    drop(v);

    let bytes = fs::read(root.path().join("case").join(VAULT_DB)).expect("read db");
    assert!(bytes.len() >= 16);
    assert_ne!(&bytes[..16], b"SQLite format 3\0");
    // Plain SQLite (no key) cannot read it.
    let plain =
        rusqlite::Connection::open(root.path().join("case").join(VAULT_DB)).expect("open plain");
    assert!(
        plain
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                .get::<_, i64>(0))
            .is_err()
    );
}

#[test]
fn import_round_trip() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let ex = sample_extraction(&root.path().join("work"), "rec-1");

    let s = v.import_extraction(&ex).expect("import");
    assert!(s.record_added);
    assert_eq!(s.handles_added, 2);
    assert_eq!(s.chats_added, 2);
    assert_eq!(s.messages_added, 6);
    assert_eq!(s.attachments_added, 2);
    assert_eq!(s.blobs_stored, 2);
    assert_eq!(s.attachments_missing, 1);
    assert_eq!(s.hash_mismatches, 0);
    assert_eq!(s.notes.len(), 1);
    assert!(s.notes[0].contains("ATT-0002"));

    // Everything comes back exactly as it went in.
    assert_eq!(
        v.messages(&MessageQuery::default()).expect("messages"),
        ex.messages
    );
    assert_eq!(
        v.extraction_records().expect("records"),
        vec![ex.record.clone()]
    );
    let mut handles = ex.handles.clone();
    handles.sort_by(|a, b| a.key.cmp(&b.key));
    assert_eq!(v.handles().expect("handles"), handles);
    let mut chats = ex.chats.clone();
    chats.sort_by(|a, b| a.guid.cmp(&b.guid));
    assert_eq!(v.chats().expect("chats"), chats);
    for a in &ex.attachments {
        assert_eq!(v.attachment(&a.guid).expect("attachment").as_ref(), Some(a));
    }
    let m4 = v.message("MSG-0004").expect("message").expect("present");
    assert_eq!(
        v.attachments_for(&[m4]).expect("attachments"),
        ex.attachments
    );
    assert!(v.attachment("ATT-none").expect("lookup").is_none());

    // Tapbacks, edits, unsent markers and replies survive.
    let m1 = v.message("MSG-0001").expect("m1").expect("present");
    assert_eq!(m1.tapbacks.len(), 2);
    assert_eq!(m1.tapbacks[1].kind, TapbackKind::Emoji("👍".into()));
    let m2 = v.message("MSG-0002").expect("m2").expect("present");
    assert_eq!(m2.edit_history.len(), 2);
    assert_eq!(m2.reply_to_guid.as_deref(), Some("MSG-0001"));
    let m3 = v.message("MSG-0003").expect("m3").expect("present");
    assert!(m3.unsent);
    assert_eq!(m3.service, Service::Sms);

    // Blobs decrypt to the original bytes.
    assert_eq!(
        v.read_blob(&hash::sha256_bytes(PHOTO_BYTES))
            .expect("photo"),
        PHOTO_BYTES
    );
    assert_eq!(
        v.read_blob(&hash::sha256_bytes(RENDITION_BYTES))
            .expect("rendition"),
        RENDITION_BYTES
    );
    assert!(v.has_blob(&hash::sha256_bytes(PHOTO_BYTES)).expect("has"));
    // Blob files are not plaintext.
    let blob_file = root
        .path()
        .join("case")
        .join(BLOBS_DIR)
        .join(format!("{}.bin", hash::sha256_bytes(PHOTO_BYTES)));
    let sealed = fs::read(blob_file).expect("blob file");
    assert!(!sealed.windows(10).any(|w| w == b"fictional "));

    let notes = v.import_notes().expect("notes");
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].attachment_guid.as_deref(), Some("ATT-0002"));
    assert_eq!(notes[0].record_id, "rec-1");

    // Survives closing and reopening.
    drop(v);
    let v = Vault::open(&root.path().join("case"), &pass("correct horse battery")).expect("open");
    assert_eq!(
        v.messages(&MessageQuery::default()).expect("messages"),
        ex.messages
    );
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn reimport_is_idempotent_but_keeps_each_record() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let ex = sample_extraction(&root.path().join("work"), "rec-1");
    v.import_extraction(&ex).expect("first import");

    // The very same record again: nothing new.
    let again = v.import_extraction(&ex).expect("same import");
    assert!(!again.record_added);
    assert_eq!(again.messages_added, 0);
    assert_eq!(again.messages_already_present, 6);
    assert_eq!(again.attachments_added, 0);
    assert_eq!(again.attachments_already_present, 2);
    assert_eq!(again.blobs_stored, 0);
    assert_eq!(v.extraction_records().expect("records").len(), 1);

    // A second run (new record id) of the same data: record kept, messages not duplicated.
    let mut second = sample_extraction(&root.path().join("work2"), "rec-2");
    second.record.extracted_at_utc = at(11, 8, 0, 0);
    second.messages[0].tapbacks.push(Tapback {
        from: Some("+15550100".into()),
        kind: TapbackKind::Laugh,
        removed: false,
        at_utc: at(5, 10, 0, 0),
    });
    let s2 = v.import_extraction(&second).expect("second run");
    assert!(s2.record_added);
    assert_eq!(s2.messages_added, 0);
    assert_eq!(s2.messages_already_present, 6);
    assert_eq!(s2.messages_changed, 1);
    assert!(s2.notes.iter().any(|n| n.contains("MSG-0001")));
    assert_eq!(v.extraction_records().expect("records").len(), 2);
    assert_eq!(
        v.messages(&MessageQuery::default()).expect("messages"),
        ex.messages
    );
    let sources: i64 = v
        .conn()
        .query_row("SELECT count(*) FROM message_sources", [], |r| r.get(0))
        .expect("count");
    assert_eq!(sources, 12);
    let fts_rows: i64 = v
        .conn()
        .query_row("SELECT count(*) FROM message_fts", [], |r| r.get(0))
        .expect("count");
    assert_eq!(fts_rows, 6);

    // A record id reused with different content is refused.
    let mut conflict = sample_extraction(&root.path().join("work3"), "rec-1");
    conflict.record.host = Some("other host".into());
    assert!(matches!(
        v.import_extraction(&conflict),
        Err(VaultError::RecordConflict(_))
    ));
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn attachment_hash_is_checked_and_filled_in_later() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let work = root.path().join("work");
    let ex = sample_extraction(&work, "rec-1");
    fs::write(work.join("IMG_0001.JPG"), b"altered bytes").expect("alter");

    let s = v.import_extraction(&ex).expect("import");
    assert_eq!(s.hash_mismatches, 1);
    assert_eq!(s.blobs_stored, 1); // only the rendition
    assert!(
        s.notes
            .iter()
            .any(|n| n.contains("ATT-0001") && n.contains("bytes not stored"))
    );
    assert!(matches!(
        v.read_blob(&hash::sha256_bytes(PHOTO_BYTES)),
        Err(VaultError::BlobMissing(_))
    ));
    assert!(matches!(
        v.read_blob(&hash::sha256_bytes(b"altered bytes")),
        Err(VaultError::BlobMissing(_))
    ));

    // A later run with the right bytes fills them in.
    let ex2 = sample_extraction(&root.path().join("work2"), "rec-2");
    let s2 = v.import_extraction(&ex2).expect("second import");
    assert_eq!(s2.blobs_stored, 1);
    assert_eq!(
        v.read_blob(&hash::sha256_bytes(PHOTO_BYTES))
            .expect("photo"),
        PHOTO_BYTES
    );
    assert!(s2.notes.iter().any(|n| n.contains("added from this one")));
}

#[test]
fn full_text_search_handles_user_input() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");

    assert_eq!(search(&v, "pickup"), ["MSG-0001"]);
    assert_eq!(search(&v, "PICKUP friday"), ["MSG-0001"]);
    assert_eq!(search(&v, r#""be there""#), ["MSG-0002"]);
    assert_eq!(search(&v, r#""there be""#), Vec::<String>::new());
    assert_eq!(search(&v, "pick*"), ["MSG-0001"]);
    assert_eq!(search(&v, "Saturday OR photo"), ["MSG-0004", "MSG-0005"]);
    assert_eq!(search(&v, "practice NOT saturday"), Vec::<String>::new());
    // Sender names and raw handles are searchable; m3 has no text but Alex sent it.
    assert_eq!(search(&v, "Alex"), ["MSG-0001", "MSG-0003", "MSG-0004"]);
    assert_eq!(search(&v, "sam@example.com"), ["MSG-0005"]);
    // Subject, with and without the accent.
    assert_eq!(search(&v, "café"), ["MSG-0004"]);
    assert_eq!(search(&v, "cafe"), ["MSG-0004"]);
    // Quotes and odd characters never cause an error.
    assert_eq!(search(&v, r#""school""#), ["MSG-0004"]);
    assert_eq!(search(&v, r#"school""#), ["MSG-0004"]);
    assert_eq!(search(&v, "don't"), ["MSG-0001"]);
    assert_eq!(search(&v, "5:30"), ["MSG-0001"]);
    for odd in [
        "\"",
        "\"\"\"",
        "(",
        ")",
        "*",
        "NOT",
        "AND OR",
        "a\"b",
        "'; DROP TABLE messages; --",
        "NEAR(a b)",
        "col:umn",
        "^start",
        "-x",
        "{x}",
        "!!!",
        "\\",
        "\u{0}",
    ] {
        search(&v, odd);
    }
    assert_eq!(search(&v, "!!!"), Vec::<String>::new());
    // Blank text means no text filter.
    assert_eq!(search(&v, "  ").len(), 6);
    assert_eq!(v.messages(&MessageQuery::default()).expect("all").len(), 6);
}

#[test]
fn message_filters() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");

    let q = |q: MessageQuery| v.messages(&q).expect("query");
    let by_chat = q(MessageQuery {
        chat_guids: vec!["iMessage;+;chat-example-001".into()],
        ..MessageQuery::default()
    });
    // Same sent time: ordered by source_rowid.
    assert_eq!(guids(&by_chat), ["MSG-0005", "MSG-0006"]);

    let sam = q(MessageQuery {
        handle_keys: vec!["sam@example.com".into()],
        ..MessageQuery::default()
    });
    assert_eq!(guids(&sam), ["MSG-0005", "MSG-0006"]);

    let one_to_one_with_alex = q(MessageQuery {
        chat_guids: vec!["iMessage;-;+15550100".into()],
        handle_keys: vec!["+15550100".into()],
        ..MessageQuery::default()
    });
    assert_eq!(
        guids(&one_to_one_with_alex),
        ["MSG-0001", "MSG-0002", "MSG-0003", "MSG-0004"]
    );

    let window = q(MessageQuery {
        since: Some(at(1, 17, 5, 0)),
        until: Some(at(3, 12, 0, 0)),
        ..MessageQuery::default()
    });
    assert_eq!(guids(&window), ["MSG-0002", "MSG-0003", "MSG-0004"]);

    let limited = q(MessageQuery {
        limit: Some(2),
        ..MessageQuery::default()
    });
    assert_eq!(guids(&limited), ["MSG-0001", "MSG-0002"]);

    let combined = q(MessageQuery {
        handle_keys: vec!["+15550100".into()],
        since: Some(at(2, 0, 0, 0)),
        text: Some("photo".into()),
        ..MessageQuery::default()
    });
    assert_eq!(guids(&combined), ["MSG-0004"]);
}

#[test]
fn overlay_tags_and_notes_leave_raw_rows_alone() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let ex = sample_extraction(&root.path().join("work"), "rec-1");
    v.import_extraction(&ex).expect("import");
    let before: Vec<String> = v
        .conn()
        .prepare("SELECT content_sha256 FROM messages ORDER BY id")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("rows");

    assert!(v.add_tag("MSG-0001", TAG_PRESETS[1]).expect("tag"));
    assert!(!v.add_tag("MSG-0001", TAG_PRESETS[1]).expect("tag again"));
    assert!(v.add_tag("MSG-0001", "  Late pickup ").expect("custom tag"));
    assert!(v.add_tag("MSG-0005", TAG_PRESETS[1]).expect("tag"));
    assert_eq!(
        v.tags_for("MSG-0001").expect("tags"),
        ["Late pickup", "Missed Exchange"]
    );
    assert_eq!(
        v.messages_with_tag("Missed Exchange").expect("tagged"),
        ["MSG-0001", "MSG-0005"]
    );
    assert!(v.remove_tag("MSG-0005", "Missed Exchange").expect("remove"));
    assert!(
        !v.remove_tag("MSG-0005", "Missed Exchange")
            .expect("remove again")
    );
    let names = v.tag_names().expect("names");
    assert_eq!(&names[..8], &TAG_PRESETS);
    assert_eq!(names[8], "Late pickup");

    let note = v.add_note("MSG-0002", "He arrived at 6:10.").expect("note");
    assert_eq!(v.notes_for("MSG-0002").expect("notes"), vec![note]);

    assert!(matches!(
        v.add_tag("MSG-none", "x"),
        Err(VaultError::NotFound(_))
    ));
    assert!(matches!(
        v.add_tag("MSG-0001", "   "),
        Err(VaultError::InvalidInput(_))
    ));
    assert!(matches!(
        v.add_note("MSG-0001", ""),
        Err(VaultError::InvalidInput(_))
    ));

    let after: Vec<String> = v
        .conn()
        .prepare("SELECT content_sha256 FROM messages ORDER BY id")
        .expect("prepare")
        .query_map([], |r| r.get(0))
        .expect("query")
        .collect::<rusqlite::Result<_>>()
        .expect("rows");
    assert_eq!(before, after);
    assert_eq!(
        v.messages(&MessageQuery::default()).expect("messages"),
        ex.messages
    );

    let actions: Vec<String> = v
        .audit_log()
        .expect("audit")
        .into_iter()
        .map(|e| e.action)
        .collect();
    assert_eq!(
        actions,
        [
            "vault_created",
            "extraction_imported",
            "tag_added",
            "tag_added",
            "tag_added",
            "tag_removed",
            "note_added"
        ]
    );
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn blob_tampering_is_detected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    let blobs = root.path().join("case").join(BLOBS_DIR);
    let photo = hash::sha256_bytes(PHOTO_BYTES);
    let rendition = hash::sha256_bytes(RENDITION_BYTES);
    let photo_file = blobs.join(format!("{photo}.bin"));
    let rendition_file = blobs.join(format!("{rendition}.bin"));

    // Flip one byte of the photo blob.
    let mut bytes = fs::read(&photo_file).expect("read");
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0x01;
    fs::write(&photo_file, &bytes).expect("write");
    assert!(matches!(
        v.read_blob(&photo),
        Err(VaultError::BlobTampered(_))
    ));

    // Put the (valid) rendition blob under the photo's name: AAD binding catches it.
    fs::copy(&rendition_file, &photo_file).expect("swap");
    assert!(matches!(
        v.read_blob(&photo),
        Err(VaultError::BlobTampered(_))
    ));

    fs::remove_file(&rendition_file).expect("remove");
    let report = v.verify().expect("verify");
    assert_eq!(report.blobs_checked, 2);
    assert_eq!(report.blobs_ok, 0);
    assert_eq!(report.blobs_bad, vec![photo]);
    assert_eq!(report.blobs_missing, vec![rendition]);
    assert!(report.audit_chain_ok);
    assert!(!report.is_ok());

    // Malformed hashes cannot reach the file system.
    assert!(matches!(
        v.read_blob(&Sha256Hex("../vault".into())),
        Err(VaultError::InvalidHash(_))
    ));
}

#[test]
fn audit_tampering_is_detected() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    v.add_tag("MSG-0001", "Contradiction").expect("tag");
    v.add_note("MSG-0001", "Compare with the March 3 email.")
        .expect("note");

    let events = v.audit_log().expect("audit");
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].prev_hash.0, GENESIS_HASH);
    for pair in events.windows(2) {
        assert_eq!(pair[1].prev_hash, pair[0].hash);
        assert_eq!(pair[1].seq, pair[0].seq + 1);
    }
    let report = v.verify().expect("verify");
    assert!(report.audit_chain_ok);
    assert_eq!(report.audit_entries, 4);

    // Edit an event's details.
    v.conn()
        .execute(
            "UPDATE audit_log SET detail_json = ?1 WHERE seq = 3",
            params![r#"{"message_guid":"MSG-0002","tag":"Contradiction"}"#],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert!(!report.audit_chain_ok);
    assert_eq!(report.audit_first_bad_seq, Some(3));

    // Restore it, then delete an event from the middle instead.
    v.conn()
        .execute(
            "UPDATE audit_log SET detail_json = ?1 WHERE seq = 3",
            params![events[2].detail_json],
        )
        .expect("restore");
    assert!(v.verify().expect("verify").audit_chain_ok);
    v.conn()
        .execute("DELETE FROM audit_log WHERE seq = 2", [])
        .expect("delete");
    let report = v.verify().expect("verify");
    assert_eq!(report.audit_first_bad_seq, Some(3));
}

#[test]
fn default_kdf_round_trip() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    Vault::create(&dir, "Example default", &pass("a long example passphrase")).expect("create");
    let v = Vault::open(&dir, &pass("a long example passphrase")).expect("open");
    assert_eq!(v.config().kdf.params, KdfParams::DEFAULT);
    drop(v);
    assert!(matches!(
        Vault::open(&dir, &pass("a long example passphrasE")),
        Err(VaultError::WrongPassphrase)
    ));
    // vault.db missing: not a vault.
    fs::remove_file(dir.join(VAULT_DB)).expect("remove");
    assert!(matches!(
        Vault::open(&dir, &pass("a long example passphrase")),
        Err(VaultError::NotAVault(_))
    ));
}

#[test]
fn refused_attachment_bytes_are_never_claimed() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let work = root.path().join("work");
    let ex = sample_extraction(&work, "rec-1");
    fs::write(work.join("IMG_0001.JPG"), b"other bytes").expect("alter");
    v.import_extraction(&ex).expect("import");

    let a = v.attachment("ATT-0001").expect("query").expect("row");
    assert_eq!(
        a.sha256, None,
        "a hash the vault never held is not recorded"
    );
    assert!(!a.missing, "the file was in the source");
    assert_eq!(
        v.attachment_bytes("ATT-0001").expect("status"),
        Some(AttachmentBytes::HashMismatch)
    );
    assert!(
        AttachmentBytes::HashMismatch
            .words()
            .contains("did not match its recorded SHA-256")
    );
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");

    // A file that cannot be read is recorded as such, not as stored.
    let root2 = tempfile::tempdir().expect("tempdir");
    let mut v2 = new_vault(root2.path());
    let work2 = root2.path().join("work");
    let ex2 = sample_extraction(&work2, "rec-1");
    fs::remove_file(work2.join("IMG_0001.JPG")).expect("remove");
    fs::remove_file(work2.join("IMG_0001.png")).expect("remove rendition");
    v2.import_extraction(&ex2).expect("import");
    let a2 = v2.attachment("ATT-0001").expect("query").expect("row");
    assert_eq!(a2.sha256, None);
    assert_eq!(a2.rendition, None, "an unstored rendition is not recorded");
    assert_eq!(
        v2.attachment_bytes("ATT-0001").expect("status"),
        Some(AttachmentBytes::Unreadable)
    );
    assert!(v2.verify().expect("verify").is_ok());

    // The right bytes from a later run fill the row in.
    let ex3 = sample_extraction(&root.path().join("work3"), "rec-3");
    v.import_extraction(&ex3).expect("second import");
    assert_eq!(
        v.attachment_bytes("ATT-0001").expect("status"),
        Some(AttachmentBytes::Stored)
    );
    assert_eq!(
        v.attachment("ATT-0001")
            .expect("query")
            .expect("row")
            .sha256,
        Some(hash::sha256_bytes(PHOTO_BYTES))
    );
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn attachment_claiming_bytes_the_vault_lacks_fails_verify() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    let made_up = hash::sha256_bytes(b"bytes the vault never held");
    v.conn()
        .execute(
            "UPDATE attachments SET sha256 = ?1 WHERE guid = 'ATT-0001'",
            [&made_up.0],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert_eq!(
        report.attachments_without_bytes,
        vec!["ATT-0001".to_string()]
    );
    assert!(!report.is_ok());
}

#[test]
fn raw_row_edits_fail_verify() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    v.add_tag("MSG-0001", "Contradiction").expect("tag");
    let clean = v.verify().expect("verify");
    assert!(clean.is_ok(), "{clean:?}");
    assert_eq!(clean.raw_digest_matches, Some(true));
    assert!(clean.messages_checked >= 4);
    let head = v.audit_log().expect("audit").last().cloned();

    // Message text edited: the row no longer hashes to its import digest.
    v.conn()
        .execute(
            "UPDATE messages SET text = 'I will NOT be at pickup' WHERE guid = 'MSG-0001'",
            [],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert_eq!(report.messages_altered, vec!["MSG-0001".to_string()]);
    assert_eq!(report.raw_digest_matches, Some(false));
    assert!(!report.is_ok());

    // Even with its content hash rewritten to match, the raw digest catches it.
    let m = v.message("MSG-0001").expect("query").expect("message");
    let sha = hash::sha256_bytes(serde_json::to_string(&m).expect("json").as_bytes());
    v.conn()
        .execute(
            "UPDATE messages SET content_sha256 = ?1 WHERE guid = 'MSG-0001'",
            [&sha.0],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert!(report.messages_altered.is_empty());
    assert_eq!(report.raw_digest_matches, Some(false));
    assert!(!report.is_ok());

    // Source-file hashes in a custody record are covered too.
    let root2 = tempfile::tempdir().expect("tempdir");
    let mut v2 = new_vault(root2.path());
    v2.import_extraction(&sample_extraction(&root2.path().join("work"), "rec-1"))
        .expect("import");
    v2.conn()
        .execute(
            "UPDATE extraction_records SET record_json = replace(record_json, 'sms.db', 'sms2.db')",
            [],
        )
        .expect("tamper");
    let report = v2.verify().expect("verify");
    assert_eq!(report.raw_digest_matches, Some(false));
    assert!(!report.is_ok());

    // The audit head did not move, so an exhibit anchored to it is refused by verify instead.
    assert_eq!(v.audit_log().expect("audit").last().cloned(), head);
}

#[test]
fn case_name_must_match_the_encrypted_copy() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    drop(new_vault(root.path()));
    let path = dir.join(VAULT_JSON);
    let json = fs::read_to_string(&path).expect("read");
    fs::write(&path, json.replace("Example v. Example", "Other v. Other")).expect("write");
    match Vault::open(&dir, &pass("correct horse battery")) {
        Err(VaultError::Corrupt(msg)) => assert!(msg.contains("case name"), "{msg}"),
        other => panic!("expected Corrupt, got {other:?}"),
    }
    fs::write(&path, json).expect("restore");
    Vault::open(&dir, &pass("correct horse battery")).expect("opens again");
}

#[test]
fn schema_1_vault_is_upgraded_on_open() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    {
        let mut v = new_vault(root.path());
        v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
            .expect("import");
        crate::tests_phase2::downgrade_to_schema_2(v.conn());
        v.conn()
            .execute_batch(
                "ALTER TABLE attachments DROP COLUMN bytes_status;
                 UPDATE case_meta SET value = '1' WHERE key = 'schema_version';",
            )
            .expect("downgrade");
    }
    let v = Vault::open(&dir, &pass("correct horse battery")).expect("open upgrades");
    assert_eq!(
        v.attachment_bytes("ATT-0001").expect("status"),
        Some(AttachmentBytes::Stored)
    );
    assert_eq!(
        v.attachment_bytes("ATT-0002").expect("status"),
        Some(AttachmentBytes::NotInSource)
    );
    let log = v.audit_log().expect("audit");
    assert_eq!(
        log.last().map(|e| e.action.as_str()),
        Some("schema_upgraded")
    );
    assert!(v.verify().expect("verify").is_ok());
}
