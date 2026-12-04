//! Schema 4: machine transcripts of audio attachments. All data is fictional.

use std::fs;
use std::path::Path;

use rusqlite::Connection;
use secrecy::SecretString;

use crate::testkit::{at, fast_kdf, sample_extraction};
use crate::*;

const PASS: &str = "correct horse battery";

/// Fictional bytes of a voice note.
const VOICE_BYTES: &[u8] = b"caff\x00\x01\x00\x00fictional voice note from Alex Example";

fn pass() -> SecretString {
    SecretString::from(PASS.to_string())
}

fn voice_sha() -> Sha256Hex {
    hash::sha256_bytes(VOICE_BYTES)
}

/// The sample extraction plus a voice note on MSG-0005 and the same audio forwarded on
/// MSG-0006 (one transcript serves both).
fn extraction_with_voice_note(root: &Path) -> MessageExtraction {
    let work = root.join("work");
    let mut ex = sample_extraction(&work, "rec-1");
    let path = work.join("Audio Message.caf");
    fs::write(&path, VOICE_BYTES).expect("write audio");
    let audio = |guid: &str, message: &str, uti: Option<&str>, name: &str| Attachment {
        guid: guid.into(),
        message_guid: message.into(),
        device_path: Some(format!("~/Library/SMS/Attachments/ef/33/{guid}/{name}")),
        transfer_name: Some(name.into()),
        mime_type: None,
        uti: uti.map(str::to_string),
        size_bytes: Some(VOICE_BYTES.len() as u64),
        sha256: Some(voice_sha()),
        local_path: Some(path.clone()),
        rendition: None,
        missing: false,
    };
    ex.attachments.push(audio(
        "ATT-0003",
        "MSG-0005",
        Some("com.apple.coreaudio-format"),
        "Audio Message.caf",
    ));
    ex.attachments.push(audio(
        "ATT-0004",
        "MSG-0006",
        None,
        "PTT-20240302-WA0001.opus",
    ));
    for m in &mut ex.messages {
        match m.guid.as_str() {
            "MSG-0005" => m.attachment_guids.push("ATT-0003".into()),
            "MSG-0006" => m.attachment_guids.push("ATT-0004".into()),
            _ => {}
        }
    }
    ex
}

fn vault_with_voice_note(root: &Path) -> Vault {
    let mut v = Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &pass(),
        fast_kdf(),
    )
    .expect("create vault");
    v.import_extraction(&extraction_with_voice_note(root))
        .expect("import");
    v
}

fn transcript(text: &str) -> Transcript {
    Transcript {
        text: text.into(),
        language: None,
        segments: vec![TranscriptSegment {
            start_ms: 120,
            end_ms: 3_400,
            text: text.into(),
        }],
        engine: "sherpa-onnx 1.12.0".into(),
        model_id: "parakeet-v3-int8".into(),
        duration_ms: 3_600,
        created_utc: at(9, 10, 0, 0),
        incomplete: false,
    }
}

fn search(v: &Vault, text: &str) -> Vec<String> {
    let q = MessageQuery {
        text: Some(text.into()),
        ..MessageQuery::default()
    };
    let mut guids: Vec<String> = v
        .messages(&q)
        .expect("search")
        .into_iter()
        .map(|m| m.guid)
        .collect();
    guids.sort();
    guids
}

/// Turns a current vault back into a schema 3 one whose last write recorded the digest of its
/// raw tables (as a schema 3 import would have).
pub(crate) fn downgrade_to_schema_3(conn: &Connection) {
    crate::tests_review::drop_schema_5_tables(conn);
    conn.execute_batch(
        "DROP TABLE transcript_fts;
         DROP TABLE transcripts;
         UPDATE case_meta SET value = '3' WHERE key = 'schema_version';",
    )
    .expect("downgrade to schema 3");
    let digest = crate::vault::raw_digest(conn).expect("digest");
    crate::audit::append(
        conn,
        "test_schema_3_write",
        &serde_json::json!({ "raw_digest": digest.0 }),
    )
    .expect("record digest");
}

/// Points the voice note's first attachment at another message behind the vault's back.
fn repoint_attachment(conn: &Connection) {
    let changed = conn
        .execute(
            "UPDATE attachments SET message_guid = 'MSG-0001' WHERE guid = 'ATT-0003'",
            [],
        )
        .expect("tamper");
    assert_eq!(changed, 1);
}

fn t_notice_ok(t: &Transcript) -> bool {
    let n = t.notice();
    n.contains("Machine transcript") && n.contains(&t.model_id) && n.contains(&t.engine)
}

#[test]
fn incomplete_flag_is_kept_and_noticed() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault_with_voice_note(root.path());
    let mut t = transcript("Call me when you land.");
    t.incomplete = true;
    v.save_transcript(&voice_sha(), &t).expect("save");
    let back = v.transcript_for(&voice_sha()).expect("read").expect("some");
    assert!(back.incomplete);
    assert!(back.notice().contains(TRANSCRIPT_INCOMPLETE_NOTICE));
    assert!(
        !transcript("x")
            .notice()
            .contains(TRANSCRIPT_INCOMPLETE_NOTICE)
    );
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    // Changing the flag behind the vault's back is caught.
    v.conn()
        .execute("UPDATE transcripts SET incomplete = 0", [])
        .expect("tamper");
    assert_eq!(v.verify().expect("verify").transcripts_altered.len(), 1);
}

