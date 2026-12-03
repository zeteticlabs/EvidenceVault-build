//! Tests with fictional people only (Alex Example, Jordan Sample, Sam and Riley).

use std::collections::HashMap;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::America::Chicago;
use vault_core::ReviewMessage;

use crate::*;

fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Chicago
        .with_ymd_and_hms(y, mo, d, h, mi, 0)
        .single()
        .expect("local time")
        .with_timezone(&Utc)
}

fn msg(guid: &str, from_me: bool, when: DateTime<Utc>, text: &str) -> ReviewMessage {
    ReviewMessage {
        guid: guid.into(),
        chat_guid: Some("chat-alex".into()),
        sender: (!from_me).then(|| "+15550100".to_string()),
        from_me,
        sent_utc: when,
        text: Some(text.into()),
        transcripts: Vec::new(),
    }
}

fn names() -> HashMap<String, String> {
    HashMap::from([("+15550100".to_string(), "Alex Example".to_string())])
}

fn small_case() -> Vec<ReviewMessage> {
    let mut v = vec![
        msg(
            "M1",
            true,
            at(2024, 3, 14, 18, 2),
            "Can we swap this weekend?",
        ),
        msg(
            "M2",
            false,
            at(2024, 3, 14, 18, 30),
            "No. You'll do what I say or you won't see the kids.",
        ),
        msg("M3", false, at(2024, 3, 14, 18, 31), "👍"),
        msg(
            "M4",
            true,
            at(2024, 4, 2, 9, 0),
            "Riley has the dentist on the 14th at 3:30.",
        ),
    ];
    v[3].transcripts.push((
        "a".repeat(64),
        "Hi Alex, it's me. Please bring the [blue] backpack.".into(),
    ));
    v
}

fn plan(messages: &[ReviewMessage]) -> Vec<MonthPlan> {
    let names = names();
    plan_months(CaseText {
        messages,
        names: &names,
        documents: &[],
        recordings: &[],
        tz: Chicago,
    })
}

// ------------------------------------------------------------------ estimate (section 8)

#[test]
fn the_typical_case_estimate_matches_section_8() {
    let counts = OvernightCounts {
        messages: 10_000,
        months: 18,
        batches: 84,
        voice_notes: 40,
        voice_notes_to_transcribe: 40,
        voice_minutes: 30,
        documents_to_read: 30,
        document_pages_to_read: 30,
        questions: 8,
        ..OvernightCounts::default()
    };
    let base = estimate_seconds(&counts, &DEFAULT_SPEED);
    // About 5 h 35 min of work at the 4-thread CI speed x1.5 (run 47138566894).
    assert!((base - 20_083.2).abs() < 5.0, "{base}");
    let range = estimate(&counts, &DEFAULT_SPEED);
    // "about 6 to 8½ hours", rounded outward to 15 minutes: one night.
    assert_eq!(range.low_s, 6.0 * 3600.0);
    assert_eq!(range.high_s, 8.5 * 3600.0);
    assert!(!longer_than_a_night(&range));

    // Stage by stage, as the table in section 8 says.
    let stage = |w: WorkLeft| work_seconds(&w, &DEFAULT_SPEED) / 60.0;
    let q = stage(WorkLeft {
        questions: 8.0,
        question_instructions: true,
        ..WorkLeft::default()
    });
    assert!((q - 34.5).abs() < 0.5, "{q}");
    let m = stage(WorkLeft {
        batches: 84.0,
        month_instructions: true,
        ..WorkLeft::default()
    });
    assert!((m - 292.2).abs() < 0.5, "{m}");
    let v = stage(WorkLeft {
        voice_minutes: 30.0,
        speech_load: true,
        ..WorkLeft::default()
    });
    assert!((v - 5.68).abs() < 0.05, "{v}");
}

