//! Phase 2 vault tests: schema 3, documents, timeline, context, exhibit selection, overview,
//! destroy. All data is fictional.

use std::fs;
use std::path::Path;

use chrono::{Duration, FixedOffset, TimeZone, Utc};
use rusqlite::Connection;
use secrecy::SecretString;

use crate::testkit::{
    EMAIL_BYTES, NOTE_BYTES, PDF_BYTES, PDF_TEXT, at, fast_kdf, sample_document_import,
    sample_extraction,
};
use crate::vault::{MESSAGE_COLUMN_COUNT, MESSAGE_COLUMNS, RawMessage};
use crate::*;

const PASS: &str = "correct horse battery";

fn pass(s: &str) -> SecretString {
    SecretString::from(s.to_string())
}

fn new_vault(root: &Path) -> Vault {
    Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &pass(PASS),
        fast_kdf(),
    )
    .expect("create vault")
}

/// A vault holding the sample extraction and the sample documents.
fn full_vault(root: &Path) -> Vault {
    let mut v = new_vault(root);
    v.import_extraction(&sample_extraction(&root.join("work"), "rec-1"))
        .expect("import messages");
    v.import_documents(&sample_document_import(&root.join("docs"), "docs-1"))
        .expect("import documents");
    v
}

fn ids(items: &[TimelineItem]) -> Vec<String> {
    items.iter().map(|i| i.id().to_string()).collect()
}

/// Turns a current vault back into what Phase 1 wrote: schema 2 tables, and message digests
/// taken over the Phase 1 JSON (without `unsent_utc`, `recently_deleted`, `deleted_utc`).
pub(crate) fn downgrade_to_schema_2(conn: &Connection) {
    crate::tests_transcripts::downgrade_to_schema_3(conn);
    let sql = format!("SELECT {MESSAGE_COLUMNS}, m.id FROM messages m");
    let rows: Vec<(Message, i64)> = {
        let mut stmt = conn.prepare(&sql).expect("prepare");
        stmt.query_map([], |r| {
            Ok((
                RawMessage::from_row(r)?,
                r.get::<_, i64>(MESSAGE_COLUMN_COUNT)?,
            ))
        })
        .expect("query")
        .map(|row| {
            let (raw, id) = row.expect("row");
            (raw.into_message().expect("decode"), id)
        })
        .collect()
    };
    for (m, id) in rows {
        let json = serde_json::to_string(&m).expect("json");
        let legacy = json.replace(
            r#","unsent_utc":null,"recently_deleted":false,"deleted_utc":null"#,
            "",
        );
        assert_ne!(
            json, legacy,
            "the three schema-3 fields are serialized in place"
        );
        conn.execute(
            "UPDATE messages SET content_sha256 = ?1 WHERE id = ?2",
            rusqlite::params![hash::sha256_bytes(legacy.as_bytes()).0, id],
        )
        .expect("rehash");
    }
    conn.execute_batch(
        "DROP TABLE document_dates;
         DROP TABLE document_fts;
         DROP TABLE document_sources;
         DROP TABLE documents;
         DROP INDEX messages_chat_order;
         ALTER TABLE messages DROP COLUMN unsent_utc;
         ALTER TABLE messages DROP COLUMN recently_deleted;
         ALTER TABLE messages DROP COLUMN deleted_utc;
         ALTER TABLE import_notes DROP COLUMN document_id;
         UPDATE case_meta SET value = '2' WHERE key = 'schema_version';",
    )
    .expect("downgrade to schema 2");
}

/// `n` messages in the Alex Example chat. With `same_time`, all are sent at one instant and
/// rowids repeat in threes, so only the vault's own row id breaks ties.
fn chat_extraction(root: &Path, record_id: &str, n: usize, same_time: bool) -> MessageExtraction {
    let mut ex = sample_extraction(&root.join(format!("work-{record_id}")), record_id);
    let template = ex.messages[0].clone();
    ex.attachments.clear();
    ex.messages = (0..n)
        .map(|i| {
            let mut m = template.clone();
            m.guid = format!("LONG-{i:03}");
            m.source_rowid = if same_time {
                1000 + (i / 3) as i64
            } else {
                1000 + i as i64
            };
            m.sent_utc = if same_time {
                at(5, 9, 0, 0)
            } else {
                at(5, 9, 0, 0) + Duration::minutes(i as i64)
            };
            m.text = Some(format!("long chat message number {i}"));
            m.tapbacks.clear();
            if i % 2 == 1 {
                m.sender = None;
                m.is_from_me = true;
            }
            m
        })
        .collect();
    ex
}

// ---------------------------------------------------------------------- schema 3

