//! Schema 7: people she names herself on a "Who is speaking?" card. All data is fictional
//! (Alex Example, Jordan Sample).

use std::path::Path;

use rusqlite::Connection;

use crate::testkit::{fast_kdf, sample_extraction};
use crate::tests_recordings::{KITCHEN, PICKUP, ids, listen, new_recording, pass, record};
use crate::*;

/// A case that holds two recordings and no messages at all.
fn recordings_only(root: &Path) -> (Vault, String, String) {
    let mut v =
        Vault::create_with_params(&root.join("case"), "Example v. Sample", &pass(), fast_kdf())
            .expect("create vault");
    let files = root.join("files");
    let s = v
        .import_recordings(
            &record("rec-files-1"),
            &[
                new_recording(&files, "Kitchen talk.m4a", KITCHEN),
                new_recording(&files, "Pickup talk.m4a", PICKUP),
            ],
        )
        .expect("import recordings");
    assert!(v.handles().expect("handles").is_empty());
    (v, s.added[0].clone(), s.added[1].clone())
}

#[test]
fn a_typed_person_is_a_person_choice_with_voice_prints() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, pickup) = recordings_only(root.path());
    listen(
        &mut v,
        &kitchen,
        "Can you take them Friday? I will bring them at six.",
    );
    listen(
        &mut v,
        &pickup,
        "Can you take them Friday? I will bring them at six.",
    );

    let alex = v.add_case_person("  Alex   Example ").expect("add");
    assert!(alex.key.starts_with(CASE_PERSON_PREFIX) && is_case_person_key(&alex.key));
    assert_eq!(alex.name, "Alex Example");
    assert_eq!(v.case_people().expect("people"), vec![alex.clone()]);
    assert_eq!(
        v.person_names()
            .expect("names")
            .get(&alex.key)
            .map(String::as_str),
        Some("Alex Example")
    );
    // The raw tables are untouched: no handle, no extraction record.
    assert!(v.handles().expect("handles").is_empty());
    let added = v.audit_log().expect("audit");
    let last = added.last().expect("event");
    assert_eq!(last.action, "case_person_added");
    assert!(last.detail_json.contains("Alex Example"));

    v.decide_speaker(&kitchen, 1, Some(SpeakerChoice::Me), false)
        .expect("me");
    v.decide_speaker(
        &kitchen,
        2,
        Some(SpeakerChoice::Person {
            handle_key: alex.key.clone(),
        }),
        false,
    )
    .expect("typed person");
    // Her choice stores a print for the typed person, so the other recording can suggest it.
    let prints = v
        .voice_prints(&ids().embedding_id, &pickup)
        .expect("prints");
    assert!(
        prints
            .iter()
            .any(|p| p.who_key == format!("handle:{}", alex.key)),
        "{:?}",
        prints.iter().map(|p| &p.who_key).collect::<Vec<_>>()
    );
    let turns = v.recording_turns(&kitchen).expect("turns").expect("some");
    assert!(
        turns
            .turns
            .iter()
            .filter(|t| t.voice == 2)
            .all(|t| t.confirmed())
    );
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.case_people_checked, 1);

    // A key the case does not hold is still refused.
    assert!(matches!(
        v.decide_speaker(
            &kitchen,
            2,
            Some(SpeakerChoice::Person {
                handle_key: format!("{CASE_PERSON_PREFIX}not-here"),
            }),
            false,
        ),
        Err(VaultError::NotFound(_))
    ));
}