#[test]
fn estimate_skips_what_does_not_apply_and_rounds_outward() {
    let none = OvernightCounts::default();
    assert_eq!(estimate_seconds(&none, &DEFAULT_SPEED), 0.0);
    // Voice notes only: no assistant load.
    let voice = OvernightCounts {
        voice_minutes: 3,
        ..OvernightCounts::default()
    };
    let base = estimate_seconds(&voice, &DEFAULT_SPEED);
    assert!(
        (base - (DEFAULT_SPEED.speech_load_s + 3.0 * DEFAULT_SPEED.s_per_audio_minute)).abs()
            < 1e-9
    );
    let r = estimate(&voice, &DEFAULT_SPEED);
    assert_eq!((r.low_s, r.high_s), (0.0, 300.0));
    // Under an hour: 5-minute steps.
    let r = round_range(1_000.0, 2_000.0);
    assert_eq!((r.low_s, r.high_s), (900.0, 2_100.0));
    let t = time_left(10.0);
    assert_eq!((t.low_s, t.high_s), (60.0, 60.0));
}

// ------------------------------------------------------------------ batches

#[test]
fn months_are_newest_first_with_compact_day_grouped_lines() {
    let months = plan(&small_case());
    let order: Vec<&str> = months.iter().map(|m| m.month.as_str()).collect();
    assert_eq!(order, ["2024-04", "2024-03"]);
    let march = &months[1];
    assert_eq!(march.message_count, 3);
    assert_eq!(march.batches.len(), 1);
    let items = render_items(&march.batches[0]);
    assert_eq!(
        items,
        "2024-03-14\n[S1] 18:02 You: Can we swap this weekend?\n\
         [S2] 18:30 Alex: No. You'll do what I say or you won't see the kids."
    );
    // The thumbs-up has no words and is left out of the AI pass (still counted).
    let april = &months[0];
    assert_eq!(april.voice_notes, 1);
    let lines = render_items(&april.batches[0]);
    assert!(
        lines.contains("[S2] 09:00 You: Hi Alex, it's me. Please bring the (blue) backpack. (voice note transcript)"),
        "{lines}"
    );
    // Same messages, same fingerprint; a new message changes it.
    assert_eq!(plan(&small_case())[1].fingerprint, march.fingerprint);
    let mut more = small_case();
    more.push(msg("M5", true, at(2024, 3, 20, 8, 0), "Okay."));
    assert_ne!(plan(&more)[1].fingerprint, march.fingerprint);
}

#[test]
fn a_big_month_is_split_at_about_2000_tokens() {
    let mut messages = Vec::new();
    for i in 0..400u32 {
        messages.push(msg(
            &format!("B{i}"),
            i % 2 == 0,
            at(2024, 5, 1 + i / 20, 8 + (i % 12), i % 60),
            "Pickup moved to 5:30 at the school gate because Sam has practice.",
        ));
    }
    let months = plan(&messages);
    let batches = &months[0].batches;
    assert!(batches.len() > 1);
    for b in batches {
        assert!(b.tokens <= 2_000, "{}", b.tokens);
        assert_eq!(b.of as usize, batches.len());
        assert_eq!(b.items[0].label, "S1");
        assert!(render_items(b).starts_with("2024-05-"));
    }
    let total: usize = batches.iter().map(|b| b.items.len()).sum();
    assert_eq!(total, 400);
    assert_eq!(batch_count(&months), batches.len() as u64);
}

// ------------------------------------------------------------------ checks

fn march_batch() -> Batch {
    plan(&small_case())[1].batches[0].clone()
}

fn kitchen_talk(alex_confirmed: bool, shown: Option<DateTime<Utc>>) -> RecordingText {
    RecordingText {
        id: "rec-1".into(),
        shown_utc: shown,
        title: "Kitchen talk".into(),
        separation_sha256: Some("ab".repeat(32)),
        turns: vec![
            RecordingTurnText {
                voice: 1,
                who: Some("You".into()),
                may_flag: true,
                offset_ms: 2_000,
                end_ms: 5_000,
                text: "Can you bring them back by six on Sunday?".into(),
            },
            RecordingTurnText {
                voice: 2,
                who: alex_confirmed.then(|| "Alex Example".into()),
                may_flag: alex_confirmed,
                offset_ms: 724_000,
                end_ms: 731_000,
                text: "You won't see the kids if you keep asking.".into(),
            },
        ],
    }
}

