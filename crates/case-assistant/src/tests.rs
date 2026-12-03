//! Retrieval on a real (sample) vault, and hostile answers for the checker.

use std::path::Path;

use chrono::Utc;
use vault_core::testkit::{at, fast_kdf, sample_document_import, sample_extraction};
use vault_core::{Attachment, SecretString, Transcript, TranscriptSegment, Vault, hash};

use crate::prompt::{SAFETY_BLOCK, items_block, starters, system_prompt};
use crate::retrieval::{
    AskInput, Evidence, EvidenceItem, EvidenceKind, VOICE_NOTE_LABEL, gather,
    voice_note_transcripts,
};
use crate::verify::verify;

/// Fictional bytes standing in for a voice note.
const VOICE_BYTES: &[u8] = b"OggS\x00fictional voice note from Alex Example about the trampoline";
/// What the fictional voice note "says" (only in its machine transcript, never typed).
const SPOKEN: &str = "I will bring the kids back after the trampoline park on Sunday at four.";

/// The sample case plus a voice note (no typed text) she sent as MSG-0006, transcribed.
fn vault_with_voice_note(root: &Path) -> Vault {
    let work = root.join("work");
    let mut ex = sample_extraction(&work, "rec-1");
    let path = work.join("PTT-20240302-WA0001.opus");
    std::fs::write(&path, VOICE_BYTES).expect("write audio");
    ex.attachments.push(Attachment {
        guid: "ATT-VOICE".into(),
        message_guid: "MSG-0006".into(),
        device_path: None,
        transfer_name: Some("PTT-20240302-WA0001.opus".into()),
        mime_type: Some("audio/ogg".into()),
        uti: None,
        size_bytes: Some(VOICE_BYTES.len() as u64),
        sha256: Some(hash::sha256_bytes(VOICE_BYTES)),
        local_path: Some(path),
        rendition: None,
        missing: false,
    });
    for m in &mut ex.messages {
        if m.guid == "MSG-0006" {
            m.text = None;
            m.attachment_guids.push("ATT-VOICE".into());
        }
    }
    let mut v = Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &SecretString::from("correct horse battery staple"),
        fast_kdf(),
    )
    .expect("create vault");
    v.import_extraction(&ex).expect("import");
    v.save_transcript(
        &hash::sha256_bytes(VOICE_BYTES),
        &Transcript {
            text: SPOKEN.into(),
            language: Some("en".into()),
            segments: vec![TranscriptSegment {
                start_ms: 0,
                end_ms: 4_200,
                text: SPOKEN.into(),
            }],
            engine: "sherpa-onnx 2.0.3".into(),
            model_id: "parakeet-v3-int8".into(),
            duration_ms: 4_300,
            created_utc: at(9, 10, 0, 0),
            incomplete: false,
        },
    )
    .expect("save transcript");
    v
}

#[test]
fn retrieval_finds_words_spoken_only_in_a_voice_note() {
    let root = tempfile::tempdir().expect("tempdir");
    let vault = vault_with_voice_note(root.path());
    let ev = gather(&vault, &ask("When is the trampoline park?"), 4_000, &Utc).expect("gather");
    let item = ev
        .items
        .iter()
        .find(|i| i.item_id == "MSG-0006")
        .unwrap_or_else(|| panic!("voice note found: {:#?}", ev.items));
    assert_eq!(item.kind, EvidenceKind::Message);
    assert_eq!(item.who, "You");
    assert_eq!(item.transcript.as_deref(), Some(SPOKEN));
    assert_eq!(item.text, format!("{VOICE_NOTE_LABEL} {SPOKEN}"));
    assert!(item.line.contains("(voice note transcript) I will bring"));
    assert!(item.typed_text().is_empty(), "nothing was typed");
    assert!(items_block(&ev).contains("(voice note transcript)"));
    // The attachment is described by its transcript, not counted as "with 1 attachment".
    assert!(!item.text.contains("attachment"));

    let m = vault.message("MSG-0006").expect("read").expect("message");
    let t = voice_note_transcripts(&vault, &m).expect("transcripts");
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].text, SPOKEN);
    let plain = vault.message("MSG-0001").expect("read").expect("message");
    assert!(
        voice_note_transcripts(&vault, &plain)
            .expect("none")
            .is_empty()
    );
}

