//! Schema 5: the overnight review's runs, units, derived rows and pattern decisions. All data
//! is fictional (Alex Example, Jordan Sample).

use std::path::Path;

use rusqlite::Connection;
use secrecy::SecretString;

use crate::testkit::{fast_kdf, sample_extraction};
use crate::*;

const PASS: &str = "correct horse battery";

fn pass() -> SecretString {
    SecretString::from(PASS.to_string())
}

fn vault(root: &Path) -> Vault {
    let mut v = Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &pass(),
        fast_kdf(),
    )
    .expect("create vault");
    v.import_extraction(&sample_extraction(&root.join("work"), "rec-1"))
        .expect("import");
    v
}

/// Drops the schema 5 tables and marks the vault as schema 4 whose last write recorded the
/// digest of its raw tables (for upgrade tests).
pub(crate) fn drop_schema_5_tables(conn: &Connection) {
    crate::tests_recordings::drop_schema_6_tables(conn);
    conn.execute_batch(
        "DROP TABLE IF EXISTS pattern_decisions;
         DROP INDEX IF EXISTS review_months_month;
         DROP TABLE IF EXISTS pattern_candidates;
         DROP TABLE IF EXISTS review_months;
         DROP TABLE IF EXISTS review_answers;
         DROP TABLE IF EXISTS document_texts;
         DROP TABLE IF EXISTS review_units;
         DROP TABLE IF EXISTS review_runs;
         UPDATE case_meta SET value = '4' WHERE key = 'schema_version';",
    )
    .expect("downgrade to schema 4");
    // As a schema 4 write would have: the raw digest after the change.
    let digest = crate::vault::raw_digest(conn).expect("digest");
    crate::audit::append(
        conn,
        "test_schema_4_write",
        &serde_json::json!({ "raw_digest": digest.0 }),
    )
    .expect("record digest");
}

fn answer(starter: &str, text: &str) -> ReviewRow {
    ReviewRow::Answer(ReviewAnswerRow {
        starter_id: starter.into(),
        text: text.into(),
        sources_json: "[]".into(),
        removed_count: 1,
        items_considered: 12,
        safety: false,
        model_id: "gemma4-e4b".into(),
        created_utc: chrono::Utc::now(),
    })
}

fn month(m: &str, batch: u32) -> ReviewRow {
    ReviewRow::Month(ReviewMonthRow {
        month: m.into(),
        batch,
        fingerprint: "f".repeat(64),
        notes_json: r#"[{"text":"Alex asked to swap the weekend. [S1]","sources":[]}]"#.into(),
        message_count: 40,
        safety: false,
        model_id: "gemma4-e4b".into(),
        created_utc: chrono::Utc::now(),
    })
}

fn unit(key: &str, rows: Vec<ReviewRow>) -> UnitSave {
    UnitSave {
        unit_key: key.into(),
        stage: "Questions".into(),
        state: UnitState::Done,
        detail: None,
        ms: 1_500,
        rows,
    }
}

fn first_guid(v: &Vault) -> String {
    v.review_messages().expect("messages")[0].guid.clone()
}

#[test]
fn new_vault_has_an_empty_review_that_verifies() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = vault(root.path());
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.review_digest_matches, Some(true));
    assert_eq!(report.review_rows_checked, 0);
    assert!(v.review_runs().expect("runs").is_empty());
}

