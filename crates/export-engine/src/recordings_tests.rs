//! Recorded conversations in exhibits (docs/RECORDINGS.md section 5.3). Fictional data only.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::America::New_York;
use vault_core::model::Sha256Hex;
use vault_core::{
    LabelledTurn, Recording, RecordingOrigin, RecordingTurns, SpeakerChoice, SpeakerDecision,
    Transcript, TranscriptSegment,
};

use crate::testkit::{loader, sample_input, sample_request};
use crate::tests::pdf_text_for_tests;
use crate::{
    ExhibitExtras, NEUTRAL_RECORDING_TITLE, RECORDING_EXHIBIT_LINE, RecordingExhibit,
    STALE_SPEAKERS_LINE, exhibit_custody_json, recording_audio_name, recording_time_words,
    recording_view, render_exhibit_pdf,
};

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
        .single()
        .expect("time")
}

fn recording(source: &str, needs_check: bool) -> Recording {
    Recording {
        id: "rec-1".into(),
        sha256: Sha256Hex("ab".repeat(32)),
        file_name: "Kitchen talk.m4a".into(),
        extension: Some("m4a".into()),
        size_bytes: 1_234_567,
        origin: RecordingOrigin::File,
        title: "Kitchen talk".into(),
        recorded_utc: Some(utc(2025, 3, 14, 22, 2)),
        time_source: source.into(),
        time_note: None,
        needs_time_check: needs_check,
        time_set_by_user: None,
        time_confirmed: false,
        time_decided_utc: None,
        duration_ms: Some(2_520_000),
        recently_deleted: false,
        first_record_id: "record-1".into(),
        imported_utc: utc(2025, 3, 20, 12, 0),
    }
}

fn transcript() -> Transcript {
    Transcript {
        text: "Can you bring them back by six? I won't bring them on Saturday.".into(),
        language: Some("en".into()),
        segments: vec![
            TranscriptSegment {
                start_ms: 2_000,
                end_ms: 5_000,
                text: "Can you bring them back by six?".into(),
            },
            TranscriptSegment {
                start_ms: 724_000,
                end_ms: 731_000,
                text: "I won't bring them on Saturday.".into(),
            },
        ],
        engine: "sherpa-onnx 2.0.3".into(),
        model_id: "parakeet-v3-int8".into(),
        duration_ms: 2_520_000,
        created_utc: utc(2025, 3, 20, 12, 5),
        incomplete: false,
    }
}

fn decision(voice: u32, choice: SpeakerChoice, via_suggestion: bool) -> SpeakerDecision {
    SpeakerDecision {
        voice,
        choice,
        via_suggestion,
        decided_utc: utc(2025, 3, 20, 15, 0),
    }
}

fn turns(stale: bool) -> RecordingTurns {
    let t = transcript();
    let lt = |i: usize, voice: u32, d: Option<SpeakerDecision>| LabelledTurn {
        start_ms: t.segments[i].start_ms,
        end_ms: t.segments[i].end_ms,
        voice: if stale { 0 } else { voice },
        text: t.segments[i].text.clone(),
        decision: if stale { None } else { d },
    };
    RecordingTurns {
        recording: recording("Mp4Header", false),
        turns: vec![
            lt(0, 1, Some(decision(1, SpeakerChoice::Me, false))),
            lt(
                1,
                2,
                Some(decision(
                    2,
                    SpeakerChoice::Person {
                        handle_key: "h-alex".into(),
                    },
                    true,
                )),
            ),
        ],
        transcript: t,
        separated: !stale,
        stale,
        separation_sha256: (!stale).then(|| Sha256Hex("cd".repeat(32))),
    }
}

fn exhibit(rec: Recording, rt: Option<RecordingTurns>) -> RecordingExhibit {
    RecordingExhibit {
        recording: rec,
        turns: rt,
        person_names: BTreeMap::from([("h-alex".to_string(), "Alex Example".to_string())]),
        typed_people: BTreeMap::new(),
        source_words: "File added: Kitchen talk.m4a".into(),
        source_record_id: "record-1".into(),
        source_paths: vec!["/Users/example/Kitchen talk.m4a".into()],
        audio_file_in_exhibit: Some("recordings/R-1 Kitchen talk.m4a".into()),
        separation_ids: None,
        print_title: true,
    }
}