fn plan_with(recordings: &[RecordingText]) -> Vec<MonthPlan> {
    let names = names();
    plan_months(CaseText {
        messages: &[],
        names: &names,
        documents: &[],
        recordings,
        tz: Chicago,
    })
}

/// docs/RECORDINGS.md section 5.2: recording turns are month lines; a FLAG may cite one only
/// when its voice is confirmed as her or a person; the fingerprint follows her decisions.
#[test]
fn recording_turns_in_the_month_pass() {
    let start = at(2024, 3, 14, 18, 2);
    let months = plan_with(&[kitchen_talk(true, Some(start))]);
    assert_eq!(months.len(), 1);
    let b = &months[0].batches[0];
    assert_eq!(b.items.len(), 2);
    assert_eq!(b.items[1].kind, ItemKind::Recording);
    assert_eq!(b.items[1].item_id, "rec-1@724000-731000");
    assert_eq!(
        b.items[1].line,
        "[S2] 18:14 (recorded conversation, Kitchen talk 12:04) Alex Example: You won't see the kids if you keep asking."
    );
    let ok = r#"FLAG: Threats | [S2] | Alex | 2024-03-14 | "you won't see the kids""#;
    let r = check_batch(ok, b);
    assert_eq!(r.flags.len(), 1, "{r:?}");
    assert_eq!(r.flags[0].item_id, "rec-1@724000-731000");
    assert!(r.safety == case_assistant::safety::danger_cue(&b.items[1].text));

    // Unconfirmed: NOTE only.
    let unconfirmed = plan_with(&[kitchen_talk(false, Some(start))]);
    let ub = &unconfirmed[0].batches[0];
    assert_eq!(ub.items[1].who, "Voice 2 (not confirmed)");
    let flag =
        r#"FLAG: Threats | [S2] | Voice 2 (not confirmed) | 2024-03-14 | "you won't see the kids""#;
    assert!(check_batch(flag, ub).flags.is_empty());
    let note = r#"NOTE: Voice 2 (not confirmed) said "you won't see the kids" [S2]."#;
    assert_eq!(check_batch(note, ub).notes.len(), 1);
    // Who said a recorded quote is checked on every NOTE (RECORDINGS.md 5.2): an unconfirmed
    // voice is never named, and her own turn is never put in Alex's mouth.
    for bad in [
        r#"NOTE: Alex Example said "you won't see the kids" [S2]."#,
        r#"NOTE: Alex threatened that she would not see the kids [S2]."#,
        r#"NOTE: The other parent yelled "you won't see the kids" [S2]."#,
        r#"NOTE: You said "you won't see the kids" [S2]."#,
    ] {
        let r = check_batch(bad, ub);
        assert!(r.notes.is_empty(), "kept {bad}");
        assert_eq!(r.notes_dropped, 1, "{bad}");
    }
    for bad in [
        r#"NOTE: Alex yelled "Can you bring them back by six on Sunday" [S1]."#,
        r#"NOTE: "Can you bring them back by six on Sunday," said Alex [S1]."#,
    ] {
        assert!(check_batch(bad, b).notes.is_empty(), "kept {bad}");
    }
    // Right speakers are kept.
    for good in [
        r#"NOTE: You asked "Can you bring them back by six on Sunday" [S1] and Alex replied "you won't see the kids" [S2]."#,
        r#"NOTE: Alex threatened that she would not see the kids [S2]."#,
    ] {
        assert_eq!(check_batch(good, b).notes.len(), 1, "dropped {good}");
    }
    // Her decision changes the fingerprint (the month is read again).
    assert_ne!(unconfirmed[0].fingerprint, months[0].fingerprint);
    // No recorded time: left out of every month.
    assert!(plan_with(&[kitchen_talk(true, None)]).is_empty());
}