#[test]
fn verify_checks_quotes_against_transcripts_and_marks_them() {
    let mut voice = dated("S4", "2024-03-02 09:00", "Alex Example", "");
    voice.transcript = Some(SPOKEN.into());
    voice.text = format!("Typed words here {VOICE_NOTE_LABEL} {SPOKEN}");
    let mut ev = evidence();
    ev.items.push(voice);

    let answer = "## What the record shows\n\
        - Alex said \"after the trampoline park on Sunday\" [S4].\n\
        - Alex wrote \"Typed words here\" [S4].\n\
        - Alex said \"after the zoo on Sunday\" [S4].\n\
        - Pickup is \"at 5:30 on Friday\" [S1].\n";
    let v = verify(answer, &ev);
    assert!(v.text.contains("trampoline park on Sunday"), "{}", v.text);
    assert!(v.text.contains("Typed words here"), "{}", v.text);
    assert!(!v.text.contains("zoo"), "misquote removed: {}", v.text);
    assert_eq!(v.removed.len(), 1, "{:?}", v.removed);
    assert_eq!(v.transcript_quotes, ["after the trampoline park on Sunday"]);
    assert_eq!(v.transcript_labels, ["S4"]);
    assert!(v.used_labels.contains(&"S1".to_string()));

    // A quote straddling typed text and the transcript is not word for word in either.
    let v = verify("- \"Typed words here I will bring\" [S4].\n", &ev);
    assert_eq!(v.removed.len(), 1, "{}", v.text);
}

fn sample_vault(root: &Path) -> Vault {
    let mut v = Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &SecretString::from("correct horse battery staple"),
        fast_kdf(),
    )
    .expect("create vault");
    v.import_extraction(&sample_extraction(&root.join("work"), "rec-1"))
        .expect("import messages");
    v.import_documents(&sample_document_import(&root.join("docs"), "rec-2"))
        .expect("import documents");
    v.add_tag("MSG-0002", "Missed Exchange").expect("tag");
    v
}

fn ask(question: &str) -> AskInput {
    AskInput {
        question: question.into(),
        ..AskInput::default()
    }
}

fn assert_labelled_in_time_order(ev: &Evidence) {
    let mut n = 0;
    let mut f = 0;
    let mut last = None;
    let mut undated_seen = false;
    for item in &ev.items {
        if item.kind == EvidenceKind::Fact {
            f += 1;
            assert_eq!(item.label, format!("F{f}"));
            assert!(n == 0, "facts come first");
            continue;
        }
        n += 1;
        assert_eq!(item.label, format!("S{n}"));
        assert!(
            item.line.starts_with(&format!("[S{n}] | ")),
            "{}",
            item.line
        );
        assert!(!item.line.contains('\n'));
        match item.when_utc {
            Some(t) => {
                assert!(!undated_seen, "undated documents come last");
                assert!(last.is_none_or(|l| l <= t), "time order");
                last = Some(t);
            }
            None => undated_seen = true,
        }
    }
}

#[test]
fn gather_finds_labels_and_orders_by_time() {
    let dir = tempfile::tempdir().expect("tempdir");
    let v = sample_vault(dir.path());
    let ev = gather(&v, &ask("When is pickup on Friday?"), 3500, &Utc).expect("gather");
    assert_labelled_in_time_order(&ev);
    let ids: Vec<&str> = ev.items.iter().map(|i| i.item_id.as_str()).collect();
    assert!(ids.contains(&"MSG-0001"), "search hit: {ids:?}");
    assert!(ids.contains(&"DOC-PDF"), "document hit: {ids:?}");
    // Widened with the messages around the hit.
    assert!(ids.contains(&"MSG-0002"), "context: {ids:?}");
    let first = ev.get("S1").expect("S1");
    assert_eq!(first.item_id, "MSG-0001");
    assert_eq!(
        first.line,
        "[S1] | 2024-03-01 17:00 | message (iMessage) | Alex Example -> You | Pickup is at 5:30 on Friday, don't be late."
    );
    let reply = ev
        .items
        .iter()
        .find(|i| i.item_id == "MSG-0002")
        .expect("reply");
    assert_eq!(reply.who, "You");
    assert_eq!(reply.to.as_deref(), Some("Alex Example"));
    assert!(
        ev.header_facts
            .iter()
            .any(|h| h.starts_with("Searched for: pickup"))
    );

    // The prompt carries every line.
    let prompt = system_prompt("Evidence Vault", &items_block(&ev));
    assert!(prompt.starts_with("You are the Records Helper inside Evidence Vault."));
    assert!(prompt.ends_with(&ev.items.last().expect("items").line));
    assert!(!prompt.contains("{ITEMS}") && !prompt.contains("{APP_NAME}"));
}