#[test]
fn new_vault_is_schema_4() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = new_vault(root.path());
    let version: String = v
        .conn()
        .query_row(
            "SELECT value FROM case_meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .expect("version");
    assert_eq!(version, "6");
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn schema_2_vault_is_upgraded_on_open() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    {
        let mut v = new_vault(root.path());
        v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
            .expect("import");
        v.add_tag("MSG-0001", "Missed Exchange").expect("tag");
        downgrade_to_schema_2(v.conn());
    }

    let mut v = Vault::open(&dir, &pass(PASS)).expect("open upgrades");
    let log = v.audit_log().expect("audit");
    let last = log.last().expect("event");
    assert_eq!(last.action, "schema_upgraded");
    let detail: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(detail["from"], "2");
    assert_eq!(detail["to"], "6");

    // Phase 1 message digests still verify; the new fields read as "not recorded".
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.raw_digest_matches, Some(true));
    let m = v.message("MSG-0003").expect("query").expect("message");
    assert!(m.unsent);
    assert_eq!(
        (m.unsent_utc, m.recently_deleted, m.deleted_utc),
        (None, false, None)
    );
    assert_eq!(
        v.tags_for("MSG-0001").expect("tags"),
        vec!["Missed Exchange"]
    );

    // Importing the same extraction again sees no changed messages.
    let again = v
        .import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("reimport");
    assert_eq!(again.messages_added, 0);
    assert_eq!(again.messages_changed, 0);

    // Documents work in the upgraded vault, and reopening does not upgrade again.
    v.import_documents(&sample_document_import(&root.path().join("docs"), "docs-1"))
        .expect("documents");
    drop(v);
    let v = Vault::open(&dir, &pass(PASS)).expect("reopen");
    let upgrades = v
        .audit_log()
        .expect("audit")
        .iter()
        .filter(|e| e.action == "schema_upgraded")
        .count();
    assert_eq!(upgrades, 1);
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn unsent_and_recently_deleted_fields_are_stored() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let mut ex = sample_extraction(&root.path().join("work"), "rec-1");
    ex.messages[2].unsent_utc = Some(at(2, 9, 1, 30));
    ex.messages[3].recently_deleted = true;
    ex.messages[3].deleted_utc = Some(at(9, 22, 15, 0));
    v.import_extraction(&ex).expect("import");

    let m3 = v.message("MSG-0003").expect("query").expect("message");
    assert_eq!(m3, ex.messages[2]);
    let m4 = v.message("MSG-0004").expect("query").expect("message");
    assert_eq!(m4, ex.messages[3]);
    assert!(v.verify().expect("verify").is_ok());

    // Clearing the flag in the raw row is caught.
    v.conn()
        .execute(
            "UPDATE messages SET recently_deleted = 0 WHERE guid = 'MSG-0004'",
            [],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert_eq!(report.messages_altered, vec!["MSG-0004".to_string()]);
    assert!(!report.is_ok());
}

// ---------------------------------------------------------------------- documents

#[test]
fn documents_round_trip() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let import = sample_document_import(&root.path().join("docs"), "docs-1");
    let s = v.import_documents(&import).expect("import");
    assert!(s.record_added);
    assert_eq!(s.documents_added, 5);
    assert_eq!(s.documents_already_present, 0);
    assert_eq!(s.blobs_stored, 4);
    assert_eq!(s.documents_without_bytes, 1);
    assert_eq!(s.items.len(), 5);
    assert!(s.items.iter().all(|i| i.added));
    assert_eq!(
        s.items.iter().filter(|i| i.bytes_stored).count(),
        4,
        "the CSV had no file"
    );
    assert!(s.notes.iter().any(|n| n.contains("expenses.csv")));
    let notes = v.import_notes().expect("notes");
    assert!(
        notes
            .iter()
            .any(|n| n.document_id.as_deref() == Some("DOC-CSV"))
    );

    for d in &import.documents {
        assert_eq!(v.document(&d.id).expect("query").as_ref(), Some(d));
    }
    assert_eq!(v.document("DOC-NOPE").expect("query"), None);
    assert_eq!(v.document_bytes("DOC-PDF").expect("bytes"), PDF_BYTES);
    assert_eq!(v.document_bytes("DOC-EMAIL").expect("bytes"), EMAIL_BYTES);
    assert!(matches!(
        v.document_bytes("DOC-CSV"),
        Err(VaultError::BlobMissing(_))
    ));
    assert!(matches!(
        v.document_bytes("DOC-NOPE"),
        Err(VaultError::NotFound(_))
    ));

    // Dated documents in time order, undated last.
    let all = v.documents(&DocumentQuery::default()).expect("documents");
    let order: Vec<&str> = all.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        order,
        ["DOC-EMAIL", "DOC-PDF", "DOC-SHOT", "DOC-CSV", "DOC-NOTE"]
    );
    let images = v
        .documents(&DocumentQuery {
            kinds: vec![ItemKind::Image],
            ..DocumentQuery::default()
        })
        .expect("images");
    assert_eq!(images.len(), 1);
    let dated = v
        .documents(&DocumentQuery {
            exclude_undated: true,
            since: Some(at(2, 0, 0, 0)),
            until: Some(at(4, 0, 0, 0)),
            ..DocumentQuery::default()
        })
        .expect("dated");
    let order: Vec<&str> = dated.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(order, ["DOC-PDF", "DOC-SHOT"]);

    // Bytes are encrypted at rest.
    let blob = root
        .path()
        .join("case")
        .join(BLOBS_DIR)
        .join(format!("{}.bin", hash::sha256_bytes(NOTE_BYTES)));
    let sealed = fs::read(blob).expect("blob");
    assert!(!sealed.windows(8).any(|w| w == b"Exchange"));

    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.documents_checked, 5);
    let last = v.audit_log().expect("audit");
    assert_eq!(
        last.last().map(|e| e.action.as_str()),
        Some("documents_imported")
    );
}