#[test]
fn a_flag_must_match_quote_sender_and_date_word_for_word() {
    let b = march_batch();
    let ok = r#"FLAG: Threats | [S2] | Alex | 2024-03-14 | "you won't see the kids""#;
    let r = check_batch(ok, &b);
    assert_eq!(r.flags.len(), 1, "{r:?}");
    assert_eq!(r.flags[0].category, PatternCategoryId::Threats);
    assert_eq!(r.flags[0].item_id, "M2");
    assert_eq!(r.flags[0].quote, "you won't see the kids");
    assert!(!r.flags[0].from_me);

    for bad in [
        // Not word for word.
        r#"FLAG: Threats | [S2] | Alex | 2024-03-14 | "you will never see the kids""#,
        // Wrong sender.
        r#"FLAG: Threats | [S2] | You | 2024-03-14 | "you won't see the kids""#,
        // Wrong date.
        r#"FLAG: Threats | [S2] | Alex | 2024-03-15 | "you won't see the kids""#,
        // A label not in the batch.
        r#"FLAG: Threats | [S9] | Alex | 2024-03-14 | "you won't see the kids""#,
        // Not a category.
        r#"FLAG: Rudeness | [S2] | Alex | 2024-03-14 | "you won't see the kids""#,
        // One word is not a quote.
        r#"FLAG: Threats | [S2] | Alex | 2024-03-14 | "kids""#,
        // Two labels.
        r#"FLAG: Threats | [S1, S2] | Alex | 2024-03-14 | "you won't see the kids""#,
    ] {
        let r = check_batch(bad, &b);
        assert!(r.flags.is_empty(), "kept {bad}");
        assert_eq!(r.flags_dropped, 1, "{bad}");
    }
    // Her own message, full name or "You"; curly quotes and case ignored, exact span kept.
    let mine = "- FLAG: Controlling | [S1] | You | 2024-03-14 | “CAN WE SWAP this weekend”";
    let r = check_batch(mine, &b);
    assert_eq!(r.flags.len(), 1);
    assert_eq!(r.flags[0].quote, "Can we swap this weekend");
    assert!(r.flags[0].from_me);
    let full = r#"FLAG: Threats | S2 | Alex Example | 2024-03-14 | "do what I say""#;
    assert_eq!(check_batch(full, &b).flags.len(), 1);
}

#[test]
fn notes_need_real_labels_and_never_label_a_person() {
    let b = march_batch();
    let out = "NOTE: You asked to swap the weekend and Alex said no. [S1][S2]\n\
               NOTE: Alex is abusive and controlling. [S2]\n\
               NOTE: Alex agreed to the swap. [S7]\n\
               NOTE: There was no exchange this week.\n\
               NOTE: Alex wrote \"you will lose the kids\". [S2]\n\
               NOTE: Nothing to note.";
    let r = check_batch(out, &b);
    assert_eq!(r.notes.len(), 1, "{r:?}");
    assert_eq!(
        r.notes[0].text,
        "You asked to swap the weekend and Alex said no. [S1][S2]"
    );
    assert_eq!(r.notes[0].sources.len(), 2);
    assert_eq!(r.notes[0].sources[1].item_id, "M2");
    assert_eq!(r.notes[0].sources[1].who, "Alex Example");
    assert_eq!(r.notes_dropped, 4);
    assert_eq!(r.left_out(), 4);
}

#[test]
fn a_quote_keeps_her_records_words_even_when_they_are_label_words() {
    let messages = vec![msg(
        "Q1",
        false,
        at(2024, 6, 1, 23, 40),
        "You're a liar and a psycho, everyone knows it.",
    )];
    let b = plan(&messages)[0].batches[0].clone();
    let r = check_batch(
        r#"FLAG: Insults | [S1] | Alex | 2024-06-01 | "You're a liar and a psycho""#,
        &b,
    );
    assert_eq!(r.flags.len(), 1);
    assert_eq!(r.flags[0].quote, "You're a liar and a psycho");
}