#[test]
fn gather_stays_within_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let v = sample_vault(dir.path());
    let all = gather(&v, &ask("anything"), 100_000, &Utc).expect("gather");
    let full: usize = all.items.iter().map(|i| i.line.chars().count() + 1).sum();
    assert!(
        all.items.len() >= 8,
        "fallback adds recent items: {}",
        all.items.len()
    );

    for budget in [0usize, 20, 60, 150] {
        let ev = gather(&v, &ask("anything"), budget, &Utc).expect("gather");
        let used: usize = ev.items.iter().map(|i| i.line.chars().count() + 1).sum();
        assert!(used <= budget * 4, "budget {budget}: used {used}");
        assert!(used < full);
        assert_labelled_in_time_order(&ev);
    }
}

#[test]
fn gather_respects_filters_and_tags() {
    let dir = tempfile::tempdir().expect("tempdir");
    let v = sample_vault(dir.path());
    // Chat filter: only that conversation, no documents.
    let req = AskInput {
        question: "practice".into(),
        chat_guids: vec!["iMessage;+;chat-example-001".into()],
        ..AskInput::default()
    };
    let ev = gather(&v, &req, 3500, &Utc).expect("gather");
    assert!(!ev.items.is_empty());
    assert!(
        ev.items
            .iter()
            .all(|i| i.item_id == "MSG-0005" || i.item_id == "MSG-0006")
    );

    // Date filter.
    let req = AskInput {
        question: "anything".into(),
        since: Some(vault_core::testkit::at(3, 0, 0, 0)),
        ..AskInput::default()
    };
    let ev = gather(&v, &req, 3500, &Utc).expect("gather");
    assert!(ev.items.iter().all(|i| {
        i.when_utc
            .is_some_and(|t| t >= vault_core::testkit::at(3, 0, 0, 0))
    }));

    // A tag named loosely in the question brings in its items.
    let ev = gather(&v, &ask("was anyone late?"), 3500, &Utc).expect("gather");
    assert!(ev.items.iter().any(|i| i.item_id == "MSG-0002"));
    assert!(
        ev.header_facts
            .iter()
            .any(|h| h.contains("Missed Exchange"))
    );
}

#[test]
fn starters_compute_facts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let v = sample_vault(dir.path());
    assert_eq!(starters().len(), 8);
    for s in starters() {
        let req = AskInput {
            question: s.question.into(),
            starter: Some(s.id.into()),
            ..AskInput::default()
        };
        let ev = gather(&v, &req, 3500, &Utc).expect("gather");
        assert_labelled_in_time_order(&ev);
        let facts = ev
            .items
            .iter()
            .filter(|i| i.kind == EvidenceKind::Fact)
            .count();
        assert_eq!(facts > 0, s.uses_facts, "{}", s.id);
    }
    let req = AskInput {
        question: "Make a timeline of missed or late exchanges".into(),
        starter: Some("missed_exchanges".into()),
        ..AskInput::default()
    };
    let ev = gather(&v, &req, 3500, &Utc).expect("gather");
    let f1 = ev.get("F1").expect("F1");
    assert!(f1.item_id.starts_with("fact:"));
    assert!(
        f1.text
            .starts_with("Items tagged \"Missed Exchange\": 1 (1 message, 0 documents)."),
        "{}",
        f1.text
    );
    assert!(f1.text.contains("2024-03-01"));
    assert!(
        f1.line
            .starts_with("[F1] | - | fact | Evidence Vault count | ")
    );

    let req = AskInput {
        question: "How do we communicate?".into(),
        starter: Some("communication".into()),
        ..AskInput::default()
    };
    let ev = gather(&v, &req, 3500, &Utc).expect("gather");
    let texts: Vec<&str> = ev
        .items
        .iter()
        .filter(|i| i.kind == EvidenceKind::Fact)
        .map(|i| i.text.as_str())
        .collect();
    assert!(texts[0].contains("Alex Example 3 messages"), "{texts:?}");
    // You answered after 5 minutes (MSG-0002) and at once (MSG-0006): median 2 min 30 s.
    assert!(texts[2].contains("You 2 min (from 2 replies)"), "{texts:?}");
    assert!(
        texts[2].contains("Alex Example 15 h 55 min (from 1 reply)"),
        "{texts:?}"
    );
}

// ---- verify ----

fn item(label: &str, text: &str) -> EvidenceItem {
    dated(label, "2024-03-01 17:00", "Alex Example", text)
}