#[test]
fn documents_are_idempotent_by_sha256() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let first = sample_document_import(&root.path().join("docs"), "docs-1");
    v.import_documents(&first).expect("import");

    // The very same import again: nothing new, no noise.
    let again = v.import_documents(&first).expect("again");
    assert!(!again.record_added);
    assert_eq!(again.documents_added, 0);
    assert_eq!(again.documents_already_present, 5);
    assert_eq!(again.blobs_stored, 0);
    assert!(again.notes.iter().all(|n| !n.contains("same bytes")));

    // The same bytes from another folder, in a second import with new ids.
    let mut second = sample_document_import(&root.path().join("docs-copy"), "docs-2");
    for d in &mut second.documents {
        d.id = format!("{}-COPY", d.id);
        d.original_path = d.original_path.replace("Case", "Copies");
    }
    let s = v.import_documents(&second).expect("second");
    assert!(s.record_added);
    assert_eq!(s.documents_added, 0);
    assert_eq!(s.documents_already_present, 5);
    assert_eq!(s.items[0].id, "DOC-PDF", "the stored id is reported");
    assert!(!s.items[0].added);
    assert!(s.notes.iter().any(|n| n.contains("same bytes")));
    assert_eq!(
        v.documents(&DocumentQuery::default()).expect("docs").len(),
        5
    );
    assert_eq!(v.document("DOC-PDF-COPY").expect("query"), None);
    // Both records are kept and both are sources of the document.
    assert_eq!(v.extraction_records().expect("records").len(), 2);
    assert_eq!(
        v.document_record_ids("DOC-PDF").expect("sources"),
        vec!["docs-1", "docs-2"]
    );
    // Two different files with the same bytes inside one import are one document too.
    let mut twins = sample_document_import(&root.path().join("docs-twins"), "docs-3");
    twins.documents.truncate(1);
    let mut twin = twins.documents[0].clone();
    twin.id = "DOC-PDF-TWIN".into();
    twin.original_name = "schedule (1).pdf".into();
    twins.documents.push(twin);
    let s = v.import_documents(&twins).expect("twins");
    assert_eq!(s.documents_added, 0);
    assert_eq!(s.documents_already_present, 2);

    // A record id reused for different content is refused.
    let mut conflict = sample_document_import(&root.path().join("docs-x"), "docs-1");
    conflict.record.source_path = "/Users/example/Elsewhere".into();
    assert!(matches!(
        v.import_documents(&conflict),
        Err(VaultError::RecordConflict(_))
    ));
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn document_bytes_are_checked_and_filled_in_later() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let mut bad = sample_document_import(&root.path().join("docs"), "docs-1");
    bad.documents.truncate(1);
    let path = bad.documents[0].local_path.clone().expect("path");
    fs::write(&path, b"%PDF-1.7 altered").expect("alter");
    let s = v.import_documents(&bad).expect("import");
    assert_eq!(s.documents_added, 1);
    assert_eq!(s.hash_mismatches, 1);
    assert_eq!(s.documents_without_bytes, 1);
    assert!(!s.items[0].bytes_stored);
    assert!(matches!(
        v.document_bytes("DOC-PDF"),
        Err(VaultError::BlobMissing(_))
    ));
    assert!(v.verify().expect("verify").is_ok());

    // A later import with the right bytes fills them in.
    let mut good = sample_document_import(&root.path().join("docs-good"), "docs-2");
    good.documents.truncate(1);
    let s = v.import_documents(&good).expect("import");
    assert_eq!(s.documents_already_present, 1);
    assert!(s.items[0].bytes_stored);
    assert_eq!(s.blobs_stored, 1);
    assert_eq!(v.document_bytes("DOC-PDF").expect("bytes"), PDF_BYTES);
    assert!(v.verify().expect("verify").is_ok());

    // A malformed hash is refused outright.
    let mut odd = sample_document_import(&root.path().join("docs-odd"), "docs-3");
    odd.documents[0].sha256 = Sha256Hex("not-a-hash".into());
    assert!(matches!(
        v.import_documents(&odd),
        Err(VaultError::InvalidHash(_))
    ));
}

#[test]
fn document_text_is_searchable() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = full_vault(root.path());
    let find = |text: &str| -> Vec<String> {
        v.documents(&DocumentQuery {
            text: Some(text.into()),
            ..DocumentQuery::default()
        })
        .expect("search")
        .into_iter()
        .map(|d| d.id)
        .collect()
    };
    assert_eq!(find("school gate"), ["DOC-PDF"]);
    assert_eq!(find("\"north field\""), ["DOC-SHOT"]);
    assert_eq!(find("alex@example.com"), ["DOC-EMAIL"]);
    assert_eq!(find("calendar.ics"), ["DOC-EMAIL"]);
    assert_eq!(find("librar*"), ["DOC-NOTE"]);
    assert_eq!(find("Parenting"), ["DOC-PDF"]);
    assert!(find("!!!").is_empty());
    assert!(find("zebra").is_empty());

    // Timeline search spans messages and documents.
    let page = v
        .timeline(&TimelineQuery {
            text: Some("pickup OR swap".into()),
            ..TimelineQuery::default()
        })
        .expect("timeline");
    assert_eq!(ids(&page.items), ["MSG-0001", "DOC-EMAIL", "DOC-PDF"]);
}