#[test]
fn danger_cues_in_the_items_set_safety() {
    let quiet = check_batch("NOTE: Nothing to note.", &march_batch());
    assert!(!quiet.safety);
    let messages = vec![msg("D1", false, at(2024, 6, 2, 10, 0), "He hit me again.")];
    let b = plan(&messages)[0].batches[0].clone();
    assert!(check_batch("", &b).safety);
}

// ------------------------------------------------------------------ metrics

#[test]
fn both_parents_get_the_same_counts() {
    let mut m = Vec::new();
    // Alex: a burst of 5 in 4 minutes at 23:50 (late night), a reply-pressure run of 5.
    for i in 0..5u32 {
        m.push(msg(
            &format!("A{i}"),
            false,
            at(2024, 3, 14, 23, 50 + i),
            "Answer me.",
        ));
    }
    m.push(msg("Y0", true, at(2024, 3, 15, 7, 0), "I was asleep."));
    m.push(msg("A5", false, at(2024, 4, 10, 9, 0), "Fine."));
    // Her: a run of 3 in May, at noon.
    for i in 0..3u32 {
        m.push(msg(
            &format!("Y{}", i + 1),
            true,
            at(2024, 5, 1, 12, i * 20),
            "Are you picking them up?",
        ));
    }
    m.push(msg("A9", false, at(2024, 5, 1, 13, 30), "Yes."));
    let candidates = vec![
        CandidateFact {
            message_guid: "A0".into(),
            category: PatternCategoryId::Controlling,
            state: CandidateState::Kept,
        },
        CandidateFact {
            message_guid: "Y1".into(),
            category: PatternCategoryId::Monitoring,
            state: CandidateState::Pending,
        },
        CandidateFact {
            message_guid: "A1".into(),
            category: PatternCategoryId::Threats,
            state: CandidateState::NotRelevant,
        },
    ];
    let got = metrics(
        &m,
        &names(),
        &candidates,
        Chicago,
        PatternMetricsQuery::default(),
    );
    assert_eq!(got.months, ["2024-03", "2024-04", "2024-05"]);
    let keys: Vec<&str> = got.people.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["me", "+15550100"]);
    assert_eq!(got.people[1].name, "Alex Example");
    assert_eq!(got.rows.len(), 6);
    let row = |p: &str, month: &str| {
        got.rows
            .iter()
            .find(|r| r.person == p && r.month == month)
            .expect("row")
    };
    let alex_march = row("+15550100", "2024-03");
    assert_eq!(alex_march.messages, 5);
    assert_eq!(alex_march.bursts, 1);
    assert_eq!(alex_march.late_night, 5);
    assert_eq!(alex_march.pressure_runs, 1);
    assert_eq!(alex_march.longest_run, 5);
    assert_eq!(alex_march.kept[&PatternCategoryId::Controlling], 1);
    assert_eq!(alex_march.candidates[&PatternCategoryId::Threats], 0);
    assert_eq!(alex_march.kept.len(), 9);
    let me_may = row("me", "2024-05");
    assert_eq!(me_may.pressure_runs, 1);
    assert_eq!(me_may.longest_run, 3);
    assert_eq!(me_may.late_night, 0);
    assert_eq!(me_may.candidates[&PatternCategoryId::Monitoring], 1);
    // A month she sent nothing is there with zeros.
    assert_eq!(row("me", "2024-04").messages, 0);
    assert_eq!(row("me", "2024-03").longest_run, 1);
    let totals: Vec<u64> = got.totals.iter().map(|t| t.messages).collect();
    assert_eq!(totals, [4, 7]);
    assert!(got.totals.iter().all(|t| t.month == "all"));

    // Late night can be changed (8 PM to 11 PM: none of Alex's March messages).
    let q = PatternMetricsQuery {
        late_start_hour: 20,
        late_end_hour: 23,
        ..PatternMetricsQuery::default()
    };
    let got = metrics(&m, &names(), &[], Chicago, q);
    assert_eq!(got.totals[1].late_night, 0);
}