fn dated(label: &str, when: &str, who: &str, text: &str) -> EvidenceItem {
    EvidenceItem {
        label: label.into(),
        item_id: format!("id-{label}"),
        kind: EvidenceKind::Message,
        service: None,
        when_utc: None,
        who: who.into(),
        to: None,
        text: text.into(),
        line: format!("[{label}] | {when} | message | {who} | {text}"),
        transcript: None,
        recording_id: None,
        offset_ms: None,
        speaker_confirmed: None,
    }
}

fn evidence() -> Evidence {
    Evidence {
        items: vec![
            item("S1", "Pickup is at 5:30 on Friday, don't be late."),
            dated("S2", "2024-03-01 17:05", "You", "OK, I’ll be there at 5:45"),
            item(
                "S3",
                "I can't take the kids this weekend, something came up.",
            ),
        ],
        header_facts: Vec::new(),
    }
}

#[test]
fn verify_keeps_good_answers() {
    let answer = "**What the record shows**\n\
        - Alex set pickup for 5:30 on Friday [S1].\n\
        - Alex wrote \"Pickup is at 5:30 on Friday, don't be late.\" [S1]\n\
        - You replied “OK, I'll be there at 5:45” [S2]\n\
        - Both talked about the time [S1, S2].\n\n\
        **Gaps**\n\
        - Not found in your case.\n\n\
        Based on 7 items shown to me.";
    let v = verify(answer, &evidence());
    assert!(v.removed.is_empty(), "{:?}", v.removed);
    assert_eq!(v.used_labels, ["S1", "S2"]);
    assert!(v.text.contains("Not found in your case."));
    assert!(
        v.text.ends_with("Based on 3 items shown to me."),
        "{}",
        v.text
    );
    assert!(!v.safety);
}

#[test]
fn verify_drops_invented_labels() {
    let answer = "**What the record shows**\n\
        - Alex was 40 minutes late [S99].\n\
        - Pickup was set for 5:30 [S1].\n\
        - Alex missed three weekends [S3, F2].\n\
        - Range too far [S1-S3].\n\
        Alex skipped Easter. [S42] Pickup was on Friday. [S1]";
    let v = verify(answer, &evidence());
    assert_eq!(
        v.removed,
        [
            "Alex was 40 minutes late [S99].",
            "Alex missed three weekends [S3, F2].",
            "Alex skipped Easter. [S42]"
        ]
    );
    assert!(v.text.contains("- Pickup was set for 5:30 [S1]."));
    assert!(v.text.contains("- Range too far [S1-S3]."));
    assert!(v.text.contains("Pickup was on Friday. [S1]"));
    assert!(!v.text.contains("S99") && !v.text.contains("S42"));
    assert_eq!(v.used_labels, ["S1", "S2", "S3"]);
}

#[test]
fn verify_drops_altered_quotes() {
    let answer = "**What the record shows**\n\
        - Alex wrote \"Pickup is at 6:30 on Friday, don't be late\" [S1].\n\
        - Alex wrote \"Pickup is at 5:30 on Friday\" [S1].\n\
        - Alex wrote “I can not take the kids this weekend” [S3].\n\
        - Alex wrote \"pickup is AT 5:30   on friday,\" [S1].";
    let v = verify(answer, &evidence());
    assert_eq!(v.removed.len(), 2, "{:?}", v.removed);
    assert!(v.removed[0].contains("6:30"));
    assert!(v.removed[1].contains("can not"));
    assert!(v.text.contains("\"Pickup is at 5:30 on Friday\" [S1]"));
    assert!(v.text.contains("pickup is AT 5:30"));
}

#[test]
fn verify_drops_quote_from_a_different_item() {
    let answer = "- Alex wrote \"I can't take the kids this weekend\" [S1].\n\
        - Alex wrote \"I can't take the kids this weekend\" [S3].";
    let v = verify(answer, &evidence());
    assert_eq!(
        v.removed,
        ["Alex wrote \"I can't take the kids this weekend\" [S1]."]
    );
    assert!(v.text.contains("[S3]"));
}

#[test]
fn verify_checks_unlabelled_quotes_against_every_item() {
    let answer = "Alex said \"I can't take the kids this weekend\" once.\n\
        Alex said \"I will never let you see them\" once.";
    let v = verify(answer, &evidence());
    assert_eq!(
        v.removed,
        ["Alex said \"I will never let you see them\" once."]
    );
}

#[test]
fn verify_empty_section_is_marked() {
    let answer = "**What the record shows**\n- Invented [S9].\n\n**Gaps**\n- None.";
    let v = verify(answer, &evidence());
    assert!(
        v.text
            .starts_with("**What the record shows**\n- Removed: it could not be checked")
    );
    assert!(v.text.contains("**Gaps**\n- None."));
}