#[test]
fn document_date_overlay() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = full_vault(root.path());
    let before = v.verify().expect("verify");
    assert!(before.is_ok());

    let when = at(6, 15, 30, 0);
    let d = v
        .set_document_date("DOC-NOTE", when, DateSource::UserSet)
        .expect("set date");
    assert_eq!(d.document_date_utc, Some(when));
    assert_eq!(d.date_source, Some(DateSource::UserSet));
    let dates = v.document_dates("DOC-NOTE").expect("dates").expect("known");
    assert_eq!(dates.original_date_utc, None);
    assert_eq!(dates.user_date_utc, Some(when));
    assert!(dates.user_set_at_utc.is_some());

    // Overriding a found date keeps the original in the raw row.
    v.set_document_date("DOC-PDF", at(7, 8, 0, 0), DateSource::UserSet)
        .expect("set date");
    let dates = v.document_dates("DOC-PDF").expect("dates").expect("known");
    assert_eq!(dates.original_date_utc, Some(at(2, 10, 0, 0)));
    assert_eq!(dates.original_source, Some(DateSource::PdfMetadata));
    let log = v.audit_log().expect("audit");
    let last = log.last().expect("event");
    assert_eq!(last.action, "document_date_set");
    assert!(last.detail_json.contains("DOC-PDF"));

    // The overlay moves it in the timeline; raw rows are untouched.
    let all = v.documents(&DocumentQuery::default()).expect("docs");
    let order: Vec<&str> = all.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(
        order,
        ["DOC-EMAIL", "DOC-SHOT", "DOC-CSV", "DOC-NOTE", "DOC-PDF"]
    );
    let after = v.verify().expect("verify");
    assert!(after.is_ok(), "{after:?}");
    assert_eq!(after.raw_digest_matches, Some(true));

    // Only a user-set date may be stored; unknown documents are reported.
    assert!(matches!(
        v.set_document_date("DOC-PDF", when, DateSource::Exif),
        Err(VaultError::InvalidInput(_))
    ));
    assert!(matches!(
        v.set_document_date("DOC-NOPE", when, DateSource::UserSet),
        Err(VaultError::NotFound(_))
    ));

    assert!(v.clear_document_date("DOC-PDF").expect("clear"));
    assert!(!v.clear_document_date("DOC-PDF").expect("clear again"));
    let d = v.document("DOC-PDF").expect("query").expect("doc");
    assert_eq!(d.document_date_utc, Some(at(2, 10, 0, 0)));
    assert_eq!(d.date_source, Some(DateSource::PdfMetadata));
}

#[test]
fn document_tampering_fails_verify() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = full_vault(root.path());
    assert!(v.verify().expect("verify").is_ok());

    v.conn()
        .execute(
            "UPDATE documents SET text = 'altered' WHERE id = 'DOC-EMAIL'",
            [],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert_eq!(report.documents_altered, vec!["DOC-EMAIL".to_string()]);
    assert_eq!(report.raw_digest_matches, Some(false));
    assert!(!report.is_ok());

    // A document claiming bytes the vault does not hold.
    let root2 = tempfile::tempdir().expect("tempdir");
    let v2 = full_vault(root2.path());
    v2.conn()
        .execute(
            "UPDATE documents SET bytes_status = 'stored' WHERE id = 'DOC-CSV'",
            [],
        )
        .expect("tamper");
    let report = v2.verify().expect("verify");
    assert_eq!(report.documents_without_bytes, vec!["DOC-CSV".to_string()]);
    assert!(!report.is_ok());

    // A document blob deleted on disk.
    let root3 = tempfile::tempdir().expect("tempdir");
    let v3 = full_vault(root3.path());
    let sha = hash::sha256_bytes(PDF_BYTES);
    fs::remove_file(
        root3
            .path()
            .join("case")
            .join(BLOBS_DIR)
            .join(format!("{sha}.bin")),
    )
    .expect("remove blob");
    let report = v3.verify().expect("verify");
    assert_eq!(report.blobs_missing, vec![sha]);
    assert!(!report.is_ok());
}

#[test]
fn tags_and_notes_on_documents() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = full_vault(root.path());
    assert!(
        v.add_tag("DOC-PDF", "Custody / Parenting Time")
            .expect("tag")
    );
    v.add_note("DOC-PDF", "The schedule the court approved")
        .expect("note");
    assert_eq!(
        v.tags_for("DOC-PDF").expect("tags"),
        vec!["Custody / Parenting Time"]
    );
    assert_eq!(v.notes_for("DOC-PDF").expect("notes").len(), 1);
    assert!(matches!(
        v.add_tag("DOC-NOPE", "Contradiction"),
        Err(VaultError::NotFound(_))
    ));
    let tagged = v
        .documents(&DocumentQuery {
            tag: Some("Custody / Parenting Time".into()),
            ..DocumentQuery::default()
        })
        .expect("tagged");
    assert_eq!(tagged.len(), 1);
    assert!(v.verify().expect("verify").is_ok());
}

// ---------------------------------------------------------------------- timeline

#[test]
fn timeline_merges_messages_and_documents() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = full_vault(root.path());
    let page = v
        .timeline(&TimelineQuery {
            count_total: true,
            ..TimelineQuery::default()
        })
        .expect("timeline");
    assert_eq!(
        ids(&page.items),
        [
            // Same instant as DOC-EMAIL: the message comes first.
            "MSG-0001",
            "DOC-EMAIL",
            "MSG-0002",
            "MSG-0003",
            "MSG-0004",
            "DOC-PDF",
            // MSG-0005 and MSG-0006 share an instant; rowid decides, then the screenshot.
            "MSG-0005",
            "MSG-0006",
            "DOC-SHOT",
            "DOC-CSV",
            // The "no date" group.
            "DOC-NOTE",
        ]
    );
    assert_eq!(page.total, Some(11));
    assert_eq!(page.before, None);
    assert_eq!(page.after, None);

    // Documents carry a preview only.
    let pdf = page
        .items
        .iter()
        .find_map(|i| match i {
            TimelineItem::Document(d) if d.id == "DOC-PDF" => Some(d),
            _ => None,
        })
        .expect("pdf item");
    let preview = pdf.text.as_deref().expect("preview");
    assert!(PDF_TEXT.chars().count() > TIMELINE_PREVIEW_CHARS);
    assert_eq!(preview.chars().count(), TIMELINE_PREVIEW_CHARS + 1);
    assert!(preview.ends_with('…'));
    assert!(pdf.detected_dates.is_empty());
    assert_eq!(
        v.document("DOC-PDF")
            .expect("q")
            .expect("doc")
            .text
            .as_deref(),
        Some(PDF_TEXT)
    );

    // Items serialize with a type tag for the UI.
    let json = serde_json::to_value(&page.items[1]).expect("json");
    assert_eq!(json["type"], "document");
    assert_eq!(json["kind"], "Email");
    let json = serde_json::to_value(&page.items[0]).expect("json");
    assert_eq!(json["type"], "message");
    let back: TimelineItem = serde_json::from_value(json).expect("round trip");
    assert_eq!(back, page.items[0]);
}