#[test]
fn metrics_for_ten_thousand_messages_are_fast() {
    let mut m = Vec::new();
    for i in 0..10_000u32 {
        m.push(msg(
            &format!("P{i}"),
            i % 3 == 0,
            at(2023, 1 + (i / 1000) % 12, 1 + (i % 28), i % 24, i % 60),
            "See you at pickup.",
        ));
    }
    m.sort_by_key(|x| x.sent_utc);
    let started = std::time::Instant::now();
    let got = metrics(&m, &names(), &[], Chicago, PatternMetricsQuery::default());
    assert!(started.elapsed().as_secs_f64() < 2.0);
    assert_eq!(got.totals.iter().map(|t| t.messages).sum::<u64>(), 10_000);

    // The plan (`overnight_plan`) builds every batch: well under a second (section 6.2).
    let started = std::time::Instant::now();
    let months = plan(&m);
    assert!(started.elapsed().as_secs_f64() < 1.0);
    assert_eq!(months.iter().map(|p| p.message_count).sum::<u64>(), 10_000);
    assert!(batch_count(&months) >= 12);
}

// ------------------------------------------------------------------ review and copy

fn review() -> MorningReview {
    assemble(review_input())
}

fn review_input() -> AssembleInput {
    let b = march_batch();
    let r = check_batch(
        "NOTE: You asked to swap the weekend. [S1]\n\
         FLAG: Threats | [S2] | Alex | 2024-03-14 | \"you won't see the kids\"",
        &b,
    );
    let candidate = PatternCandidate {
        id: "M2|Threats".into(),
        category: PatternCategoryId::Threats,
        message_guid: "M2".into(),
        quote: r.flags[0].quote.clone(),
        sent_utc: at(2024, 3, 14, 18, 30),
        month: "2024-03".into(),
        sender_name: "Alex Example".into(),
        from_me: false,
        chat_name: Some("Alex Example".into()),
        state: CandidateState::Pending,
        decided_utc: None,
        from_transcript: false,
    };
    AssembleInput {
        case_safety: false,
        safety_only_in_recordings: false,
        run_id: "run-1".into(),
        finished_utc: at(2024, 6, 1, 6, 10),
        model_name: "Standard (Gemma 4 E4B)".into(),
        speech_model_name: None,
        answers: Vec::new(),
        months: vec![
            MonthInput {
                month: "2024-03".into(),
                messages: 9_812,
                voice_notes: 0,
                notes: r.notes,
                safety: false,
                read: true,
            },
            MonthInput {
                month: "2024-04".into(),
                messages: 3,
                voice_notes: 1,
                notes: Vec::new(),
                safety: false,
                read: false,
            },
        ],
        candidates: vec![candidate],
        voice_notes: ReviewVoiceNotes {
            transcribed: 0,
            minutes: 0,
            items: Vec::new(),
            notice: vault_core::TRANSCRIPT_NOTICE.into(),
        },
        checks: Vec::new(),
        left_out: 7,
        recordings: ReviewRecordings::default(),
        stopped_early: true,
    }
}

#[test]
fn the_review_summary_is_made_from_counts() {
    let r = review();
    assert_eq!(
        r.summary.headline,
        "Overnight the app read 9,812 messages from 1 month."
    );
    assert_eq!(r.summary.found[0], "1 message is worth a look in Patterns.");
    assert_eq!(r.summary.look_first[0].section, ReviewSection::Patterns);
    assert_eq!(r.months.len(), 1);
    assert_eq!(r.months[0].label, "March 2024");
    assert_eq!(r.months[0].candidates, 1);
    assert_eq!(r.patterns.categories.len(), 9);
    assert_eq!(r.patterns.pending, 1);
    assert_eq!(
        r.left_out_note.as_deref(),
        Some("Lines the app could not check were left out: 7.")
    );
    assert_eq!(
        r.partial.as_deref(),
        Some("Read so far: March 2024. Press Continue tonight to read the older months.")
    );
    assert!(!r.safety);
    assert_eq!(count(1_234_567), "1,234,567");
}