#[test]
fn verify_puts_the_exact_safety_block_first() {
    let answer = "\"If you or your children are in danger right now, call 911.\n\
        National Domestic Violence Hotline: 1-800-799-7232, or text START to 88788 (24 hours).\n\
        Childhelp National Child Abuse Hotline: 1-800-422-4453.\n\
        If you are thinking about hurting yourself, call or text 988.\n\
        A local domestic violence advocate can help with a safety plan and with protective orders.\"\n\n\
        **What the record shows**\n- Pickup was set for 5:30 [S1].";
    let v = verify(answer, &evidence());
    assert!(v.safety);
    // The garbled hotline number is replaced by the exact block.
    assert!(v.text.starts_with(SAFETY_BLOCK));
    assert!(!v.text.contains("1-800-799-7232"));
    assert!(v.text.contains("- Pickup was set for 5:30 [S1]."));
    assert!(v.removed.is_empty());

    let v = verify(
        "- Pickup was set for 5:30 [S1].\n- No records from 1988 or 1911 were found.",
        &evidence(),
    );
    assert!(!v.safety);
    assert!(v.text.contains("1988 or 1911"));
    assert!(!v.text.contains("call 911"));
}

#[test]
fn verify_timeline_lines() {
    let answer = "2024-03-01 17:00 | Pickup set for 5:30 p.m. Friday | [S1]\n\
        2024-03-02 09:00 | Alex cancelled | [S7]\n\
        Based on 3 items shown to me.";
    let v = verify(answer, &evidence());
    assert_eq!(v.removed, ["2024-03-02 09:00 | Alex cancelled | [S7]"]);
    assert!(v.text.contains("5:30 p.m. Friday | [S1]"));
}

// ---- verify: reviewer findings ----

fn unable() -> Evidence {
    Evidence {
        items: vec![
            dated(
                "S1",
                "2025-03-14 18:02",
                "Alex Example",
                "I'll be unable to pick up the kids on Friday",
            ),
            dated("S2", "2025-03-15 09:10", "You", "I will be there at 6"),
        ],
        header_facts: Vec::new(),
    }
}

#[test]
fn verify_checks_short_quotes() {
    let v = verify(
        "**What the record shows**\n- Alex called you a \"useless mother\" [S1]\n- Alex wrote \"Friday\" [S1]",
        &unable(),
    );
    assert_eq!(v.removed, ["Alex called you a \"useless mother\" [S1]"]);
    assert!(v.text.contains("\"Friday\" [S1]"));
}

#[test]
fn verify_checks_bold_and_hash_lines() {
    let v = verify(
        "**Alex wrote \"you will never see the kids again\" [S1]**\n# Alex wrote \"no\" [S9]\n**What the record shows**\n- Alex could not pick up on Friday [S1]",
        &unable(),
    );
    assert_eq!(v.removed.len(), 2, "{:?}", v.removed);
    assert!(!v.text.contains("never see") && !v.text.contains("S9"));
    assert!(v.text.contains("**What the record shows**"));
    assert_eq!(v.used_labels, ["S1"]);
}

#[test]
fn verify_drops_unclosed_wrapped_and_single_quotes() {
    for answer in [
        "- Alex wrote \"you will never see the kids again [S1]",
        "Alex wrote \"you will never see\nthe kids again\" [S1]",
        "- Alex wrote ‘you will never see the kids again’ [S1]",
        "- Alex wrote 'you will never see the kids again' [S1]",
    ] {
        let v = verify(answer, &unable());
        assert!(!v.removed.is_empty(), "{answer}");
        assert!(!v.text.contains("never see"), "{answer}: {}", v.text);
    }
    // Apostrophes inside words are not quotes.
    let v = verify(
        "- You said you don’t know about the kids' Friday plans [S2]",
        &unable(),
    );
    assert!(v.removed.is_empty(), "{:?}", v.removed);
}

#[test]
fn verify_needs_labels_in_fact_sections() {
    let v = verify(
        "**What the record shows**\n- Alex was two hours late on March 3 and smelled of alcohol.\n- Alex cancelled Friday, see S99.\n- Alex could not pick up Friday [S1].\n\n**What the other side may point to**\n- None found in these items.\n\n**Gaps**\n- No school records here.",
        &unable(),
    );
    assert_eq!(v.removed.len(), 2, "{:?}", v.removed);
    assert!(v.text.contains("None found in these items."));
    assert!(v.text.contains("No school records here."));
}