#[test]
fn names_are_checked_in_plain_words() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, _, _) = recordings_only(root.path());
    let words = |r: VaultResult<CasePerson>| match r {
        Err(VaultError::InvalidInput(w)) => w,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(words(v.add_case_person("")), "Type the person's name.");
    assert_eq!(
        words(v.add_case_person(" \t\n ")),
        "Type the person's name."
    );
    assert_eq!(
        words(v.add_case_person(&"a".repeat(PERSON_NAME_MAX_CHARS + 1))),
        "That name is too long. Use 80 letters or fewer."
    );
    assert!(
        v.add_case_person(&"a".repeat(PERSON_NAME_MAX_CHARS))
            .is_ok()
    );
    assert_eq!(
        words(v.add_case_person("me")),
        "For your own voice, choose Me."
    );
    for not_a_name in ["Voice 2", "Someone else", "Not sure", "1234", "[S3]"] {
        assert_eq!(
            words(v.add_case_person(not_a_name)),
            "Type the person's name, for example Alex Example.",
            "{not_a_name}"
        );
    }
    // No twin: the same name in another case or spacing is refused.
    v.add_case_person("Jordan Sample").expect("jordan");
    assert_eq!(
        words(v.add_case_person("jordan  SAMPLE")),
        "Jordan Sample is already in this case."
    );
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn a_typed_name_that_a_handle_has_is_not_added_twice() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v =
        Vault::create_with_params(&root.path().join("case"), "Example", &pass(), fast_kdf())
            .expect("create");
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    assert!(matches!(
        v.add_case_person("Alex Example"),
        Err(VaultError::InvalidInput(_))
    ));
    assert!(v.case_people().expect("people").is_empty());
}

#[test]
fn renaming_fixes_a_typo_and_is_audited() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, _, _) = recordings_only(root.path());
    let p = v.add_case_person("Alex Exmaple").expect("add");
    let jordan = v.add_case_person("Jordan Sample").expect("jordan");
    let fixed = v
        .rename_case_person(&p.key, "Alex Example")
        .expect("rename");
    assert_eq!(fixed.name, "Alex Example");
    assert_eq!(fixed.key, p.key);
    let last = v.audit_log().expect("audit").pop().expect("event");
    assert_eq!(last.action, "case_person_renamed");
    let d: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(d["previous_name"], "Alex Exmaple");
    assert_eq!(d["name"], "Alex Example");
    // The same name again writes nothing.
    let n = v.audit_log().expect("audit").len();
    v.rename_case_person(&p.key, "Alex Example").expect("same");
    assert_eq!(v.audit_log().expect("audit").len(), n);
    // Not to someone else's name, not empty, not a handle or an unknown key.
    assert!(v.rename_case_person(&jordan.key, "alex example").is_err());
    assert!(v.rename_case_person(&p.key, "  ").is_err());
    assert!(matches!(
        v.rename_case_person("+15550100", "Alex"),
        Err(VaultError::NotFound(_))
    ));
    assert!(v.verify().expect("verify").is_ok());
}

fn assert_people_mismatch(v: &Vault, key: &str) {
    let r = v.verify().expect("verify");
    assert_eq!(r.case_people_mismatched, vec![key.to_string()], "{r:?}");
    assert!(!r.is_ok());
}

#[test]
fn verify_catches_tampering_with_a_typed_person() {
    // A changed name.
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, _, _) = recordings_only(root.path());
    let p = v.add_case_person("Alex Example").expect("add");
    v.conn()
        .execute("UPDATE case_people SET name = 'Jordan Sample'", [])
        .expect("tamper");
    assert_people_mismatch(&v, &p.key);

    // A deleted row.
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, _, _) = recordings_only(root.path());
    let p = v.add_case_person("Alex Example").expect("add");
    v.conn()
        .execute("DELETE FROM case_people", [])
        .expect("tamper");
    assert_people_mismatch(&v, &p.key);

    // A row the audit log never saw.
    let root = tempfile::tempdir().expect("tempdir");
    let (v, _, _) = recordings_only(root.path());
    v.conn()
        .execute(
            "INSERT INTO case_people (key, name, added_utc)
             VALUES ('person-extra', 'Alex Example', '2025-03-20T00:00:00.000000000Z')",
            [],
        )
        .expect("tamper");
    assert_people_mismatch(&v, "person-extra");
}

