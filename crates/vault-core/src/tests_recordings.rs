//! Schema 6: recorded conversations (docs/RECORDINGS.md section 3). All data is fictional
//! (Alex Example, Jordan Sample).

use std::fs;
use std::io::Read;
use std::path::Path;

use chrono::{TimeZone, Utc};
use rusqlite::Connection;
use secrecy::SecretString;

use crate::testkit::{fast_kdf, sample_extraction};
use crate::*;

const PASS: &str = "correct horse battery";
const ALEX: &str = "+15550100";
pub(crate) const KITCHEN: &[u8] =
    b"ftypM4A fictional kitchen talk between Alex Example and Jordan Sample";
pub(crate) const PICKUP: &[u8] = b"ftypM4A fictional pickup talk, Jordan Sample and Alex Example";

pub(crate) fn pass() -> SecretString {
    SecretString::from(PASS.to_string())
}

/// Drops the schema 6 and 7 tables (for downgrade helpers of earlier upgrade tests).
pub(crate) fn drop_schema_6_tables(conn: &Connection) {
    conn.execute_batch(
        "DROP TABLE IF EXISTS case_people;
         DROP TABLE IF EXISTS voice_prints;
         DROP TABLE IF EXISTS speaker_decisions;
         DROP TABLE IF EXISTS recording_times;
         DROP TABLE IF EXISTS speaker_separations;
         DROP TABLE IF EXISTS recording_sources;
         DROP TABLE IF EXISTS recordings;",
    )
    .expect("drop schema 6 tables");
}

fn vault(root: &Path) -> Vault {
    let mut v =
        Vault::create_with_params(&root.join("case"), "Example v. Sample", &pass(), fast_kdf())
            .expect("create vault");
    v.import_extraction(&sample_extraction(&root.join("work"), "rec-1"))
        .expect("import");
    v
}

pub(crate) fn record(id: &str) -> ExtractionRecord {
    ExtractionRecord {
        id: id.into(),
        tool_name: "evidence-vault".into(),
        tool_version: "test".into(),
        extracted_at_utc: Utc
            .with_ymd_and_hms(2025, 3, 20, 12, 0, 0)
            .single()
            .expect("t"),
        source_kind: SourceKind::RecordingFiles,
        source_path: "C:/Users/Alex Example/Recordings".into(),
        device: None,
        source_files: vec![],
        host: None,
        selection: Some("2 recording files".into()),
        notes: vec![],
    }
}

pub(crate) fn new_recording(dir: &Path, name: &str, bytes: &[u8]) -> NewRecording {
    fs::create_dir_all(dir).expect("dir");
    let path = dir.join(name);
    fs::write(&path, bytes).expect("write");
    NewRecording {
        sha256: hash::sha256_bytes(bytes),
        file_name: name.into(),
        extension: Some("m4a".into()),
        size_bytes: bytes.len() as u64,
        origin: RecordingOrigin::File,
        title: name.trim_end_matches(".m4a").into(),
        recorded_utc: Some(
            Utc.with_ymd_and_hms(2025, 3, 14, 22, 2, 0)
                .single()
                .expect("t"),
        ),
        time_source: "Mp4Header".into(),
        time_note: None,
        needs_time_check: false,
        duration_ms: Some(42 * 60 * 1000),
        recently_deleted: false,
        source_row_json: None,
        source_path: path.to_string_lossy().into_owned(),
        bytes_path: path,
    }
}

fn with_two(root: &Path) -> (Vault, String, String) {
    let mut v = vault(root);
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
    assert_eq!(s.added.len(), 2);
    (v, s.added[0].clone(), s.added[1].clone())
}

pub(crate) fn transcript(text: &str) -> Transcript {
    Transcript {
        text: text.into(),
        language: Some("en".into()),
        segments: vec![TranscriptSegment {
            start_ms: 0,
            end_ms: 4_000,
            text: text.into(),
        }],
        engine: "sherpa-onnx 2.0.3".into(),
        model_id: "parakeet-v3-int8".into(),
        duration_ms: 4_000,
        created_utc: Utc::now(),
        incomplete: false,
    }
}

pub(crate) fn ids() -> SeparationIds {
    SeparationIds {
        transcript_model_id: "parakeet-v3-int8".into(),
        segmentation_id: "pyannote-segmentation-3.0".into(),
        embedding_id: "3dspeaker-campplus-en-voxceleb-16k".into(),
        engine: "sherpa-onnx 2.0.3".into(),
    }
}