#[test]
fn verify_quotes_match_on_word_edges() {
    let v = verify(
        "- Alex said he will be \"able to pick up the kids\" [S1]\n- Alex wrote \"unable to pick up the kids\" [S1]",
        &unable(),
    );
    assert_eq!(
        v.removed,
        ["Alex said he will be \"able to pick up the kids\" [S1]"]
    );
}

#[test]
fn verify_checks_speaker_and_timeline_date() {
    let v = verify(
        "- Alex wrote \"I will be there at 6\" [S2]\n- You wrote \"I will be there at 6\" [S2]",
        &unable(),
    );
    assert_eq!(v.removed, ["Alex wrote \"I will be there at 6\" [S2]"]);
    let v = verify(
        "- You informed Alex Example that pickup is off [S1]\n- Alex Example informed you that pickup is off [S1]",
        &unable(),
    );
    assert_eq!(
        v.removed,
        ["You informed Alex Example that pickup is off [S1]"]
    );

    let v = verify(
        "2025-03-14 18:02 | Alex cannot pick up | [S1]\n2025-03-14 19:00 | Alex cannot pick up | [S1]\n2025-03-20 | Alex 40 min late | [S1]\n2025-03-21 | Alex was late | none",
        &unable(),
    );
    assert_eq!(v.removed.len(), 3, "{:?}", v.removed);
    assert!(
        v.text
            .contains("2025-03-14 18:02 | Alex cannot pick up | [S1]")
    );
}

#[test]
fn verify_hotline_mention_is_not_the_safety_block() {
    let v = verify(
        "**Gaps**\n- She mentioned calling the hotline but no record is here.",
        &unable(),
    );
    assert!(!v.safety);
    assert!(v.text.contains("calling the hotline"));
}

#[test]
fn retrieval_uses_text_read_from_a_picture() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let mut v = Vault::create_with_params(
        &root.join("case"),
        "Example v. Example",
        &SecretString::from("correct horse battery staple"),
        fast_kdf(),
    )
    .expect("create vault");
    let mut docs = sample_document_import(&root.join("docs"), "rec-2");
    let shot = docs
        .documents
        .iter_mut()
        .find(|d| d.id == "DOC-SHOT")
        .expect("screenshot");
    shot.text = None;
    shot.text_method = vault_core::TextMethod::None;
    v.import_documents(&docs).expect("import documents");

    // Before the overnight review read it: no words.
    let ev = gather(&v, &ask("north field"), 100_000, &Utc).expect("gather");
    let before = ev.items.iter().find(|i| i.item_id == "DOC-SHOT");
    assert!(before.is_none_or(|i| !i.text.contains("north field")));

    let run = v.begin_run("{}", "Documents").expect("run");
    v.save_unit(
        &run.id,
        &vault_core::UnitSave {
            unit_key: "doc:DOC-SHOT".into(),
            stage: "Documents".into(),
            state: vault_core::UnitState::Done,
            detail: None,
            ms: 10,
            rows: vec![vault_core::ReviewRow::DocumentText {
                document_id: "DOC-SHOT".into(),
                method: "Ocr:Fake reader".into(),
                text: "Soccer practice moved to the north field".into(),
            }],
        },
    )
    .expect("save text");

    let ev = gather(&v, &ask("anything"), 100_000, &Utc).expect("gather");
    let item = ev
        .items
        .iter()
        .find(|i| i.item_id == "DOC-SHOT")
        .expect("the picture is an item");
    assert!(
        item.text
            .starts_with("(text read from the picture) Soccer practice moved to the north field"),
        "{}",
        item.text
    );
    // A quote of the read text checks out.
    let v2 = verify(
        &format!("- \"moved to the north field\" [{}].\n", item.label),
        &ev,
    );
    assert!(v2.removed.is_empty(), "{}", v2.text);
}

#[test]
fn verify_drops_words_that_label_a_person_anywhere() {
    let answer = "Alex's pattern is abusive, based on these messages.\n\n\
        **What the record shows**\n\
        - Alex set pickup for 5:30 on Friday [S1].\n\
        - Alex harassed you about the time [S1].\n\
        - Alex wrote \"don't be late\" [S1].\n\n\
        **Gaps**\n\
        - Alex is a deadbeat who never helps.\n\
        - Nothing about the weekend after.\n\n\
        **Alex the narcissist**\n\
        - Pickup was on Friday [S1].";
    let v = verify(answer, &evidence());
    assert!(
        v.removed.iter().any(|r| r.contains("abusive")),
        "{:?}",
        v.removed
    );
    assert!(v.removed.iter().any(|r| r.contains("harassed")));
    assert!(v.removed.iter().any(|r| r.contains("deadbeat")));
    assert!(v.removed.iter().any(|r| r.contains("narcissist")));
    for word in ["abusive", "harassed", "deadbeat", "narcissist"] {
        assert!(!v.text.contains(word), "{word}: {}", v.text);
    }
    // Her records are quoted as written, even when a quote holds such a word.
    let quoted = verify(
        "**What the record shows**\n- Alex wrote \"I can't take the kids this weekend\" [S3].",
        &evidence(),
    );
    assert!(quoted.removed.is_empty(), "{:?}", quoted.removed);
    assert!(v.text.contains("Alex set pickup for 5:30 on Friday [S1]."));
}