#[test]
fn units_are_saved_once_in_one_transaction_and_audited() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault(root.path());
    let run = v.begin_run("{}", "Prepare").expect("run");
    assert_eq!(run.state, "Running");
    assert!(!v.unit_done(&run.id, "q:school_medical").expect("done?"));

    v.save_unit(
        &run.id,
        &unit(
            "q:school_medical",
            vec![answer(
                "school_medical",
                "You took Sam to the dentist. [S2]",
            )],
        ),
    )
    .expect("save");
    assert!(v.unit_done(&run.id, "q:school_medical").expect("done?"));
    // Saving the same unit again is refused, and nothing is added.
    let again = v.save_unit(
        &run.id,
        &unit("q:school_medical", vec![answer("school_medical", "other")]),
    );
    assert!(
        matches!(again, Err(VaultError::InvalidInput(_))),
        "{again:?}"
    );
    let answers = v.review_answers(&run.id).expect("answers");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].text, "You took Sam to the dentist. [S2]");

    // A unit without derived rows is bookkeeping only: no audit event.
    let before = v.audit_log().expect("log").len();
    v.save_unit(
        &run.id,
        &UnitSave {
            state: UnitState::Skipped,
            ..unit("file:gemma4-e4b", Vec::new())
        },
    )
    .expect("save skipped");
    assert_eq!(v.audit_log().expect("log").len(), before);

    let saved: Vec<_> = v
        .audit_log()
        .expect("log")
        .into_iter()
        .filter(|e| e.action == "review_saved")
        .collect();
    assert_eq!(saved.len(), 1);
    let detail: serde_json::Value = serde_json::from_str(&saved[0].detail_json).expect("json");
    assert_eq!(detail["unit_key"], "q:school_medical");
    assert_eq!(
        detail["review_digest"],
        v.review_digest().expect("digest").0
    );

    let units = v.review_units(&run.id).expect("units");
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].ms, 1_500);
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn run_states_are_kept_and_audited() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault(root.path());
    let run = v.begin_run(r#"{"x":1}"#, "Prepare").expect("run");
    v.set_run_state(
        &run.id,
        "Paused",
        Some("The case was locked."),
        "VoiceNotes",
    )
    .expect("pause");
    let back = v.review_run(&run.id).expect("read").expect("run");
    assert_eq!(back.state, "Paused");
    assert_eq!(back.stage, "VoiceNotes");
    assert_eq!(back.stop_reason.as_deref(), Some("The case was locked."));
    assert!(back.finished_utc.is_none());
    v.set_run_state(&run.id, "Finished", None, "Assemble")
        .expect("finish");
    let back = v.review_run(&run.id).expect("read").expect("run");
    assert!(back.finished_utc.is_some());
    assert_eq!(
        v.latest_finished_run().expect("latest").map(|r| r.id),
        Some(run.id.clone())
    );
    assert!(v.mark_review_opened(&run.id).expect("open"));
    assert!(!v.mark_review_opened(&run.id).expect("open again"));
    let actions: Vec<String> = v
        .audit_log()
        .expect("log")
        .into_iter()
        .map(|e| e.action)
        .filter(|a| a.starts_with("review_"))
        .collect();
    assert_eq!(
        actions,
        ["review_started", "review_paused", "review_finished"]
    );
}

#[test]
fn tampered_review_rows_are_reported_and_block_new_saves() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault(root.path());
    let run = v.begin_run("{}", "Questions").expect("run");
    v.save_unit(
        &run.id,
        &unit(
            "q:other_side",
            vec![answer("other_side", "Nothing found. [S1]")],
        ),
    )
    .expect("save");
    v.conn()
        .execute(
            "UPDATE review_answers SET text = 'Alex is a liar. [S1]'",
            [],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert!(!report.is_ok());
    assert_eq!(
        report.review_rows_altered,
        vec![format!("review_answers/{}/other_side", run.id)]
    );
    assert_eq!(report.review_digest_matches, Some(false));
    let refused = v.save_unit(
        &run.id,
        &unit("q:gaps_3_months", vec![answer("gaps_3_months", "x [S1]")]),
    );
    assert!(
        matches!(refused, Err(VaultError::Corrupt(_))),
        "{refused:?}"
    );
}

#[test]
fn months_copy_forward_and_candidates_are_kept_once() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault(root.path());
    let guid = first_guid(&v);
    let first = v.begin_run("{}", "Months").expect("run");
    let candidate = |quote: &str| ReviewRow::Candidate {
        message_guid: guid.clone(),
        category: "Controlling".into(),
        quote: quote.into(),
        model_id: "gemma4-e4b".into(),
    };
    v.save_unit(
        &first.id,
        &UnitSave {
            stage: "Months".into(),
            ..unit(
                "month:2024-03:1",
                vec![month("2024-03", 1), candidate("first quote")],
            )
        },
    )
    .expect("save month");
    v.set_run_state(&first.id, "Finished", None, "Assemble")
        .expect("finish");

    let second = v.begin_run("{}", "Months").expect("run 2");
    let copied = v
        .copy_month(
            &first.id,
            &second.id,
            "2024-03",
            "month:2024-03:1",
            "Months",
        )
        .expect("copy");
    assert_eq!(copied, 1);
    let months = v.review_months(&second.id).expect("months");
    assert_eq!(months.len(), 1);
    assert_eq!(months[0].month, "2024-03");
    assert_eq!(
        v.review_units(&second.id).expect("units")[0].state,
        UnitState::Copied
    );

    // The same (message, category) is not added twice; the first quote stays.
    v.save_unit(
        &second.id,
        &UnitSave {
            stage: "Months".into(),
            ..unit(
                "month:2024-04:1",
                vec![month("2024-04", 1), candidate("second")],
            )
        },
    )
    .expect("save");
    let candidates = v.pattern_candidates().expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].quote, "first quote");
    assert_eq!(candidates[0].first_run_id, first.id);
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.review_rows_checked, 4);
}