pub(crate) fn separation(centroids: [[f32; 3]; 2]) -> SpeakerSeparation {
    SpeakerSeparation {
        duration_ms: 4_000,
        voices: vec![
            SeparatedVoice {
                voice: 1,
                speech_ms: 2_000,
                centroid: centroids[0].to_vec(),
                clips: vec![(0, 2_000)],
            },
            SeparatedVoice {
                voice: 2,
                speech_ms: 2_000,
                centroid: centroids[1].to_vec(),
                clips: vec![(2_000, 4_000)],
            },
        ],
        spans: vec![
            VoiceSpan {
                start_ms: 0,
                end_ms: 2_000,
                voice: 1,
            },
            VoiceSpan {
                start_ms: 2_000,
                end_ms: 4_000,
                voice: 2,
            },
        ],
        turns: vec![
            SpeakerTurn {
                start_ms: 0,
                end_ms: 2_000,
                voice: 1,
                text: "Can you take them Friday?".into(),
            },
            SpeakerTurn {
                start_ms: 2_000,
                end_ms: 4_000,
                voice: 2,
                text: "I will bring them at six.".into(),
            },
        ],
        cluster_threshold: 0.5,
        merge_cosine: 0.5,
    }
}

/// Listens to a recording with a fake result: transcript plus a two-voice separation.
pub(crate) fn listen(v: &mut Vault, id: &str, text: &str) {
    let sep = separation([[0.9, 0.1, 0.0], [0.0, 0.2, 0.9]]);
    v.save_listening(id, &transcript(text), Some((&sep, &ids())))
        .expect("save listening");
}

#[test]
fn import_twice_adds_a_source_not_a_duplicate() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = with_two(root.path());
    let again = v
        .import_recordings(
            &record("rec-files-2"),
            &[new_recording(
                &root.path().join("copy"),
                "Kitchen talk.m4a",
                KITCHEN,
            )],
        )
        .expect("again");
    assert!(again.added.is_empty());
    assert_eq!(again.already_present, 1);
    assert_eq!(again.already_present_ids, vec![kitchen.clone()]);
    assert_eq!(v.recordings().expect("list").len(), 2);
    assert_eq!(v.recording_sources(&kitchen).expect("sources").len(), 2);
    let r = v.recording(&kitchen).expect("one");
    assert_eq!(v.read_blob(&r.sha256).expect("blob"), KITCHEN);
    let log = v.audit_log().expect("audit");
    assert_eq!(
        log.iter()
            .filter(|e| e.action == "recording_imported")
            .count(),
        2
    );
    assert_eq!(
        log.iter()
            .filter(|e| e.action == "recordings_saved")
            .count(),
        2
    );
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.recordings_checked, 2);
    assert_eq!(report.recording_digest_matches, Some(true));
    let o = v.overview().expect("overview");
    assert_eq!((o.recordings, o.recordings_listened), (2, 0));
}