/// Her recordings are in the summary, and "Who is speaking?" comes first after safety.
#[test]
fn the_summary_names_recordings_and_who_is_speaking() {
    let rec = |id: &str| RecordingRef {
        id: id.into(),
        title: "Phone call".into(),
        shown_utc: None,
        duration_ms: Some(60_000),
    };
    let mut input = review_input();
    input.recordings = ReviewRecordings {
        listened: 2,
        awaiting_names: vec![rec("r1")],
        ..ReviewRecordings::default()
    };
    let r = assemble(input.clone());
    assert_eq!(
        r.summary.headline,
        "Overnight the app read 9,812 messages from 1 month and listened to 2 recordings."
    );
    assert!(
        r.summary
            .found
            .iter()
            .any(|f| f == "2 recordings turned into text, with the voices told apart.")
    );
    assert_eq!(
        r.summary.look_first[0].label,
        "Who is speaking? 1 recording needs you"
    );
    assert_eq!(r.summary.look_first[0].section, ReviewSection::Recordings);

    // A danger cue only in a recording points at the recordings, in words that fit.
    input.case_safety = true;
    input.safety_only_in_recordings = true;
    let r = assemble(input.clone());
    assert_eq!(
        r.summary.look_first[0].label,
        "Some of your records mention harm or danger. Help is listed at the top."
    );
    assert_eq!(r.summary.look_first[0].section, ReviewSection::Recordings);
    input.safety_only_in_recordings = false;
    assert_eq!(
        assemble(input).summary.look_first[0].section,
        ReviewSection::Patterns
    );
}

#[test]
fn save_a_copy_never_overwrites() {
    let dir = tempfile::tempdir().expect("tmp");
    let bytes = docx::review_docx(&review(), "2024-06-01", Chicago).expect("docx");
    assert!(bytes.starts_with(b"PK"));
    let stem = docx::file_stem("2024-06-01");
    let a = docx::write_new(dir.path(), &stem, &bytes).expect("first");
    let b = docx::write_new(dir.path(), &stem, &bytes).expect("second");
    assert!(a.ends_with("Morning review (AI draft) 2024-06-01.docx"));
    assert!(b.ends_with("Morning review (AI draft) 2024-06-01 (2).docx"));
}

#[test]
fn categories_and_tags_are_complete() {
    assert_eq!(PATTERN_CATEGORIES.len(), 9);
    for (c, id) in PATTERN_CATEGORIES.iter().zip(PatternCategoryId::ALL) {
        assert_eq!(c.id, id);
        assert_eq!(PatternCategoryId::parse(id.as_str()), Some(id));
        assert!(
            vault_core::TAG_PRESETS.contains(&c.tag) || PATTERN_TAGS.contains(&c.tag),
            "{}",
            c.tag
        );
    }
    for t in PATTERN_TAGS {
        assert!(!vault_core::TAG_PRESETS.contains(&t));
    }
    assert_eq!(
        PatternCategoryId::parse("children kept away"),
        Some(PatternCategoryId::ChildrenKeptAway)
    );
    // The month prompt names exactly these ids, and has its items slot last.
    for id in PatternCategoryId::ALL {
        assert!(MONTH_PROMPT.contains(&format!("{}: ", id.as_str())));
    }
    assert!(MONTH_PROMPT.ends_with("{ITEMS}"));
    assert!(speed_prompt().contains("[S18]"));
}

#[test]
fn a_note_cut_off_before_its_labels_is_dropped() {
    let b = march_batch();
    let out = "NOTE: You asked to swap the weekend. [S1].\n\
               NOTE: Alex said no and wrote about the kids. [S2] [";
    let r = check_batch(out, &b);
    assert_eq!(r.notes.len(), 1, "{r:?}");
    assert_eq!(r.notes[0].text, "You asked to swap the weekend. [S1].");
    assert_eq!(r.notes_dropped, 1);
}