#[test]
fn new_vault_is_schema_7() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = vault_with_voice_note(root.path());
    let version: String = v
        .conn()
        .query_row(
            "SELECT value FROM case_meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .expect("version");
    assert_eq!(version, "7");
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn schema_3_vault_is_upgraded_on_open() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let v = vault_with_voice_note(root.path());
        downgrade_to_schema_3(v.conn());
    }
    let mut v = Vault::open(&root.path().join("case"), &pass()).expect("open upgrades");
    let log = v.audit_log().expect("audit");
    let last = log.last().expect("event");
    assert_eq!(last.action, "schema_upgraded");
    let detail: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(detail["from"], "3");
    assert_eq!(detail["to"], "7");
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.raw_digest_matches, Some(true));
    assert_eq!(detail["pre_upgrade_digest_matched"], true);

    // The upgraded vault takes transcripts.
    v.save_transcript(&voice_sha(), &transcript("Bring the shin guards."))
        .expect("save");
    assert_eq!(search(&v, "shin guards"), vec!["MSG-0005", "MSG-0006"]);
}

#[test]
fn needing_list_finds_audio_once_by_hash() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault_with_voice_note(root.path());
    let needing = v.attachments_needing_transcripts().expect("needing");
    assert_eq!(needing.len(), 1, "{needing:?}");
    let a = &needing[0];
    assert_eq!(a.sha256, voice_sha());
    assert_eq!(a.attachment_guid, "ATT-0003");
    assert_eq!(a.message_guid, "MSG-0005");
    assert_eq!(a.file_name.as_deref(), Some("Audio Message.caf"));
    assert_eq!(a.size_bytes, Some(VOICE_BYTES.len() as u64));

    assert_eq!(v.audio_attachments().expect("all audio"), needing);

    let t = transcript("See you at noon.");
    v.save_transcript(&voice_sha(), &t).expect("save");
    assert!(
        v.attachments_needing_transcripts()
            .expect("needing")
            .is_empty()
    );
    // Still listed among all audio, and the stored transcript hashes as recorded.
    assert_eq!(v.audio_attachments().expect("all audio"), needing);
    let back = v
        .transcript_for(&voice_sha())
        .expect("read")
        .expect("saved");
    assert_eq!(back.content_sha256(), t.content_sha256());
    let recorded = v
        .audit_log()
        .expect("audit")
        .into_iter()
        .rev()
        .find(|e| e.action == "transcript_saved")
        .expect("event");
    let detail: serde_json::Value = serde_json::from_str(&recorded.detail_json).expect("json");
    assert_eq!(
        detail["content_sha256"],
        serde_json::json!(t.content_sha256().0)
    );
}

#[test]
fn save_read_search_replace_delete() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault_with_voice_note(root.path());
    let raw_before: Vec<Message> = v.messages(&MessageQuery::default()).expect("messages");
    assert!(v.transcript_for(&voice_sha()).expect("read").is_none());
    assert!(search(&v, "cleats").is_empty());

    let t = transcript("Don't forget the soccer cleats, they are in the blue bag.");
    v.save_transcript(&voice_sha(), &t).expect("save");
    assert_eq!(v.transcript_for(&voice_sha()).expect("read"), Some(t));
    // Words spoken in the voice note find the messages that carry it.
    assert_eq!(search(&v, "soccer cleats"), vec!["MSG-0005", "MSG-0006"]);
    // Ordinary message search still works, and both sources combine.
    assert_eq!(search(&v, "Saturday"), vec!["MSG-0005"]);
    assert_eq!(search(&v, "\"blue bag\""), vec!["MSG-0005", "MSG-0006"]);
    // The timeline search goes through the same filter.
    let page = v
        .timeline(&TimelineQuery {
            text: Some("cleats".into()),
            ..TimelineQuery::default()
        })
        .expect("timeline");
    let mut ids: Vec<&str> = page.items.iter().map(TimelineItem::id).collect();
    ids.sort();
    assert_eq!(ids, vec!["MSG-0005", "MSG-0006"]);
    // Both hits came from the machine transcript, and say so.
    assert_eq!(
        page.transcript_matches.iter().collect::<Vec<_>>(),
        vec!["MSG-0005", "MSG-0006"]
    );
    assert_eq!(
        v.messages_matched_by_transcript("cleats")
            .expect("matched")
            .len(),
        2
    );
    // A hit on a message's own words is not marked.
    let own = v
        .timeline(&TimelineQuery {
            text: Some("Saturday".into()),
            ..TimelineQuery::default()
        })
        .expect("timeline");
    assert!(!own.items.is_empty());
    assert!(own.transcript_matches.is_empty());
    assert!(t_notice_ok(
        &v.transcript_for(&voice_sha()).expect("read").expect("some")
    ));
    assert_eq!(v.overview().expect("overview").transcripts, 1);

    // Same model again replaces; the old words are gone from search.
    let t2 = transcript("Pick up is at the north gate.");
    v.save_transcript(&voice_sha(), &t2).expect("replace");
    assert_eq!(v.transcript_for(&voice_sha()).expect("read"), Some(t2));
    assert!(search(&v, "cleats").is_empty());
    assert_eq!(search(&v, "north gate").len(), 2);
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.transcripts_checked, 1);
    assert_eq!(report.raw_digest_matches, Some(true));

    assert_eq!(v.delete_transcript(&voice_sha()).expect("delete"), 1);
    assert_eq!(v.delete_transcript(&voice_sha()).expect("delete again"), 0);
    assert!(v.transcript_for(&voice_sha()).expect("read").is_none());
    assert!(search(&v, "north gate").is_empty());
    assert!(v.verify().expect("verify").is_ok());

    // Raw rows never changed.
    assert_eq!(
        v.messages(&MessageQuery::default()).expect("messages"),
        raw_before
    );
    let actions: Vec<String> = v
        .audit_log()
        .expect("audit")
        .into_iter()
        .map(|e| e.action)
        .filter(|a| a.starts_with("transcript_"))
        .collect();
    assert_eq!(
        actions,
        vec!["transcript_saved", "transcript_saved", "transcript_deleted"]
    );
}