#[test]
fn large_files_are_streamed_into_chunked_blobs() {
    let root = tempfile::tempdir().expect("tempdir");
    let mut v = vault(root.path());
    let path = root.path().join("long recording.wav");
    // 300 MiB of a fictional, varying pattern (over the 256 MiB whole-read limit).
    {
        let mut f = fs::File::create(&path).expect("create");
        let block: Vec<u8> = (0..(1 << 20)).map(|i: u32| (i % 251) as u8).collect();
        for i in 0..300u32 {
            let mut b = block.clone();
            b[0] = (i % 256) as u8;
            std::io::Write::write_all(&mut f, &b).expect("write");
        }
    }
    let (sha, size) = hash::sha256_file(&path).expect("hash");
    assert!(size > WHOLE_READ_MAX_BYTES);
    let item = NewRecording {
        sha256: sha.clone(),
        size_bytes: size,
        extension: Some("wav".into()),
        source_path: path.to_string_lossy().into_owned(),
        bytes_path: path.clone(),
        ..new_recording(&root.path().join("x"), "long recording.wav", b"x")
    };
    let s = v
        .import_recordings(&record("rec-long"), &[item])
        .expect("import");
    assert_eq!(s.added.len(), 1);
    let blob = root
        .path()
        .join("case")
        .join(BLOBS_DIR)
        .join(format!("{sha}.bin"));
    let mut magic = [0u8; 4];
    fs::File::open(&blob)
        .expect("blob")
        .read_exact(&mut magic)
        .expect("magic");
    assert_eq!(&magic, b"EVB2");
    // Read back chunk by chunk: same SHA-256 as the plaintext.
    let mut reader = v.open_blob_reader(&sha).expect("reader");
    let mut h = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf).expect("read");
        if n == 0 {
            break;
        }
        sha2::Digest::update(&mut h, &buf[..n]);
    }
    assert_eq!(hex::encode(sha2::Digest::finalize(h)), sha.0);
    assert!(v.verify().expect("verify").is_ok());

    // A flipped byte fails verify().
    let original = fs::read(&blob).expect("read blob");
    let mut flipped = original.clone();
    flipped[5_000_000] ^= 1;
    fs::write(&blob, &flipped).expect("flip");
    assert_eq!(v.verify().expect("verify").blobs_bad, vec![sha.clone()]);
    // A cut-off tail (at a chunk boundary) fails too.
    let chunk = (1usize << 20) + 16;
    let cut = 11 + chunk * 200;
    fs::write(&blob, &original[..cut]).expect("cut");
    assert_eq!(v.verify().expect("verify").blobs_bad, vec![sha.clone()]);
    fs::write(&blob, &original).expect("restore");
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn time_correction_keeps_the_original_and_is_audited() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = with_two(root.path());
    let as_read = v.recording(&kitchen).expect("r").recorded_utc;
    let hers = Utc
        .with_ymd_and_hms(2025, 3, 12, 13, 40, 0)
        .single()
        .expect("t");
    let r = v.set_recording_time(&kitchen, hers).expect("set");
    assert_eq!(r.shown_utc(), Some(hers));
    assert_eq!(r.recorded_utc, as_read, "the raw time is kept");
    assert!(r.time_decided_utc.is_some());
    let r = v.confirm_recording_time(&kitchen).expect("confirm");
    assert!(r.time_confirmed);
    assert_eq!(r.time_set_by_user, None);
    assert_eq!(r.shown_utc(), as_read);
    let r = v.clear_recording_time(&kitchen).expect("clear");
    assert!(!r.time_confirmed && r.time_set_by_user.is_none());
    // Clearing again writes nothing.
    let before = v.audit_log().expect("audit").len();
    v.clear_recording_time(&kitchen).expect("clear again");
    assert_eq!(v.audit_log().expect("audit").len(), before);
    let log = v.audit_log().expect("audit");
    let sets: Vec<serde_json::Value> = log
        .iter()
        .filter(|e| e.action == "recording_time_set")
        .map(|e| serde_json::from_str(&e.detail_json).expect("json"))
        .collect();
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0]["as_read_source"], "Mp4Header");
    assert_eq!(sets[0]["confirmed_only"], false);
    assert_eq!(sets[1]["confirmed_only"], true);
    assert_eq!(
        log.iter()
            .filter(|e| e.action == "recording_time_cleared")
            .count(),
        1
    );
    assert!(v.verify().expect("verify").is_ok());
}

#[test]
fn recordings_join_the_timeline_and_search_their_transcripts() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, pickup) = with_two(root.path());
    let page = v.timeline(&TimelineQuery::default()).expect("timeline");
    let ids: Vec<&str> = page.items.iter().map(TimelineItem::id).collect();
    assert!(ids.contains(&kitchen.as_str()) && ids.contains(&pickup.as_str()));
    let only = v
        .timeline(&TimelineQuery {
            kinds: vec![ItemKind::Recording],
            ..Default::default()
        })
        .expect("recordings only");
    assert_eq!(only.items.len(), 2);
    listen(
        &mut v,
        &kitchen,
        "I will bring them to the dentist on Friday",
    );
    let hit = v
        .timeline(&TimelineQuery {
            text: Some("dentist".into()),
            ..Default::default()
        })
        .expect("search");
    assert_eq!(
        hit.items.iter().map(TimelineItem::id).collect::<Vec<_>>(),
        vec![kitchen.as_str()]
    );
    assert!(hit.transcript_matches.contains(&kitchen));
    // Tags work on recordings.
    assert!(v.add_tag(&kitchen, "Medical / School").expect("tag"));
    assert_eq!(
        v.tags_for(&kitchen).expect("tags"),
        vec!["Medical / School"]
    );
    // An undated recording comes last.
    v.conn()
        .execute(
            "UPDATE recordings SET recorded_utc = NULL WHERE id = ?1",
            [&pickup],
        )
        .expect("undate (test only)");
    let page = v.timeline(&TimelineQuery::default()).expect("timeline");
    assert_eq!(page.items.last().expect("last").id(), pickup);
    let cursor = v
        .timeline_cursor_for(&kitchen)
        .expect("cursor")
        .expect("some");
    let from = v
        .timeline(&TimelineQuery {
            cursor: Some(cursor),
            limit: 1,
            ..Default::default()
        })
        .expect("page");
    assert_eq!(from.items[0].id(), kitchen);
}