#[test]
fn notices_the_messaging_app_wrote_are_neither_read_nor_counted() {
    let mut m = small_case();
    m.insert(
        0,
        ReviewMessage {
            guid: "SYS".into(),
            chat_guid: Some("chat-alex".into()),
            sender: Some("whatsapp:system".into()),
            from_me: false,
            sent_utc: at(2024, 3, 1, 9, 0),
            text: Some("Messages and calls are end-to-end encrypted.".into()),
            transcripts: Vec::new(),
        },
    );
    let months = plan(&m);
    assert!(
        months
            .iter()
            .flat_map(|mo| &mo.batches)
            .flat_map(|b| &b.items)
            .all(|i| i.item_id != "SYS")
    );
    let got = metrics(&m, &names(), &[], Chicago, PatternMetricsQuery::default());
    assert!(got.people.iter().all(|p| p.key != "whatsapp:system"));
    assert!(got.totals.iter().all(|t| t.person != "whatsapp:system"));
}

#[test]
fn notes_with_any_form_of_a_label_word_are_dropped() {
    let b = march_batch();
    for bad in [
        "NOTE: Alex abused and harassed you about the weekend. [S2]",
        "NOTE: Alex was aggressive and dangerous. [S2]",
        "NOTE: Alex is a deadbeat who is alienating the children. [S2]",
    ] {
        let r = check_batch(bad, &b);
        assert!(r.notes.is_empty(), "{bad}");
        assert_eq!(r.notes_dropped, 1, "{bad}");
    }
    let ok = check_batch("NOTE: Alex said no to the weekend swap. [S2]", &b);
    assert_eq!(ok.notes.len(), 1);
}

/// docs/RECORDINGS.md section 5.2: recordings are transcribed at the audio speed and their
/// voices told apart at `s_per_separate_minute`.
#[test]
fn recordings_add_listening_and_telling_voices_apart() {
    let c = OvernightCounts {
        voice_minutes: 10,
        recordings: 6,
        recordings_to_listen: 6,
        recording_minutes: 130,
        separate_minutes: 130,
        ..OvernightCounts::default()
    };
    let s = &DEFAULT_SPEED;
    let want = s.speech_load_s + 140.0 * s.s_per_audio_minute + 130.0 * s.s_per_separate_minute;
    assert!((estimate_seconds(&c, s) - want).abs() < 1e-6);
    // Without the speaker files nothing is separated.
    let no_speakers = OvernightCounts {
        separate_minutes: 0,
        ..c
    };
    let want = s.speech_load_s + 140.0 * s.s_per_audio_minute;
    assert!((estimate_seconds(&no_speakers, s) - want).abs() < 1e-6);
    // Only separation left (transcripts already there): the models still load.
    let separate_only = OvernightCounts {
        separate_minutes: 20,
        ..OvernightCounts::default()
    };
    let want = s.speech_load_s + 20.0 * s.s_per_separate_minute;
    assert!((estimate_seconds(&separate_only, s) - want).abs() < 1e-6);
    // A profile saved before recordings reads the default.
    let mut json = serde_json::to_value(s).expect("json");
    json.as_object_mut()
        .expect("object")
        .remove("s_per_separate_minute");
    let old: SpeedProfile = serde_json::from_value(json).expect("old profile");
    assert_eq!(old.s_per_separate_minute, s.s_per_separate_minute);
}

#[test]
fn a_speed_check_range_allows_for_hours_of_sustained_load() {
    let c = OvernightCounts {
        questions: 8,
        batches: 80,
        messages: 10_000,
        months: 20,
        ..OvernightCounts::default()
    };
    let measured = SpeedProfile {
        source: SpeedSource::SpeedTest,
        ..DEFAULT_SPEED
    };
    let base = estimate_seconds(&c, &measured);
    let r = estimate(&c, &measured);
    // Never a best case: the low end is above base x 1.1 x the sustained-load stretch.
    assert!(r.low_s >= base * 1.25 * 1.1 - 900.0, "{r:?} {base}");
    assert!(r.high_s >= base * 1.25 * 1.5, "{r:?} {base}");
    let defaults = estimate(&c, &DEFAULT_SPEED);
    assert!(defaults.high_s < r.high_s);
}