#[test]
fn transcript_needs_audio_the_vault_holds() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault_with_voice_note(root.path());
    let unknown = hash::sha256_bytes(b"not in this vault");
    assert!(matches!(
        v.save_transcript(&unknown, &transcript("x")),
        Err(VaultError::InvalidInput(_))
    ));
    assert!(
        v.save_transcript(&Sha256Hex("nope".into()), &transcript("x"))
            .is_err()
    );
    let mut no_model = transcript("x");
    no_model.model_id = " ".into();
    assert!(matches!(
        v.save_transcript(&voice_sha(), &no_model),
        Err(VaultError::InvalidInput(_))
    ));
}

#[test]
fn verify_catches_a_changed_or_removed_transcript() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault_with_voice_note(root.path());
    v.save_transcript(&voice_sha(), &transcript("We agreed on Sunday at four."))
        .expect("save");
    v.conn()
        .execute(
            "UPDATE transcripts SET text = 'We agreed on Monday at four.'",
            [],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert!(!report.is_ok());
    assert_eq!(
        report.transcripts_altered,
        vec![format!("{}/parakeet-v3-int8", voice_sha())]
    );
    assert_eq!(report.transcript_digest_matches, Some(false));
    // A transcript is not a raw row.
    assert_eq!(report.raw_digest_matches, Some(true));

    // Removing it behind the vault's back is caught by the digest.
    v.conn()
        .execute("DELETE FROM transcripts", [])
        .expect("remove");
    let report = v.verify().expect("verify");
    assert!(report.transcripts_altered.is_empty());
    assert_eq!(report.transcript_digest_matches, Some(false));
    assert!(!report.is_ok());

    // A later save or delete refuses rather than recording a digest that hides the change.
    assert!(matches!(
        v.save_transcript(&voice_sha(), &transcript("x")),
        Err(VaultError::Corrupt(_))
    ));
    assert!(matches!(
        v.delete_transcript(&voice_sha()),
        Err(VaultError::Corrupt(_))
    ));
    assert_eq!(
        v.verify().expect("verify").transcript_digest_matches,
        Some(false)
    );
}

#[test]
fn transcript_writes_never_hide_raw_tampering() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault_with_voice_note(root.path());
    repoint_attachment(v.conn());
    assert_eq!(v.verify().expect("verify").raw_digest_matches, Some(false));

    v.save_transcript(&voice_sha(), &transcript("We meet on Monday."))
        .expect("save");
    let report = v.verify().expect("verify");
    assert_eq!(report.raw_digest_matches, Some(false), "{report:?}");
    assert!(!report.is_ok());
    assert_eq!(report.transcript_digest_matches, Some(true));

    v.delete_transcript(&voice_sha()).expect("delete");
    let report = v.verify().expect("verify");
    assert_eq!(report.raw_digest_matches, Some(false));
    assert!(!report.is_ok());
}

#[test]
fn upgrade_does_not_hide_earlier_raw_tampering() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let v = vault_with_voice_note(root.path());
        downgrade_to_schema_3(v.conn());
        // Changed after the schema 3 vault's last recorded digest.
        repoint_attachment(v.conn());
    }
    let v = Vault::open(&root.path().join("case"), &pass()).expect("open upgrades");
    let log = v.audit_log().expect("audit");
    let last = log.last().expect("event");
    assert_eq!(last.action, "schema_upgraded");
    let detail: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(detail["pre_upgrade_digest_matched"], false);
    let report = v.verify().expect("verify");
    assert_eq!(report.raw_digest_matches, Some(false), "{report:?}");
    assert!(!report.is_ok());
}