#[test]
fn separation_replace_clears_decisions_and_prints() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, pickup) = with_two(root.path());
    listen(
        &mut v,
        &kitchen,
        "Can you take them Friday? I will bring them at six.",
    );
    assert_eq!(v.overview().expect("o").recordings_awaiting_names, 1);
    v.decide_speaker(&kitchen, 1, Some(SpeakerChoice::Me), false)
        .expect("me");
    let d = v
        .decide_speaker(
            &kitchen,
            2,
            Some(SpeakerChoice::Person {
                handle_key: ALEX.into(),
            }),
            true,
        )
        .expect("alex");
    assert_eq!(d.len(), 2);
    assert!(d[1].via_suggestion);
    assert_eq!(v.overview().expect("o").recordings_awaiting_names, 0);
    let emb = &ids().embedding_id;
    assert_eq!(v.voice_prints(emb, &pickup).expect("prints").len(), 2);
    assert!(
        v.voice_prints(emb, &kitchen).expect("own").is_empty(),
        "never its own"
    );
    // Undo removes the print.
    v.decide_speaker(&kitchen, 1, None, false).expect("undo");
    assert_eq!(v.voice_prints(emb, &pickup).expect("prints").len(), 1);
    assert!(v.verify().expect("verify").is_ok());
    // A new separation clears everything.
    let sha = v
        .transcript_for(&v.recording(&kitchen).expect("r").sha256)
        .expect("t")
        .expect("some")
        .content_sha256();
    v.save_separation(
        &kitchen,
        &separation([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
        &sha,
        &ids(),
    )
    .expect("replace");
    assert!(v.speaker_decisions(&kitchen).expect("d").is_empty());
    assert!(v.voice_prints(emb, &pickup).expect("prints").is_empty());
    assert!(
        v.audit_log()
            .expect("audit")
            .iter()
            .any(|e| e.action == "speaker_decisions_cleared")
    );
    let report = v.verify().expect("verify");
    assert!(report.is_ok(), "{report:?}");
    // A person the case does not hold is refused.
    assert!(
        v.decide_speaker(
            &kitchen,
            1,
            Some(SpeakerChoice::Person {
                handle_key: "+15550199".into()
            }),
            false
        )
        .is_err()
    );
}

#[test]
fn voice_prints_never_reach_the_audit_log() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = with_two(root.path());
    let sep = separation([[0.123_456_7, 0.765_432_1, 0.0], [0.0, 0.2, 0.9]]);
    v.save_listening(&kitchen, &transcript("Hello there."), Some((&sep, &ids())))
        .expect("listen");
    v.decide_speaker(&kitchen, 1, Some(SpeakerChoice::Me), false)
        .expect("me");
    for e in v.audit_log().expect("audit") {
        assert!(!e.detail_json.contains("0.123"), "{}", e.detail_json);
        assert!(!e.detail_json.contains("centroid"), "{}", e.detail_json);
        assert!(!e.detail_json.contains("embedding\""), "{}", e.detail_json);
    }
}

#[test]
fn a_new_transcript_without_separation_removes_the_old_one_in_one_go() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = with_two(root.path());
    listen(&mut v, &kitchen, "First listen.");
    v.decide_speaker(&kitchen, 1, Some(SpeakerChoice::Me), false)
        .expect("me");
    // Listened to again without the speaker files.
    v.save_listening(
        &kitchen,
        &transcript("Second listen, different words."),
        None,
    )
    .expect("relisten");
    assert!(v.separation(&kitchen).expect("sep").is_none());
    assert!(v.speaker_decisions(&kitchen).expect("d").is_empty());
    let log = v.audit_log().expect("audit");
    let removed = log
        .iter()
        .find(|e| e.action == "speakers_removed")
        .expect("removed event");
    assert!(removed.detail_json.contains("transcript_changed"));
    assert!(v.verify().expect("verify").is_ok());
    // The same transcript again keeps a separation in place.
    listen(&mut v, &kitchen, "Third.");
    let t = v
        .transcript_for(&v.recording(&kitchen).expect("r").sha256)
        .expect("t")
        .expect("some");
    v.save_listening(&kitchen, &t, None).expect("same");
    assert!(v.separation(&kitchen).expect("sep").is_some());
}