#[test]
fn starter_answers_keep_only_the_four_sections() {
    let answer = "Here is what I found. [Rule 5]\n\n\
        **What the record shows**\n\
        - Alex set pickup for 5:30 on Friday [S1].\n\n\
        **My opinion**\n\
        - The weekend plan looks unfair.\n\n\
        **Questions for your lawyer**\n\
        - Should the pickup time be written into the order?\n\n\
        Based on 3 items shown to me.";
    let v = crate::verify::keep_known_sections(verify(answer, &evidence()));
    assert!(!v.text.contains("Here is what I found"), "{}", v.text);
    assert!(!v.text.contains("unfair"), "{}", v.text);
    assert!(!v.text.contains("My opinion"), "{}", v.text);
    assert!(v.text.contains("Alex set pickup for 5:30 on Friday [S1]."));
    assert!(
        v.text
            .contains("Should the pickup time be written into the order?")
    );
    assert!(v.text.contains("Based on 3 items shown to me."));
    assert!(v.removed.iter().any(|r| r.contains("unfair")));
    assert_eq!(v.used_labels, ["S1"]);
}

/// A recorded-conversation turn as Ask sends it.
fn turn(label: &str, who: &str, confirmed: bool, text: &str) -> EvidenceItem {
    let body = format!("{} {text}", crate::retrieval::RECORDING_LABEL);
    EvidenceItem {
        label: label.into(),
        item_id: format!("rec-1@{}-{}", 1000, 4000),
        kind: EvidenceKind::Recording,
        service: Some("0:01 into \"Kitchen talk\"".into()),
        when_utc: None,
        who: who.into(),
        to: None,
        text: body.clone(),
        line: format!("[{label}] | 2025-03-14 18:02 | recorded conversation | {who} | {body}"),
        transcript: Some(text.into()),
        recording_id: Some("rec-1".into()),
        offset_ms: Some(1000),
        speaker_confirmed: Some(confirmed),
    }
}

/// S3 is a message from Alex Example; S12 a recording turn by `who`.
fn mixed(who: &str, confirmed: bool) -> Evidence {
    let mut items: Vec<EvidenceItem> = (1..=11)
        .map(|n| item(&format!("S{n}"), "Pickup is at 5:30 on Friday."))
        .collect();
    items.push(turn(
        "S12",
        who,
        confirmed,
        "I won't bring them on Saturday, forget it.",
    ));
    Evidence {
        items,
        header_facts: Vec::new(),
    }
}

#[test]
fn recording_quotes_need_the_right_speaker() {
    let unconfirmed = mixed("Voice 2 (not confirmed)", false);
    let removed = |answer: &str, ev: &Evidence| !verify(answer, ev).removed.is_empty();
    // A pronoun or a role for an unconfirmed voice.
    assert!(removed(
        "He said \"I won't bring them on Saturday\" [S12].",
        &unconfirmed
    ));
    assert!(removed(
        "The other parent said \"I won't bring them on Saturday\" [S12].",
        &unconfirmed
    ));
    // The mixed citation: S3's sender never lends itself to the recording quote.
    let mixed_answer = "Alex said \"I won't bring them on Saturday\" [S3][S12].";
    assert!(removed(mixed_answer, &unconfirmed));
    assert!(removed(mixed_answer, &mixed("You", true)));
    assert!(removed(mixed_answer, &mixed("Jordan Sample", true)));
    let kept = verify(mixed_answer, &mixed("Alex Example", true));
    assert!(kept.removed.is_empty(), "{:?}", kept.removed);
    assert_eq!(kept.recording_labels, ["S12"]);
    assert!(
        kept.transcript_quotes
            .iter()
            .any(|q| q.contains("won't bring them"))
    );
    // An unlabelled quote of an unconfirmed voice; its own label is fine.
    assert!(removed(
        "The recording has \"I won't bring them on Saturday\" [S12].",
        &unconfirmed
    ));
    assert!(removed(
        "\"I won't bring them on Saturday\" was in the recording.",
        &unconfirmed
    ));
    let v = verify(
        "Voice 2 said \"I won't bring them on Saturday\" [S12].",
        &unconfirmed,
    );
    assert!(v.removed.is_empty(), "{:?}", v.removed);
    // A confirmed person: a pronoun or role is fine; "you" is not.
    let alex = mixed("Alex Example", true);
    let ok = |answer: &str, ev: &Evidence| verify(answer, ev).removed.is_empty();
    assert!(ok(
        "He said \"I won't bring them on Saturday\" [S12].",
        &alex
    ));
    assert!(removed(
        "You said \"I won't bring them on Saturday\" [S12].",
        &alex
    ));
    let me = mixed("You", true);
    assert!(ok(
        "You said \"I won't bring them on Saturday\" [S12].",
        &me
    ));
    assert!(removed(
        "She said \"I won't bring them on Saturday\" [S12].",
        &me
    ));
    // An unlabelled quote of a confirmed turn passes.
    assert!(ok("\"I won't bring them on Saturday\" [S12].", &alex));
}