#[test]
fn keep_tags_the_message_and_undo_removes_only_its_own_tag() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault(root.path());
    let guid = first_guid(&v);
    let run = v.begin_run("{}", "Months").expect("run");
    v.save_unit(
        &run.id,
        &unit(
            "month:2024-03:1",
            vec![ReviewRow::Candidate {
                message_guid: guid.clone(),
                category: "Threats".into(),
                quote: "some words".into(),
                model_id: "m".into(),
            }],
        ),
    )
    .expect("save");
    let tag = "Threats / Harassment";

    v.pattern_decide(&guid, "Threats", Some(CandidateDecision::Kept), tag)
        .expect("keep");
    assert_eq!(v.tags_for(&guid).expect("tags"), vec![tag]);
    let c = &v.pattern_candidates().expect("candidates")[0];
    assert_eq!(c.decision.as_deref(), Some("Kept"));
    assert!(c.decided_utc.is_some());

    v.pattern_decide(&guid, "Threats", None, tag).expect("undo");
    assert!(v.tags_for(&guid).expect("tags").is_empty());
    assert!(v.pattern_candidates().expect("c")[0].decision.is_none());

    // A tag she had added herself before is not removed by an undo.
    v.add_tag(&guid, tag).expect("own tag");
    v.pattern_decide(&guid, "Threats", Some(CandidateDecision::Kept), tag)
        .expect("keep");
    v.pattern_decide(&guid, "Threats", None, tag).expect("undo");
    assert_eq!(v.tags_for(&guid).expect("tags"), vec![tag]);

    v.pattern_decide(&guid, "Threats", Some(CandidateDecision::NotRelevant), tag)
        .expect("not relevant");
    assert_eq!(
        v.pattern_candidates().expect("c")[0].decision.as_deref(),
        Some("NotRelevant")
    );
    let actions: Vec<String> = v
        .audit_log()
        .expect("log")
        .into_iter()
        .map(|e| e.action)
        .filter(|a| a.starts_with("pattern_") || a.starts_with("tag_"))
        .collect();
    assert_eq!(
        actions,
        [
            "tag_added",
            "pattern_decision",
            "tag_removed",
            "pattern_decision_undone",
            "tag_added",
            "pattern_decision",
            "pattern_decision_undone",
            "pattern_decision",
        ]
    );
    assert!(matches!(
        v.pattern_decide("nope", "Threats", None, tag),
        Err(VaultError::NotFound(_))
    ));
}

#[test]
fn schema_4_vault_is_upgraded_on_open() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let v = vault(root.path());
        drop_schema_5_tables(v.conn());
    }
    let mut v = Vault::open(&root.path().join("case"), &pass()).expect("open upgrades");
    let last = v.audit_log().expect("audit").pop().expect("event");
    assert_eq!(last.action, "schema_upgraded");
    let detail: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(detail["from"], "4");
    assert_eq!(detail["to"], "6");
    assert_eq!(detail["pre_upgrade_digest_matched"], true);
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.review_digest_matches, Some(true));
    let run = v.begin_run("{}", "Prepare").expect("run on upgraded vault");
    v.save_unit(&run.id, &unit("q:x", vec![answer("x", "y [S1]")]))
        .expect("save");
}

#[test]
fn review_messages_and_documents_needing_text() {
    let root = tempfile::tempdir().expect("tempdir");
    let v = vault(root.path());
    let messages = v.review_messages().expect("messages");
    assert!(!messages.is_empty());
    assert!(messages.windows(2).all(|w| w[0].sent_utc <= w[1].sent_utc));
    assert!(v.documents_needing_text().expect("docs").is_empty());
    assert!(v.document_text("none").expect("text").is_none());
    assert!(v.last_import_utc().expect("import").is_some());
}