#[test]
fn a_separation_from_an_old_transcript_is_reported_stale() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = with_two(root.path());
    listen(&mut v, &kitchen, "First listen.");
    let sha = v.recording(&kitchen).expect("r").sha256;
    // A new transcript saved directly (the voice-note path) leaves the separation behind.
    v.save_transcript(&sha, &transcript("Another listen."))
        .expect("save");
    let (_, meta) = v.separation(&kitchen).expect("sep").expect("some");
    assert!(meta.stale);
    let report = v.verify().expect("verify");
    assert_eq!(report.speaker_separations_stale, vec![kitchen.clone()]);
    assert!(report.is_ok(), "stale is a normal state: {report:?}");
    assert_eq!(
        v.recordings_needing_listening("parakeet-v3-int8", true)
            .expect("needing")
            .iter()
            .filter(|r| r.id == kitchen)
            .count(),
        1
    );
    assert!(
        v.decide_speaker(&kitchen, 1, Some(SpeakerChoice::Me), false)
            .is_err()
    );
    // A separation naming a transcript that is not the saved one is refused.
    let wrong = Sha256Hex("0".repeat(64));
    assert!(
        v.save_separation(
            &kitchen,
            &separation([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            &wrong,
            &ids()
        )
        .is_err()
    );
}

#[test]
fn tampered_rows_are_reported() {
    let root = tempfile::tempdir().expect("tempdir");
    let (mut v, kitchen, _) = with_two(root.path());
    listen(&mut v, &kitchen, "Can you take them Friday?");
    v.conn()
        .execute(
            "UPDATE speaker_separations SET separation_json = replace(separation_json, 'Friday', 'Monday')",
            [],
        )
        .expect("tamper");
    let report = v.verify().expect("verify");
    assert_eq!(report.speaker_rows_altered, vec![kitchen.clone()]);
    assert_eq!(report.speaker_digest_matches, Some(false));
    assert!(!report.is_ok());

    let root2 = tempfile::tempdir().expect("tempdir");
    let (v2, kitchen2, _) = with_two(root2.path());
    v2.conn()
        .execute(
            "UPDATE recordings SET title = 'Something else' WHERE id = ?1",
            [&kitchen2],
        )
        .expect("tamper");
    let report = v2.verify().expect("verify");
    assert_eq!(report.recording_digest_matches, Some(false));
    assert!(!report.is_ok());
}

/// A vault with her decisions on one recording, for overlay tamper tests.
fn decided(root: &Path) -> (Vault, String) {
    let (mut v, kitchen, _) = with_two(root);
    listen(
        &mut v,
        &kitchen,
        "Can you take them Friday? I will bring them at six.",
    );
    v.decide_speaker(&kitchen, 1, Some(SpeakerChoice::Me), false)
        .expect("me");
    v.decide_speaker(
        &kitchen,
        2,
        Some(SpeakerChoice::SomeoneElse {
            name: Some("Coach Taylor".into()),
        }),
        true,
    )
    .expect("someone");
    v.set_recording_time(
        &kitchen,
        Utc.with_ymd_and_hms(2025, 3, 12, 13, 40, 0)
            .single()
            .expect("t"),
    )
    .expect("time");
    assert!(v.verify().expect("verify").is_ok());
    (v, kitchen)
}

fn assert_decision_mismatch(v: &Vault, id: &str) {
    let r = v.verify().expect("verify");
    assert_eq!(
        r.speaker_decisions_mismatched,
        vec![id.to_string()],
        "{r:?}"
    );
    assert!(!r.is_ok());
}

fn assert_time_mismatch(v: &Vault, id: &str) {
    let r = v.verify().expect("verify");
    assert_eq!(r.recording_times_mismatched, vec![id.to_string()], "{r:?}");
    assert!(!r.is_ok());
}

#[test]
fn overlay_tamper_moved_decision() {
    let root = tempfile::tempdir().expect("tempdir");
    let (v, id) = decided(root.path());
    v.conn()
        .execute_batch(
            "DELETE FROM speaker_decisions WHERE voice = 2;
             UPDATE speaker_decisions SET voice = 2 WHERE voice = 1;",
        )
        .expect("tamper");
    assert_decision_mismatch(&v, &id);
}

#[test]
fn overlay_tamper_flipped_suggestion() {
    let root = tempfile::tempdir().expect("tempdir");
    let (v, id) = decided(root.path());
    v.conn()
        .execute(
            "UPDATE speaker_decisions SET via_suggestion = 0 WHERE voice = 2",
            [],
        )
        .expect("tamper");
    assert_decision_mismatch(&v, &id);
}

#[test]
fn overlay_tamper_extra_decision_row() {
    let root = tempfile::tempdir().expect("tempdir");
    let (v, id) = decided(root.path());
    v.conn()
        .execute(
            "INSERT INTO speaker_decisions (recording_id, voice, choice_json, via_suggestion, decided_utc)
             VALUES (?1, 3, '\"NotSure\"', 0, '2025-03-20T00:00:00.000000000Z')",
            [&id],
        )
        .expect("tamper");
    assert_decision_mismatch(&v, &id);
}

#[test]
fn overlay_tamper_print_without_decision() {
    let root = tempfile::tempdir().expect("tempdir");
    let (v, id) = decided(root.path());
    v.conn()
        .execute("UPDATE voice_prints SET who_key = 'handle:+15550100'", [])
        .expect("tamper");
    assert_decision_mismatch(&v, &id);
}

#[test]
fn overlay_tamper_time_edited_or_deleted() {
    let root = tempfile::tempdir().expect("tempdir");
    let (v, id) = decided(root.path());
    v.conn()
        .execute(
            "UPDATE recording_times SET recorded_utc = '2025-03-11T13:40:00.000000000Z'",
            [],
        )
        .expect("tamper");
    assert_time_mismatch(&v, &id);
    let root = tempfile::tempdir().expect("tempdir");
    let (v, id) = decided(root.path());
    v.conn()
        .execute("DELETE FROM recording_times", [])
        .expect("tamper");
    assert_time_mismatch(&v, &id);
}

#[test]
fn schema_5_vault_is_upgraded_on_open() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let v = vault(root.path());
        drop_schema_6_tables(v.conn());
        v.conn()
            .execute(
                "UPDATE case_meta SET value = '5' WHERE key = 'schema_version'",
                [],
            )
            .expect("mark 5");
        let raw = crate::vault::raw_digest(v.conn()).expect("digest");
        crate::audit::append(
            v.conn(),
            "test_schema_5_write",
            &serde_json::json!({ "raw_digest": raw.0 }),
        )
        .expect("record");
    }
    let v = Vault::open(&root.path().join("case"), &pass()).expect("open upgrades");
    let log = v.audit_log().expect("audit");
    let last = log.last().expect("event");
    assert_eq!(last.action, "schema_upgraded");
    let d: serde_json::Value = serde_json::from_str(&last.detail_json).expect("json");
    assert_eq!(d["from"], "5");
    assert_eq!(d["to"], "7");
    assert_eq!(d["pre_upgrade_digest_matched"], true);
    assert!(d["recording_digest"].is_string() && d["speaker_digest"].is_string());
    assert!(v.recordings().expect("empty").is_empty());
    assert!(v.verify().expect("verify").is_ok());

    // Same columns in the same order as a new vault.
    let fresh = tempfile::tempdir().expect("tempdir");
    let n = vault(fresh.path());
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
fn schema_5_upgrade_does_not_hide_earlier_tampering() {
    let root = tempfile::tempdir().expect("tempdir");
    {
        let v = vault(root.path());
        drop_schema_6_tables(v.conn());
        v.conn()
            .execute(
                "UPDATE case_meta SET value = '5' WHERE key = 'schema_version'",
                [],
            )
            .expect("mark 5");
        let raw = crate::vault::raw_digest(v.conn()).expect("digest");
        crate::audit::append(
            v.conn(),
            "test_schema_5_write",
            &serde_json::json!({ "raw_digest": raw.0 }),
        )
        .expect("record");
        v.conn()
            .execute(
                "UPDATE messages SET text = 'changed' WHERE guid = 'MSG-0001'",
                [],
            )
            .expect("tamper");
    }
    let v = Vault::open(&root.path().join("case"), &pass()).expect("open");
    let report = v.verify().expect("verify");
    assert_eq!(report.raw_digest_matches, Some(false));
    assert!(!report.is_ok());
}