#[test]
fn timeline_paging_is_stable_with_equal_timestamps() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&chat_extraction(root.path(), "rec-same", 25, true))
        .expect("import");
    v.import_documents(&sample_document_import(&root.path().join("docs"), "docs-1"))
        .expect("docs");
    let everything = v
        .timeline(&TimelineQuery {
            limit: TIMELINE_MAX_LIMIT,
            ..TimelineQuery::default()
        })
        .expect("all");
    let all_ids = ids(&everything.items);
    assert_eq!(all_ids.len(), 30);
    // The 25 same-instant messages keep rowid order, then import order.
    let long: Vec<&String> = all_ids.iter().filter(|i| i.starts_with("LONG-")).collect();
    let expected: Vec<String> = (0..25).map(|i| format!("LONG-{i:03}")).collect();
    assert_eq!(long, expected.iter().collect::<Vec<_>>());

    for limit in [1, 2, 3, 7] {
        // Forward, page by page.
        let mut seen = Vec::new();
        let mut cursor = None;
        let mut pages = 0;
        loop {
            let page = v
                .timeline(&TimelineQuery {
                    cursor: cursor.clone(),
                    limit,
                    ..TimelineQuery::default()
                })
                .expect("page");
            assert!(page.items.len() <= limit);
            if pages == 0 {
                assert_eq!(page.before, None);
            } else {
                assert!(page.before.is_some());
            }
            seen.extend(ids(&page.items));
            pages += 1;
            match page.after {
                Some(after) => cursor = Some(after),
                None => break,
            }
        }
        assert_eq!(seen, all_ids, "forward, limit {limit}");

        // Backward from the end.
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = v
                .timeline(&TimelineQuery {
                    cursor: cursor.clone(),
                    direction: PageDirection::Backward,
                    limit,
                    ..TimelineQuery::default()
                })
                .expect("page");
            let mut chunk = ids(&page.items);
            chunk.extend(seen);
            seen = chunk;
            match page.before {
                Some(before) => cursor = Some(before),
                None => break,
            }
        }
        assert_eq!(seen, all_ids, "backward, limit {limit}");
    }

    // Back and forth: the page before page 3 is page 2.
    let p1 = v
        .timeline(&TimelineQuery {
            limit: 4,
            ..TimelineQuery::default()
        })
        .expect("p1");
    let p2 = v
        .timeline(&TimelineQuery {
            cursor: p1.after.clone(),
            limit: 4,
            ..TimelineQuery::default()
        })
        .expect("p2");
    let p3 = v
        .timeline(&TimelineQuery {
            cursor: p2.after.clone(),
            limit: 4,
            ..TimelineQuery::default()
        })
        .expect("p3");
    let back = v
        .timeline(&TimelineQuery {
            cursor: p3.before.clone(),
            direction: PageDirection::Backward,
            limit: 4,
            ..TimelineQuery::default()
        })
        .expect("back");
    assert_eq!(ids(&back.items), ids(&p2.items));
    assert_eq!(back.after, p2.after);
    assert_eq!(back.before, p2.before);
}

#[test]
fn timeline_filters() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = full_vault(root.path());
    let run = |v: &Vault, q: TimelineQuery| -> Vec<String> {
        ids(&v.timeline(&q).expect("timeline").items)
    };

    // Conversation filters leave documents out unless asked for.
    assert_eq!(
        run(
            &v,
            TimelineQuery {
                chat_guids: vec!["iMessage;+;chat-example-001".into()],
                ..TimelineQuery::default()
            }
        ),
        ["MSG-0005", "MSG-0006"]
    );
    assert_eq!(
        run(
            &v,
            TimelineQuery {
                handle_keys: vec!["sam@example.com".into()],
                kinds: vec![ItemKind::Message, ItemKind::Image],
                ..TimelineQuery::default()
            }
        ),
        ["MSG-0005", "MSG-0006", "DOC-SHOT"]
    );
    // Kinds.
    assert_eq!(
        run(
            &v,
            TimelineQuery {
                kinds: vec![ItemKind::Pdf, ItemKind::Text],
                ..TimelineQuery::default()
            }
        ),
        ["DOC-PDF", "DOC-NOTE"]
    );
    assert_eq!(
        run(
            &v,
            TimelineQuery {
                kinds: vec![ItemKind::Message],
                since: Some(at(2, 0, 0, 0)),
                until: Some(at(3, 0, 0, 0)),
                ..TimelineQuery::default()
            }
        ),
        ["MSG-0003", "MSG-0004"]
    );
    // Dates leave undated documents out.
    assert_eq!(
        run(
            &v,
            TimelineQuery {
                since: Some(at(3, 12, 0, 0)),
                ..TimelineQuery::default()
            }
        ),
        ["MSG-0005", "MSG-0006", "DOC-SHOT", "DOC-CSV"]
    );
    // Tags cover messages and documents.
    v.add_tag("MSG-0004", "Medical / School").expect("tag");
    v.add_tag("DOC-SHOT", "Medical / School").expect("tag");
    let tagged = v
        .timeline(&TimelineQuery {
            tag: Some("Medical / School".into()),
            ..TimelineQuery::default()
        })
        .expect("tagged");
    assert_eq!(ids(&tagged.items), ["MSG-0004", "DOC-SHOT"]);
    assert_eq!(
        tagged.tags.get("DOC-SHOT"),
        Some(&vec!["Medical / School".to_string()])
    );
    // Nothing searchable, or no kind left: an empty page.
    let empty = v
        .timeline(&TimelineQuery {
            text: Some("???".into()),
            count_total: true,
            ..TimelineQuery::default()
        })
        .expect("empty");
    assert!(empty.items.is_empty());
    assert_eq!(empty.total, Some(0));
    assert!(matches!(
        v.timeline(&TimelineQuery {
            cursor: Some("not a cursor".into()),
            ..TimelineQuery::default()
        }),
        Err(VaultError::InvalidInput(_))
    ));
}