#[test]
fn every_time_says_where_it_came_from() {
    let unchecked = recording("FileModified", true);
    let words = recording_time_words(&unchecked, New_York);
    assert!(
        words.contains("Time from the file's date on this computer"),
        "{words}"
    );
    assert!(words.contains("Not checked"), "{words}");
    assert!(
        words.contains("March 14, 2025, 6:02 PM EDT (22:02 UTC)"),
        "{words}"
    );

    let mut corrected = unchecked.clone();
    corrected.time_set_by_user = Some(utc(2025, 3, 13, 23, 30));
    corrected.time_decided_utc = Some(utc(2025, 3, 21, 14, 0));
    let words = recording_time_words(&corrected, New_York);
    assert!(
        words.contains("Time set by the case owner on March 21, 2025"),
        "{words}"
    );
    assert!(
        words.contains("the file said March 14, 2025, 6:02 PM EDT"),
        "{words}"
    );
    assert!(!words.contains("Not checked"));

    let mut confirmed = unchecked;
    confirmed.time_confirmed = true;
    confirmed.time_decided_utc = Some(utc(2025, 3, 21, 14, 0));
    let words = recording_time_words(&confirmed, New_York);
    assert!(
        words.contains("confirmed by the case owner on March 21, 2025"),
        "{words}"
    );

    let mut disagree = recording("Mp4Header", true);
    disagree.time_note = Some("The file name says 2025-03-12 09:40 (case time)".into());
    let words = recording_time_words(&disagree, New_York);
    assert!(
        words.contains("Time from the recording file. Not checked"),
        "{words}"
    );
    assert!(
        words.contains("The file name says 2025-03-12 09:40 (case time)."),
        "{words}"
    );

    let fine = recording("VoiceMemosDb", false);
    assert_eq!(
        recording_time_words(&fine, New_York),
        "Recorded: March 14, 2025, 6:02 PM EDT (22:02 UTC). Time from Voice Memos."
    );
}

#[test]
fn a_renamed_typed_person_shows_the_name_she_confirmed() {
    let mut ex = exhibit(recording("Mp4Header", false), Some(turns(false)));
    // "h-alex" stands in for a person she typed: "Alex Exmaple" before the decision on
    // March 20, 2025, fixed to "Alex Example" on December 3, 2026.
    ex.typed_people = BTreeMap::from([(
        "h-alex".to_string(),
        vec![
            vault_core::NameSince {
                name: "Alex Exmaple".into(),
                from_utc: utc(2025, 3, 1, 12, 0),
            },
            vault_core::NameSince {
                name: "Alex Example".into(),
                from_utc: utc(2026, 12, 3, 18, 0),
            },
        ],
    )]);
    let v = recording_view(&ex, 1, New_York);
    assert_eq!(
        v.speaker_key[1],
        "Voice 2: Alex Example (suggested by voice matching, confirmed by the case owner on \
         March 20, 2025 as Alex Exmaple; name corrected on December 3, 2026)"
    );
    let c = crate::recording_custody_json(&ex);
    let voice2 = &c["speakers"]["voices"][1];
    assert_eq!(voice2["name_typed_by_case_owner"], true);
    assert_eq!(voice2["name_history"][0]["name"], "Alex Exmaple");
    assert_eq!(voice2["name_history"][1]["name"], "Alex Example");
    assert!(c["speakers"]["voices"][0]["name_history"].is_null());

    // Renamed before the decision: the name she confirmed is the current one, printed once.
    if let Some(h) = ex.typed_people.get_mut("h-alex") {
        h[1].from_utc = utc(2025, 3, 2, 12, 0);
    }
    let v = recording_view(&ex, 1, New_York);
    assert_eq!(
        v.speaker_key[1],
        "Voice 2: Alex Example (suggested by voice matching, confirmed by the case owner on March 20, 2025)"
    );
    // A message handle is never marked as typed, whatever its key looks like.
    let plain = exhibit(recording("Mp4Header", false), Some(turns(false)));
    let c = crate::recording_custody_json(&plain);
    assert_eq!(
        c["speakers"]["voices"][1]["name_typed_by_case_owner"],
        false
    );
}