#[test]
fn schema_6_vault_is_upgraded_on_open() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let (v, _, _) = recordings_only(root.path());
        v.conn()
            .execute_batch(
                "DROP TABLE case_people;
                 UPDATE case_meta SET value = '6' WHERE key = 'schema_version';",
            )
            .expect("mark 6");
        let raw = crate::vault::raw_digest(v.conn()).expect("digest");
        crate::audit::append(
            v.conn(),
            "test_schema_6_write",
            &serde_json::json!({ "raw_digest": raw.0 }),
        )
        .expect("record");
    }
    let mut v = Vault::open(&root.path().join("case"), &pass()).expect("open upgrades");
    let last = v.audit_log().expect("audit").pop().expect("event");
    assert_eq!(last.action, "schema_upgraded");
    let d: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(d["from"], "6");
    assert_eq!(d["to"], "7");
    assert_eq!(d["pre_upgrade_digest_matched"], true);
    assert_eq!(v.recordings().expect("recordings").len(), 2);
    assert!(v.case_people().expect("people").is_empty());
    assert!(v.verify().expect("verify").is_ok());
    v.add_case_person("Alex Example")
        .expect("works after upgrade");
    assert!(v.verify().expect("verify").is_ok());

    // Same columns in the same order as a new vault.
    let fresh = tempfile::tempdir().expect("tempdir");
    let (n, _, _) = recordings_only(fresh.path());
    let shape = |c: &Connection| -> Vec<(String, String)> {
        let mut s = c
            .prepare(
                "SELECT m.name, group_concat(p.name, ',') FROM sqlite_master m
                 JOIN pragma_table_info(m.name) p WHERE m.type = 'table' GROUP BY m.name ORDER BY m.name",
            )
            .expect("prep");
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("q")
            .collect::<rusqlite::Result<_>>()
            .expect("rows")
    };
    assert_eq!(shape(v.conn()), shape(n.conn()));
}

#[test]
fn schema_6_upgrade_does_not_hide_earlier_tampering() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let (v, kitchen, _) = recordings_only(root.path());
        v.conn()
            .execute_batch(
                "DROP TABLE case_people;
                 UPDATE case_meta SET value = '6' WHERE key = 'schema_version';",
            )
            .expect("mark 6");
        let raw = crate::vault::raw_digest(v.conn()).expect("digest");
        crate::audit::append(
            v.conn(),
            "test_schema_6_write",
            &serde_json::json!({ "raw_digest": raw.0 }),
        )
        .expect("record");
        v.conn()
            .execute(
                "UPDATE recordings SET title = 'Something else' WHERE id = ?1",
                [&kitchen],
            )
            .expect("tamper");
    }
    let v = Vault::open(&root.path().join("case"), &pass()).expect("open");
    let last = v.audit_log().expect("audit").pop().expect("event");
    let d: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(d["pre_upgrade_digest_matched"], false);
    assert!(!v.verify().expect("verify").is_ok());
}

#[test]
fn undo_after_add_removes_an_unused_person_and_is_audited() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = recordings_only(root.path());
    listen(&mut v, &kitchen, "Can you take them Friday?");
    let typo = v.add_case_person("Alex Exmaple").expect("add");
    let choice = SpeakerChoice::Person {
        handle_key: typo.key.clone(),
    };
    v.decide_speaker(&kitchen, 2, Some(choice), false)
        .expect("decide");
    assert_eq!(
        v.person_recording_counts()
            .expect("counts")
            .get(&typo.key)
            .copied(),
        Some(1)
    );
    // Still named on a recording: stays.
    assert!(matches!(
        v.remove_case_person(&typo.key),
        Err(VaultError::InvalidInput(_))
    ));
    v.decide_speaker(&kitchen, 2, None, false).expect("undo");
    v.remove_case_person(&typo.key).expect("remove");
    assert!(v.case_people().expect("people").is_empty());
    let last = v.audit_log().expect("audit").pop().expect("event");
    assert_eq!(last.action, "case_person_removed");
    assert!(last.detail_json.contains("Alex Exmaple"));
    assert!(matches!(
        v.remove_case_person(&typo.key),
        Err(VaultError::NotFound(_))
    ));
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    // The right name can be added after.
    v.add_case_person("Alex Example").expect("right name");
    assert!(v.verify().expect("verify").is_ok());

    // A removed person put back behind the vault's back is caught.
    v.conn()
        .execute(
            "INSERT INTO case_people (key, name, added_utc)
             VALUES (?1, 'Alex Exmaple', '2025-03-20T00:00:00.000000000Z')",
            [&typo.key],
        )
        .expect("tamper");
    assert_people_mismatch(&v, &typo.key);
}