#[test]
fn timeline_cursors_jump_to_dates_and_items() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = full_vault(root.path());
    let page = v
        .timeline(&TimelineQuery {
            cursor: Some(timeline_cursor_at(at(2, 9, 0, 0))),
            limit: 2,
            ..TimelineQuery::default()
        })
        .expect("page");
    assert_eq!(ids(&page.items), ["MSG-0003", "MSG-0004"]);
    assert!(page.before.is_some());
    let earlier = v
        .timeline(&TimelineQuery {
            cursor: Some(timeline_cursor_at(at(2, 9, 0, 0))),
            direction: PageDirection::Backward,
            limit: 2,
            ..TimelineQuery::default()
        })
        .expect("earlier");
    assert_eq!(ids(&earlier.items), ["DOC-EMAIL", "MSG-0002"]);

    let undated = v
        .timeline(&TimelineQuery {
            cursor: Some(timeline_cursor_undated()),
            ..TimelineQuery::default()
        })
        .expect("undated");
    assert_eq!(ids(&undated.items), ["DOC-NOTE"]);

    for id in ["MSG-0006", "DOC-SHOT", "DOC-NOTE", "MSG-0001"] {
        let cursor = v.timeline_cursor_for(id).expect("cursor");
        let page = v
            .timeline(&TimelineQuery {
                cursor,
                limit: 1,
                ..TimelineQuery::default()
            })
            .expect("page");
        assert_eq!(ids(&page.items), [id]);
    }
    assert_eq!(v.timeline_cursor_for("NOPE").expect("cursor"), None);

    // The last item: nothing after it.
    let last = v
        .timeline(&TimelineQuery {
            cursor: v.timeline_cursor_for("DOC-NOTE").expect("cursor"),
            limit: 5,
            ..TimelineQuery::default()
        })
        .expect("last");
    assert_eq!(ids(&last.items), ["DOC-NOTE"]);
    assert_eq!(last.after, None);
    assert!(last.before.is_some());

    // An empty page past the end still offers the way back.
    let beyond = v
        .timeline(&TimelineQuery {
            cursor: Some(timeline_cursor_at(at(30, 0, 0, 0))),
            kinds: vec![ItemKind::Message],
            ..TimelineQuery::default()
        })
        .expect("beyond");
    assert!(beyond.items.is_empty());
    assert_eq!(beyond.after, None);
    let back = v
        .timeline(&TimelineQuery {
            cursor: beyond.before.clone(),
            direction: PageDirection::Backward,
            kinds: vec![ItemKind::Message],
            limit: 2,
            ..TimelineQuery::default()
        })
        .expect("back");
    assert_eq!(ids(&back.items), ["MSG-0005", "MSG-0006"]);
    assert_eq!(back.after, None);
    assert!(back.before.is_some());
}

// ---------------------------------------------------------------------- context

#[test]
fn context_around_and_day_of() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = full_vault(root.path());
    v.import_extraction(&chat_extraction(root.path(), "rec-long", 20, false))
        .expect("import");
    let guids =
        |w: &ContextWindow| -> Vec<String> { w.messages.iter().map(|m| m.guid.clone()).collect() };

    let w = v.context_around("MSG-0003", 1).expect("context");
    assert_eq!(guids(&w), ["MSG-0002", "MSG-0003", "MSG-0004"]);
    assert_eq!(w.target_index, 1);
    assert!(w.more_before);
    // The long chat shares the 1:1 chat's GUID, so it follows MSG-0004.
    assert!(w.more_after);

    let w = v.context_around("MSG-0001", 2).expect("context");
    assert_eq!(guids(&w), ["MSG-0001", "MSG-0002", "MSG-0003"]);
    assert_eq!(w.target_index, 0);
    assert!(!w.more_before);

    // Group chat: only its own messages.
    let w = v.context_around("MSG-0006", 10).expect("context");
    assert_eq!(guids(&w), ["MSG-0005", "MSG-0006"]);
    assert_eq!((w.more_before, w.more_after), (false, false));

    let w = v.context_around("LONG-010", 3).expect("context");
    assert_eq!(
        guids(&w),
        [
            "LONG-007", "LONG-008", "LONG-009", "LONG-010", "LONG-011", "LONG-012", "LONG-013"
        ]
    );
    assert!(matches!(
        v.context_around("NOPE", 3),
        Err(VaultError::NotFound(_))
    ));

    // Day of, in UTC: March 1 holds MSG-0001 and MSG-0002.
    let w = v.day_of("MSG-0002", &Utc).expect("day");
    assert_eq!(guids(&w), ["MSG-0001", "MSG-0002"]);
    assert_eq!(w.target_index, 1);
    assert!(!w.more_before);
    assert!(w.more_after);
    // In UTC+14, 17:05 UTC on March 1 is already March 2 local, like MSG-0003 and MSG-0004
    // (09:00 UTC on March 2 is 23:00 local).
    let kiribati = FixedOffset::east_opt(14 * 3600).expect("offset");
    let w = v.day_of("MSG-0002", &kiribati).expect("day");
    assert_eq!(guids(&w), ["MSG-0001", "MSG-0002", "MSG-0003", "MSG-0004"]);
    assert!(!w.more_before);
}