#[test]
fn speaker_key_and_turns() {
    let v = recording_view(
        &exhibit(recording("Mp4Header", false), Some(turns(false))),
        1,
        New_York,
    );
    assert_eq!(v.reference, "R-1");
    assert_eq!(
        v.speaker_key,
        [
            "Voice 1: Case owner (confirmed by the case owner on March 20, 2025)",
            "Voice 2: Alex Example (suggested by voice matching, confirmed by the case owner on March 20, 2025)",
        ]
    );
    assert_eq!(v.lines[1].at, "12:04");
    assert_eq!(v.lines[1].who, "Alex Example");
    assert_eq!(v.heading, RECORDING_EXHIBIT_LINE);
    assert!(v.stale_line.is_none());
    // A stale separation: no names anywhere.
    let stale = recording_view(
        &exhibit(recording("Mp4Header", false), Some(turns(true))),
        1,
        New_York,
    );
    assert!(stale.speaker_key.is_empty());
    assert!(stale.lines.iter().all(|l| l.who.is_empty()));
    assert_eq!(stale.stale_line.as_deref(), Some(STALE_SPEAKERS_LINE));
}

#[test]
fn audio_names_never_clash() {
    let mut taken = HashSet::new();
    assert_eq!(
        recording_audio_name(1, "Kitchen talk.m4a", true, &mut taken),
        "recordings/R-1 Kitchen talk.m4a"
    );
    assert_eq!(
        recording_audio_name(1, "Kitchen talk.m4a", true, &mut taken),
        "recordings/R-1 Kitchen talk (2).m4a"
    );
    assert_eq!(
        recording_audio_name(2, "a/b:c.wav", true, &mut taken),
        "recordings/R-2 a_b_c.wav"
    );
    // Titles not printed (the default): the reference and the extension only.
    assert_eq!(
        recording_audio_name(3, "Main Street 14.m4a", false, &mut taken),
        "recordings/R-3.m4a"
    );
    assert_eq!(
        recording_audio_name(3, "Main Street 14.m4a", false, &mut taken),
        "recordings/R-3 (2).m4a"
    );
}

/// A Voice Memos title can be the place it was recorded: unless she chooses to print titles,
/// the PDF, the chronology and the source line never show it; the custody record keeps it.
#[test]
fn titles_are_not_printed_unless_she_asks() {
    let mut rec = recording("Mp4Header", false);
    rec.title = "14 Main Street".into();
    let mut ex = exhibit(rec, Some(turns(false)));
    ex.print_title = false;
    let view = recording_view(&ex, 3, New_York);
    assert_eq!(view.title, NEUTRAL_RECORDING_TITLE);
    let (what, _) = crate::recording_chronology_text(&ex, New_York);
    assert!(what.starts_with("Recorded conversation, "), "{what}");
    assert!(!what.contains("Main Street"), "{what}");
    assert_eq!(
        crate::recording_source_words(&ex.recording, None, false),
        "A file added to the case"
    );
    let custody = crate::recording_custody_json(&ex).to_string();
    assert!(custody.contains("14 Main Street"));
    ex.print_title = true;
    assert_eq!(recording_view(&ex, 3, New_York).title, "14 Main Street");
}

#[test]
fn the_pdf_and_custody_carry_recordings() {
    let (input, blobs) = sample_input();
    let req = sample_request();
    let mut unchecked = recording("FileModified", true);
    unchecked.id = "rec-2".into();
    let extras = ExhibitExtras {
        recordings: vec![
            exhibit(recording("Mp4Header", false), Some(turns(false))),
            exhibit(unchecked, Some(turns(true))),
        ],
        ..ExhibitExtras::default()
    };
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs)).expect("renders");
    let text = pdf_text_for_tests(&pdf.bytes);
    assert!(text.contains("Recorded conversations"), "{text}");
    assert!(text.contains("suggested by voice matching"), "{text}");
    assert!(text.contains("Not checked"), "{text}");
    assert!(text.contains("Speaker labels are not shown"), "{text}");
    let json = exhibit_custody_json(&input, &extras, &req, &pdf).expect("custody");
    assert_eq!(json["format_version"], 4);
    assert_eq!(json["counts"]["recordings"], 2);
    let r = &json["recordings"][0];
    assert_eq!(r["time_source"], "Mp4Header");
    assert_eq!(r["speakers"]["voices"][1]["via_suggestion"], true);
    assert_eq!(r["exhibit_line"], RECORDING_EXHIBIT_LINE);
    assert!(
        json["recordings"][1]["speakers"].is_null(),
        "stale: no speakers"
    );
    let s = json.to_string();
    assert!(!s.contains("centroid") && !s.contains("embedding\":["));
}