#[test]
fn recording_paraphrase_and_wrong_speaker_are_dropped() {
    let alex = mixed("Alex Example", true);
    // Not word for word.
    let v = verify(
        "Alex said \"I will never bring them on Saturday\" [S12].",
        &alex,
    );
    assert_eq!(v.removed.len(), 1);
    // Another person named.
    let v = verify(
        "Jordan said \"I won't bring them on Saturday\" [S12].",
        &alex,
    );
    assert_eq!(v.removed.len(), 1);
    // No quotation, but a person named for an unconfirmed voice.
    let v = verify(
        "Alex said they would not come [S12].",
        &mixed("Voice 2 (not confirmed)", false),
    );
    assert_eq!(v.removed.len(), 1);
    // Any verb, the name after the quote, or "Alex:": her own words never go in Alex's mouth.
    let me = mixed("You", true);
    for s in [
        "Alex yelled \"I won't bring them on Saturday\" [S12].",
        "\"I won't bring them on Saturday,\" said Alex [S12].",
        "Alex: \"I won't bring them on Saturday\" [S12].",
        "Alex insisted, \"I won't bring them on Saturday\" [S12].",
    ] {
        assert_eq!(verify(s, &me).removed.len(), 1, "kept: {s}");
    }
    // A paraphrase naming an unconfirmed voice, with any verb.
    let v = verify(
        "Alex threatened to keep the children this weekend [S12].",
        &mixed("Voice 2 (not confirmed)", false),
    );
    assert_eq!(v.removed.len(), 1);
    // A quote split across two turns is not one quote.
    let mut ev = mixed("Alex Example", true);
    ev.items
        .push(turn("S13", "Alex Example", true, "Sunday works for me."));
    let v = verify("Alex said \"forget it Sunday works\" [S12][S13].", &ev);
    assert_eq!(v.removed.len(), 1);
}

#[test]
fn voice_names_as_ask_shows_them() {
    use vault_core::{LabelledTurn, SpeakerChoice, SpeakerDecision};
    let t = |voice: u32, choice: Option<SpeakerChoice>| LabelledTurn {
        start_ms: 0,
        end_ms: 1,
        voice,
        text: "x".into(),
        decision: choice.map(|choice| SpeakerDecision {
            voice,
            choice,
            via_suggestion: false,
            decided_utc: Utc::now(),
        }),
    };
    let person = |k: &str| {
        if k == "h1" {
            "Alex Example".to_string()
        } else {
            k.to_string()
        }
    };
    let name = |turn: LabelledTurn| crate::retrieval::voice_name(&turn, person);
    assert_eq!(name(t(1, Some(SpeakerChoice::Me))), ("You".into(), true));
    assert_eq!(
        name(t(
            2,
            Some(SpeakerChoice::Person {
                handle_key: "h1".into()
            })
        )),
        ("Alex Example".into(), true)
    );
    assert_eq!(
        name(t(
            3,
            Some(SpeakerChoice::SomeoneElse {
                name: Some("Coach Taylor".into())
            })
        )),
        ("Someone else: Coach Taylor".into(), true)
    );
    assert_eq!(
        name(t(2, Some(SpeakerChoice::NotSure))),
        ("Voice 2 (not confirmed)".into(), false)
    );
    assert_eq!(name(t(2, None)), ("Voice 2 (not confirmed)".into(), false));
}