#[test]
fn day_start_handles_odd_offsets() {
    let tz = FixedOffset::west_opt(5 * 3600).expect("offset");
    let day = chrono::NaiveDate::from_ymd_opt(2024, 3, 10).expect("date");
    let start = crate::timeline::local_day_start_utc(&tz, day).expect("start");
    assert_eq!(start, Utc.with_ymd_and_hms(2024, 3, 10, 5, 0, 0).unwrap());
}

// ---------------------------------------------------------------------- exhibits

#[test]
fn exhibit_selection_with_context_and_gaps() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    v.import_extraction(&chat_extraction(root.path(), "rec-long", 30, false))
        .expect("import");
    v.add_tag("LONG-005", "Missed Exchange").expect("tag");
    v.add_tag("LONG-020", "Threats / Harassment").expect("tag");
    v.add_tag("LONG-021", "Contradiction").expect("tag");

    let picked = v
        .select_for_exhibit(&ExhibitSelection {
            tags: vec!["Missed Exchange".into(), "Threats / Harassment".into()],
            context: 2,
            ..ExhibitSelection::default()
        })
        .expect("select");
    let rows: Vec<(&str, SelectionRole, u64)> = picked
        .iter()
        .map(|s| (s.message.guid.as_str(), s.role, s.omitted_before))
        .collect();
    use SelectionRole::{Context as C, Selected as S};
    assert_eq!(
        rows,
        [
            ("LONG-003", C, 0),
            ("LONG-004", C, 0),
            ("LONG-005", S, 0),
            ("LONG-006", C, 0),
            ("LONG-007", C, 0),
            ("LONG-018", C, 10),
            ("LONG-019", C, 0),
            ("LONG-020", S, 0),
            ("LONG-021", C, 0),
            ("LONG-022", C, 0),
        ]
    );
    assert_eq!(picked[2].tags, vec!["Missed Exchange"]);
    assert_eq!(
        picked[8].tags,
        vec!["Contradiction"],
        "context shows its tags too"
    );

    // Scope narrows the tagged messages; hand-picked messages always come in.
    let picked = v
        .select_for_exhibit(&ExhibitSelection {
            tags: vec!["Missed Exchange".into(), "Threats / Harassment".into()],
            since: Some(at(5, 9, 10, 0)),
            message_guids: vec!["LONG-000".into()],
            ..ExhibitSelection::default()
        })
        .expect("select");
    let rows: Vec<(&str, SelectionRole, u64)> = picked
        .iter()
        .map(|s| (s.message.guid.as_str(), s.role, s.omitted_before))
        .collect();
    assert_eq!(rows, [("LONG-000", S, 0), ("LONG-020", S, 19)]);

    // A date range alone selects everything in it, contiguous.
    let picked = v
        .select_for_exhibit(&ExhibitSelection {
            chat_guids: vec!["iMessage;-;+15550100".into()],
            since: Some(at(5, 9, 28, 0)),
            ..ExhibitSelection::default()
        })
        .expect("select");
    assert_eq!(picked.len(), 2);
    assert!(picked.iter().all(|s| s.role == S && s.omitted_before == 0));

    assert!(matches!(
        v.select_for_exhibit(&ExhibitSelection::default()),
        Err(VaultError::InvalidInput(_))
    ));
    assert!(matches!(
        v.select_for_exhibit(&ExhibitSelection {
            tags: vec!["Missed Exchange".into()],
            context: EXHIBIT_CONTEXT_MAX + 1,
            ..ExhibitSelection::default()
        }),
        Err(VaultError::InvalidInput(_))
    ));
}

#[test]
fn exhibit_selection_across_chats_is_in_time_order() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = full_vault(root.path());
    v.add_tag("MSG-0002", "Agreement / Promise").expect("tag");
    v.add_tag("MSG-0006", "Agreement / Promise").expect("tag");
    let picked = v
        .select_for_exhibit(&ExhibitSelection {
            tags: vec!["Agreement / Promise".into()],
            context: 1,
            ..ExhibitSelection::default()
        })
        .expect("select");
    let guids: Vec<&str> = picked.iter().map(|s| s.message.guid.as_str()).collect();
    assert_eq!(
        guids,
        ["MSG-0001", "MSG-0002", "MSG-0003", "MSG-0005", "MSG-0006"]
    );
}

// ---------------------------------------------------------------------- overview