#[test]
fn invisible_characters_do_not_make_a_twin() {
    assert_eq!(
        tidy_person_name("\u{2068}Alex Example\u{2069}"),
        "Alex Example"
    );
    assert_eq!(
        tidy_person_name("\u{202E}Alex\u{200B} \u{FEFF}Example"),
        "Alex Example"
    );
    // A joiner inside a word stays (it shapes letters in Persian); at an edge it goes.
    assert_eq!(
        tidy_person_name("\u{200C}ab\u{200C}cd\u{200C}"),
        "ab\u{200C}cd"
    );
    assert_eq!(
        check_person_name("\u{200B}\u{2068}\u{2069}"),
        Err(PersonNameProblem::Empty)
    );
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, _, _) = recordings_only(root.path());
    let alex = v.add_case_person("Alex Example").expect("add");
    assert!(matches!(
        v.add_case_person("\u{2068}Alex Example\u{2069}"),
        Err(VaultError::InvalidInput(_))
    ));
    assert_eq!(v.case_people().expect("people"), vec![alex]);
}

#[test]
fn name_history_keeps_every_name_she_gave() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, _, _) = recordings_only(root.path());
    let p = v.add_case_person("Alex Exmaple").expect("add");
    v.rename_case_person(&p.key, "Alex Example")
        .expect("rename");
    let h = v.case_people_history().expect("history");
    let names: Vec<&str> = h[&p.key].iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names, vec!["Alex Exmaple", "Alex Example"]);
    assert!(h[&p.key][0].from_utc <= h[&p.key][1].from_utc);
}

#[test]
fn a_message_handle_whose_address_starts_with_person_is_still_a_handle() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = recordings_only(root.path());
    v.import_extraction(&sample_extraction(&root.path().join("work"), "rec-1"))
        .expect("import");
    let record: String = v
        .conn()
        .query_row("SELECT first_record_id FROM handles LIMIT 1", [], |r| {
            r.get(0)
        })
        .expect("record");
    v.conn()
        .execute(
            "INSERT INTO handles (key, raw, display_name, first_record_id)
             VALUES ('person-x@example.com', 'person-x@example.com', 'Jordan Sample', ?1)",
            [&record],
        )
        .expect("handle");
    listen(&mut v, &kitchen, "Can you take them Friday?");
    v.decide_speaker(
        &kitchen,
        2,
        Some(SpeakerChoice::Person {
            handle_key: "person-x@example.com".into(),
        }),
        false,
    )
    .expect("a handle is a person she can pick");
    assert!(!v.is_case_person("person-x@example.com").expect("is"));
    assert!(matches!(
        v.rename_case_person("person-x@example.com", "Jordan"),
        Err(VaultError::NotFound(_))
    ));
    // Renaming her own "Jordan" to the handle's name says where that name comes from.
    let j = v.add_case_person("Jordan").expect("add");
    match v.rename_case_person(&j.key, "Jordan Sample") {
        Err(VaultError::InvalidInput(w)) => {
            assert!(
                w.starts_with("Jordan Sample is already in this case."),
                "{w}"
            );
            assert!(
                w.contains("from your messages") && w.contains("Change"),
                "{w}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
}