#[test]
fn case_overview() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = new_vault(root.path());
    let empty = v.overview().expect("overview");
    assert_eq!(empty.case_name, "Example v. Example");
    assert_eq!(empty.messages, 0);
    assert!(empty.counts_by_kind.is_empty());
    assert_eq!(empty.first_message_utc, None);

    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    v.import_documents(&sample_document_import(&root.path().join("docs"), "docs-1"))
        .expect("docs");
    v.add_tag("MSG-0001", "Missed Exchange").expect("tag");
    v.add_tag("DOC-PDF", "Missed Exchange").expect("tag");
    v.add_tag("MSG-0002", "Contradiction").expect("tag");
    v.add_note("MSG-0001", "He was 40 minutes late")
        .expect("note");

    let o = v.overview().expect("overview");
    assert_eq!(o.messages, 6);
    assert_eq!(o.chats, 2);
    assert_eq!(o.people, 2);
    assert_eq!(o.attachments, 2);
    assert_eq!(o.attachments_stored, 1);
    assert_eq!(o.documents, 5);
    assert_eq!(o.undated_documents, 1);
    assert_eq!(o.notes, 1);
    assert_eq!(o.first_message_utc, Some(at(1, 17, 0, 0)));
    assert_eq!(o.last_message_utc, Some(at(3, 12, 0, 0)));
    assert_eq!(o.first_document_utc, Some(at(1, 17, 0, 0)));
    assert_eq!(o.last_document_utc, Some(at(4, 0, 0, 0)));
    let kinds: Vec<(ItemKind, u64)> = o.counts_by_kind.iter().map(|k| (k.kind, k.count)).collect();
    assert_eq!(
        kinds,
        [
            (ItemKind::Message, 6),
            (ItemKind::Pdf, 1),
            (ItemKind::Email, 1),
            (ItemKind::Image, 1),
            (ItemKind::Text, 1),
            (ItemKind::Csv, 1),
        ]
    );
    let records: Vec<&str> = o.records.iter().map(|r| r.record.id.as_str()).collect();
    assert_eq!(records, ["rec-1", "docs-1"]);
    let tags: Vec<(&str, u64)> = o.tags.iter().map(|t| (t.tag.as_str(), t.count)).collect();
    assert_eq!(tags, [("Missed Exchange", 2), ("Contradiction", 1)]);
    assert_eq!(
        ItemKind::from_label("other_document"),
        Some(ItemKind::OtherDocument)
    );
    assert_eq!(ItemKind::from_label("nope"), None);
}

// ---------------------------------------------------------------------- destroy

#[test]
fn destroy_checks_the_passphrase_then_removes_the_vault() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    drop(full_vault(root.path()));
    let blob_count = fs::read_dir(dir.join(BLOBS_DIR)).expect("blobs").count();
    assert!(blob_count >= 6);

    match Vault::destroy(&dir, &pass("wrong horse battery")) {
        Err(VaultError::WrongPassphrase) => {}
        other => panic!("expected WrongPassphrase, got {other:?}"),
    }
    assert!(dir.join(VAULT_DB).is_file());
    assert_eq!(
        fs::read_dir(dir.join(BLOBS_DIR)).expect("blobs").count(),
        blob_count
    );
    Vault::open(&dir, &pass(PASS)).expect("still opens");

    assert!(matches!(
        Vault::destroy(root.path(), &pass(PASS)),
        Err(VaultError::NotAVault(_))
    ));

    let report = Vault::destroy(&dir, &pass(PASS)).expect("destroy");
    assert_eq!(report.case_name, "Example v. Example");
    assert_eq!(report.blobs_removed, blob_count as u64);
    assert!(report.files_removed.contains(&VAULT_DB.to_string()));
    assert!(report.files_removed.contains(&VAULT_JSON.to_string()));
    assert!(report.bytes_removed > 0);
    assert!(report.folder_removed);
    assert!(report.left_in_place.is_empty());
    assert!(report.note.contains("not overwritten"));
    assert!(!dir.exists());
}

#[test]
fn destroy_leaves_files_it_did_not_create() {
    let root = tempfile::tempdir().expect("tempdir");
    let dir = root.path().join("case");
    drop(full_vault(root.path()));
    let mine = dir.join("exhibit-A.pdf");
    fs::write(&mine, b"%PDF fictional exported exhibit").expect("write");
    fs::write(dir.join(".DS_Store"), b"finder").expect("write");
    fs::write(dir.join(BLOBS_DIR).join(".DS_Store"), b"finder").expect("write");

    let report = Vault::destroy(&dir, &pass(PASS)).expect("destroy");
    assert!(!report.folder_removed);
    assert_eq!(report.left_in_place, vec![mine.clone()]);
    assert!(mine.is_file());
    assert!(!dir.join(VAULT_DB).exists());
    assert!(!dir.join(VAULT_JSON).exists());
    assert!(!dir.join(BLOBS_DIR).exists());
}

#[test]
fn part_of_a_phone_number_finds_that_persons_messages() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = full_vault(root.path());
    let messages = |q: TimelineQuery| -> Vec<String> {
        let page = v
            .timeline(&TimelineQuery {
                kinds: vec![crate::ItemKind::Message],
                limit: 1000,
                ..q
            })
            .expect("timeline");
        ids(&page.items)
    };
    // What the person filter gives for Alex (+1 555 0100): both sides of every chat.
    let alex = messages(TimelineQuery {
        handle_keys: vec!["+15550100".into()],
        ..TimelineQuery::default()
    });
    assert!(alex.contains(&"MSG-0001".to_string()), "{alex:?}");
    assert!(alex.contains(&"MSG-0002".to_string()), "{alex:?}");
    // The words index holds "+15550100" as one token; searching part of it still finds them.
    for typed in ["0100", "555-0100", "(555) 0100", "+1 555 0100", "5550100*"] {
        let found = messages(TimelineQuery {
            text: Some(typed.into()),
            ..TimelineQuery::default()
        });
        assert_eq!(found, alex, "searching {typed:?}");
    }
    // Two digits are not a number search, and words are unaffected.
    assert!(
        messages(TimelineQuery {
            text: Some("01".into()),
            ..TimelineQuery::default()
        })
        .is_empty()
    );
    assert_eq!(
        messages(TimelineQuery {
            text: Some("pickup".into()),
            ..TimelineQuery::default()
        }),
        ["MSG-0001"]
    );
    assert_eq!(
        crate::query::number_fragment("555-0123").as_deref(),
        Some("5550123")
    );
    assert_eq!(crate::query::number_fragment("pickup 555"), None);
    assert_eq!(crate::query::number_fragment("12"), None);
}
