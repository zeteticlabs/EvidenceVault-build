//! Recorded conversations driven through `Core`, the way the window drives them
//! (docs/RECORDINGS.md section 10), with stand-in speech and speaker engines (no model ever
//! runs here):
//!
//! - add recording files (one already in the case, one with a time in its name, one with only
//!   the file's date) and a file that is not a recording;
//! - Voice Memos from an iPhone backup (one row whose sound is not in the backup);
//! - listening: transcript and voices together, "Who is speaking?" with Undo, a suggestion in a
//!   later recording from an earlier confirmation;
//! - her time correction, playback in both modes;
//! - an exhibit with the audio files, the custody JSON entries and SHA256SUMS lines, no voice
//!   fingerprint anywhere; `verify()` green, then red after a separation row is changed.
//!
//! Everything is fictional: Alex Example, Jordan Sample.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use desktop::commands::secret;
use desktop::recordings::{
    PlaybackMode, RecordingsAddDone, RecordingsListenDone, SpeakerChoiceInput, SpeakerEngine,
};
use desktop::transcription::SpeechEngine;
use desktop::types::{ExportSpec, ImportSelection, SourceSpec, UiExhibitSelection};
use desktop::{Core, CoreOptions, ErrorCode, EventSink};
use serde_json::Value;
use transcribe::{Audio, AudioInput, Diarization, TranscribeError, Word};
use vault_core::{KdfParams, SeparatedVoice, Transcript, TranscriptSegment, Vault, VoiceSpan};

const PASSPHRASE: &str = "fictional case passphrase for Alex Example";
const WAIT: Duration = Duration::from_secs(120);

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

// ------------------------------------------------------------------ events

struct Sink(Mutex<Sender<(String, Value)>>);

impl EventSink for Sink {
    fn emit(&self, event: &str, payload: Value) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }
}

fn wait(rx: &Receiver<(String, Value)>, done: &str, job: &str) -> (Value, Vec<Value>) {
    let deadline = Instant::now() + WAIT;
    let mut progress = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (name, payload) = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no {done} in time"));
        if payload["job"] != job {
            continue;
        }
        if name == done {
            return (payload, progress);
        }
        progress.push(payload);
    }
}

fn settle(core: &Core) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while core.jobs_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

// ------------------------------------------------------------------ stand-in engines

/// Hears every recording as two turns: Alex asks, Jordan answers.
struct Words;

const ASK: &[(&str, u64, u64)] = &[
    ("Can", 0, 300),
    ("you", 300, 600),
    ("take", 600, 900),
    ("them", 900, 1_200),
    ("Friday?", 1_200, 1_800),
];
const ANSWER: &[(&str, u64, u64)] = &[
    ("Yes,", 2_100, 2_400),
    ("I", 2_400, 2_600),
    ("will", 2_600, 2_900),
    ("pick", 2_900, 3_200),
    ("them", 3_200, 3_400),
    ("up", 3_400, 3_600),
    ("at", 3_600, 3_800),
    ("six.", 3_800, 4_000),
];

impl SpeechEngine for Words {
    fn model_id(&self) -> &str {
        "parakeet-v3-int8"
    }

    fn transcribe(&self, _: &AudioInput, _: &AtomicBool) -> Result<Transcript, TranscribeError> {
        Err(TranscribeError::Unsupported(
            "recordings use transcribe_words".into(),
        ))
    }

    fn transcribe_words(
        &self,
        audio: &Audio,
        _: &AtomicBool,
    ) -> Result<(Transcript, Vec<Word>), TranscribeError> {
        assert!(audio.duration_ms() >= 4_000, "decoded from the stored copy");
        let text = "Can you take them Friday? Yes, I will pick them up at six.";
        let words = ASK
            .iter()
            .chain(ANSWER)
            .map(|&(w, start_ms, end_ms)| Word {
                start_ms,
                end_ms,
                text: w.into(),
            })
            .collect();
        Ok((
            Transcript {
                text: text.into(),
                language: Some("en".into()),
                segments: vec![TranscriptSegment {
                    start_ms: 0,
                    end_ms: 4_000,
                    text: text.into(),
                }],
                engine: "fake engine 1.0".into(),
                model_id: self.model_id().into(),
                duration_ms: audio.duration_ms(),
                created_utc: Utc.with_ymd_and_hms(2025, 3, 20, 9, 0, 0).unwrap(),
                incomplete: false,
            },
            words,
        ))
    }
}

/// Two voices, the same two fingerprints in every recording.
struct TwoVoices;

impl SpeakerEngine for TwoVoices {
    fn diarize(&self, _: &Audio, _: &AtomicBool) -> Result<Diarization, TranscribeError> {
        let span = |start_ms, end_ms, voice| VoiceSpan {
            start_ms,
            end_ms,
            voice,
        };
        let voice = |voice, speech_ms, centroid: Vec<f32>| SeparatedVoice {
            voice,
            speech_ms,
            centroid,
            clips: Vec::new(),
        };
        Ok(Diarization {
            spans: vec![span(0, 2_000, 1), span(2_000, 4_500, 2)],
            voices: vec![
                voice(1, 2_000, vec![1.0, 0.0, 0.0]),
                voice(2, 2_500, vec![0.0, 1.0, 0.0]),
            ],
        })
    }
}

// ------------------------------------------------------------------ fixtures

/// A 4.5 s fictional WAV (a tone; `hz` makes each file's bytes different).
fn wav(hz: f32) -> Vec<u8> {
    let samples: Vec<f32> = (0..72_000)
        .map(|i| (i as f32 * hz * std::f32::consts::TAU / 16_000.0).sin() * 0.2)
        .collect();
    transcribe::wav_bytes(&samples)
}

fn memo_db(path: &Path, rows: &[(&str, f64, &str)]) -> Vec<u8> {
    let conn = rusqlite::Connection::open(path).expect("open");
    conn.execute_batch(
        "CREATE TABLE ZCLOUDRECORDING (Z_PK INTEGER PRIMARY KEY, ZDATE REAL, ZDURATION REAL,
            ZCUSTOMLABEL TEXT, ZPATH TEXT);",
    )
    .expect("create");
    for (title, date, file) in rows {
        conn.execute(
            "INSERT INTO ZCLOUDRECORDING (ZDATE, ZDURATION, ZCUSTOMLABEL, ZPATH)
             VALUES (?1, 4.5, ?2, ?3)",
            rusqlite::params![date, title, format!("/var/mobile/Media/Recordings/{file}")],
        )
        .expect("insert");
    }
    drop(conn);
    fs::read(path).expect("read")
}

fn write_backup(root: &Path) -> PathBuf {
    write_backup_in(root, "Backup", None)
}

/// A fictional backup under `root/<parent>`; `memo_db_bytes` replaces the Voice Memos list.
fn write_backup_in(root: &Path, parent: &str, memo_db_bytes: Option<&[u8]>) -> PathBuf {
    let scratch = root.join(format!("fixture-src-{parent}"));
    fs::create_dir_all(&scratch).expect("mkdir");
    ingest_imessage::testkit::write_sms_db(
        &scratch.join("sms.db"),
        ingest_imessage::testkit::Scenario::Standard,
    )
    .expect("sms.db");
    let sms = fs::read(scratch.join("sms.db")).expect("read");
    // 2025-04-02 12:15:00 UTC in Core Data seconds (since 2001).
    let date = (Utc
        .with_ymd_and_hms(2025, 4, 2, 12, 15, 0)
        .unwrap()
        .timestamp()
        - 978_307_200) as f64;
    let db = memo_db(
        &scratch.join("CloudRecordings.db"),
        &[
            ("Pickup talk", date, "20250402 081500.wav"),
            (
                "Phone call on speaker",
                date - 86_400.0,
                "20250401 081500.m4a",
            ),
        ],
    );
    let db = memo_db_bytes.map_or(db, <[u8]>::to_vec);
    let memo = wav(330.0);
    let device = ios_backup::testkit::sample_device();
    let dir = root
        .join(parent)
        .join(device.udid.clone().unwrap_or_default());
    ios_backup::testkit::write_backup(
        &dir,
        None,
        &device,
        &[
            ("HomeDomain", "Library/SMS/sms.db", &sms),
            ("MediaDomain", "Media/Recordings/CloudRecordings.db", &db),
            ("MediaDomain", "Media/Recordings/20250402 081500.wav", &memo),
        ],
    )
    .expect("backup");
    dir
}

// ------------------------------------------------------------------ the flow

#[test]
fn recordings_from_files_and_a_backup_to_an_exhibit() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let (tx, rx) = channel();
    let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.backup_root = Some(root.join("Backup"));
    opts.ocr = false;
    opts.models_dir = root.join("models");
    fs::create_dir_all(root.join("Backup"))?;
    let core = Core::new(opts, Arc::new(Sink(Mutex::new(tx))))?;
    let parent = root.join("Cases");
    fs::create_dir_all(&parent)?;
    let case = core.vault_create(&parent, "Example v. Sample", &secret(PASSPHRASE.into()))?;
    let case_dir = PathBuf::from(&case.path);

    // ---- Add recording files: a folder (with a copy of one file) and a note that is not audio.
    let files = root.join("Recordings");
    fs::create_dir_all(&files)?;
    let kitchen = wav(220.0);
    fs::write(files.join("Kitchen talk.wav"), &kitchen)?;
    fs::write(files.join("20250314 180200.wav"), wav(440.0))?;
    let copies = root.join("Copies");
    fs::create_dir_all(&copies)?;
    fs::write(copies.join("Kitchen talk copy.wav"), &kitchen)?;
    let note = root.join("notes.txt");
    fs::write(&note, "not a recording")?;
    let job = core.recordings_add(vec![
        files.display().to_string(),
        note.display().to_string(),
    ])?;
    let (done, progress) = wait(&rx, "recordings-add-done", &job.job);
    let done: RecordingsAddDone = serde_json::from_value(done)?;
    assert!(done.error.is_none(), "{:?}", done.error);
    assert_eq!(done.added.len(), 2);
    assert_eq!(done.skipped.len(), 1, "the note is not a recording");
    assert!(!progress.is_empty());
    let by_title = |t: &str| done.added.iter().find(|a| a.title == t).cloned();
    let kitchen_rec = by_title("Kitchen talk").ok_or("kitchen")?;
    assert!(kitchen_rec.needs_time_check, "only the file's date");
    assert_eq!(
        kitchen_rec.time_source_words,
        "Time from the file's date on this computer"
    );
    let named = by_title("20250314 180200").ok_or("named")?;
    assert_eq!(named.time_source_words, "Time read from the file name");
    assert!(!named.needs_time_check);
    assert_eq!(done.needs_time_check, 1);
    settle(&core);
    // The same bytes again: kept once.
    let job = core.recordings_add(vec![copies.display().to_string()])?;
    let (done, _) = wait(&rx, "recordings-add-done", &job.job);
    let done: RecordingsAddDone = serde_json::from_value(done)?;
    assert_eq!((done.added.len(), done.already_present), (0, 1));
    settle(&core);

    // ---- Voice Memos in a backup: one recording, one listed without its sound.
    let backup = write_backup(root);
    let session = core.source_open(
        &SourceSpec::Backup {
            path: backup.display().to_string(),
        },
        None,
    )?;
    assert_eq!(session.voice_memos, 1);
    let found = core.source_recordings(&session.session)?;
    assert_eq!(found.found.len(), 1);
    assert_eq!(found.listed_not_in_backup, 1);
    assert_eq!(found.found[0].title, "Pickup talk");
    assert!(!found.found[0].already_in_case);
    assert!(!found.read_error);
    // A Voice Memos list that cannot be read is said plainly, never "no Voice Memos".
    let broken = write_backup_in(root, "BrokenBackup", Some(b"not a database at all"));
    let broken = core.source_open(
        &SourceSpec::Backup {
            path: broken.display().to_string(),
        },
        None,
    )?;
    let unread = core.source_recordings(&broken.session)?;
    assert!(unread.read_error);
    assert!(unread.found.is_empty());
    assert_eq!(
        unread.empty_note.as_deref(),
        Some(desktop::recordings::VOICE_MEMOS_UNREADABLE)
    );
    core.source_close(&broken.session);
    let none = core
        .import_start(&session.session, ImportSelection::default())
        .expect_err("nothing chosen");
    assert_eq!(none.code, ErrorCode::InvalidInput);
    let job = core.import_start(
        &session.session,
        ImportSelection {
            recordings: vec![found.found[0].key.clone()],
            ..ImportSelection::default()
        },
    )?;
    let (done, progress) = wait(&rx, "import-done", &job.job);
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(done["recordings"]["added"], 1);
    assert_eq!(done["recordings"]["listed_not_in_backup"], 1);
    assert!(
        progress
            .iter()
            .any(|p| p["stage"] == "CopyingRecordings"
                && p["message"] == "Copying Voice Memos: 1 of 1"),
        "{progress:?}"
    );
    settle(&core);
    assert!(core.source_recordings(&session.session)?.found[0].already_in_case);
    // One conversation too, so the case has people to name voices with.
    let job = core.import_start(
        &session.session,
        ImportSelection {
            chat_guids: vec![ingest_imessage::testkit::chats::ALEX.into()],
            ..ImportSelection::default()
        },
    )?;
    let (done, _) = wait(&rx, "import-done", &job.job);
    assert!(done["error"].is_null(), "{done}");
    assert!(done["recordings"].is_null());
    settle(&core);
    core.source_close(&session.session);

    let all = core.recordings_list()?;
    assert_eq!(all.len(), 3);
    let pickup = all
        .iter()
        .find(|r| r.title == "Pickup talk")
        .ok_or("pickup")?
        .clone();
    assert_eq!(pickup.time_source_words, "Time from Voice Memos");
    let home = core.case_overview()?;
    assert_eq!(home.overview.recordings, 3);
    assert_eq!(home.overview.recordings_listened, 0);

    // ---- Listening needs the speech files.
    let e = core.recordings_listen(None).expect_err("no speech files");
    assert_eq!(e.code, ErrorCode::ModelMissing);
    core.set_speech_test_hooks(Some(Arc::new(Words)), None);
    core.set_speaker_test_engine(Some(Arc::new(TwoVoices)));
    let job = core.recordings_listen(None)?;
    let (done, progress) = wait(&rx, "recordings-listen-done", &job.job);
    let done: RecordingsListenDone = serde_json::from_value(done)?;
    assert!(done.error.is_none(), "{:?}", done.error);
    assert_eq!((done.listened, done.separated), (3, 3));
    assert_eq!(done.awaiting_names, 3);
    assert!(progress.iter().any(|p| p["phase"] == "Separating"));
    assert!(progress.iter().all(|p| p["index"].as_u64() >= Some(1)));
    settle(&core);

    // ---- The recording page: two turns, split by word.
    let detail = core.recording_get(&kitchen_rec.id)?;
    let turns: Vec<(&str, u32)> = detail
        .turns
        .iter()
        .map(|t| (t.text.as_str(), t.voice))
        .collect();
    assert_eq!(
        turns,
        vec![
            ("Can you take them Friday?", 1),
            ("Yes, I will pick them up at six.", 2)
        ]
    );
    assert!(detail.turns.iter().all(|t| !t.confirmed));
    assert_eq!(
        detail.exhibit_line,
        "Machine-made transcript and speaker labels: check them against the audio."
    );

    // ---- Who is speaking? Me and a person, with Undo.
    let people = core.people()?;
    let alex = people.handles.first().ok_or("a person")?.key.clone();
    let card = core.speaker_card(&kitchen_rec.id)?;
    assert!(card.separated && !card.all_decided);
    assert_eq!(card.voices.len(), 2);
    assert!(
        card.voices.iter().all(|v| v.suggestion.is_none()),
        "nothing to match yet"
    );
    core.speaker_decide(&kitchen_rec.id, 1, Some(SpeakerChoiceInput::Me), false)?;
    let card = core.speaker_decide(
        &kitchen_rec.id,
        2,
        Some(SpeakerChoiceInput::Person {
            handle_key: alex.clone(),
        }),
        false,
    )?;
    assert!(card.all_decided);
    let card = core.speaker_decide(&kitchen_rec.id, 2, None, false)?;
    assert!(!card.all_decided, "Undo");
    core.speaker_decide(
        &kitchen_rec.id,
        2,
        Some(SpeakerChoiceInput::Person {
            handle_key: alex.clone(),
        }),
        false,
    )?;
    let detail = core.recording_get(&kitchen_rec.id)?;
    assert!(detail.turns.iter().all(|t| t.confirmed));
    assert_eq!(detail.turns[0].label, "You");

    // A later recording: suggestions from those confirmations, never pre-selected.
    let card = core.speaker_card(&pickup.id)?;
    let words: Vec<Option<String>> = {
        let mut v = card.voices.clone();
        v.sort_by_key(|x| x.voice);
        v.iter()
            .map(|x| x.suggestion.as_ref().map(|s| s.words.clone()))
            .collect()
    };
    assert_eq!(words[0].as_deref(), Some("Looks like you. Right?"));
    assert!(
        words[1]
            .as_deref()
            .is_some_and(|w| w.starts_with("Looks like "))
    );
    assert!(card.voices.iter().all(|v| v.decision.is_none()));
    core.speaker_decide(&pickup.id, 1, Some(SpeakerChoiceInput::Me), true)?;
    assert_eq!(core.speakers_pending()?.len(), 2);

    // ---- Her time: set one, confirm none on a file-date recording until she does.
    let hers = Utc.with_ymd_and_hms(2025, 3, 13, 23, 30, 0).unwrap();
    let s = core.recording_set_time(&kitchen_rec.id, Some(hers), false)?;
    assert!(s.time_set_by_user && !s.needs_time_check);
    assert_eq!(s.recorded_utc, Some(hers));
    assert_eq!(s.as_read_utc, kitchen_rec.as_read_utc);

    // ---- Playback: a PCM WAV plays as it is; forced, it comes in WAV windows.
    let info = core.recording_playback(&kitchen_rec.id, false)?;
    assert_eq!(info.mode, PlaybackMode::Original);
    assert_eq!(info.mime, "audio/wav");
    assert_eq!(core.recording_audio(&kitchen_rec.id, 0, true)?, kitchen);
    let info = core.recording_playback(&kitchen_rec.id, true)?;
    assert_eq!(
        (info.mode, info.window_ms),
        (PlaybackMode::Windows, 300_000)
    );
    let window = core.recording_audio(&kitchen_rec.id, 0, false)?;
    assert_eq!(&window[..4], b"RIFF");
    let decoded = transcribe::decode_bytes(window, Some("wav"), &AtomicBool::new(false))?;
    assert_eq!(decoded.duration_ms(), 4_500);

    // ---- An exhibit of the recordings, with their audio files.
    let out = root.join("Exhibits");
    fs::create_dir_all(&out)?;
    let spec = ExportSpec {
        selection: UiExhibitSelection::default(),
        document_ids: Vec::new(),
        exhibit_label: "R".into(),
        bates_start: 1,
        timezone: "America/Chicago".into(),
        include_image_appendix: false,
        title: None,
        out_dir: Some(out.display().to_string()),
        stamped_copies: false,
        chronology_docx: false,
        chronology_xlsx: false,
        chronology_private_notes: false,
        print_tag_names: false,
        recording_ids: core.recordings_list()?.into_iter().map(|r| r.id).collect(),
        include_recording_audio: true,
        print_recording_titles: false,
    };
    let preview = core.export_preview(&spec)?;
    assert_eq!(preview.recordings, 3);
    assert!(preview.recording_audio_bytes >= 3 * kitchen.len() as u64 - 100);
    // Recording times count for the exhibit's dates; an unchecked time is warned about.
    assert!(preview.first_utc.is_some() && preview.last_utc.is_some());
    assert!(
        preview.warnings.iter().any(|w| w.contains("not checked")),
        "{:?}",
        preview.warnings
    );
    let job = core.export_run(spec)?;
    let (done, _) = wait(&rx, "export-done", &job.job);
    assert!(done["error"].is_null(), "{done}");
    let dir = PathBuf::from(done["result"]["out_dir"].as_str().ok_or("out_dir")?);
    let sums = fs::read_to_string(dir.join("SHA256SUMS"))?;
    let audio_lines: Vec<&str> = sums
        .lines()
        .filter(|l| l.contains("recordings/R-"))
        .collect();
    assert_eq!(audio_lines.len(), 3, "{sums}");
    // Titles and file names are not printed unless she asks (only the custody record has them).
    assert!(audio_lines.iter().all(|l| !l.contains("Kitchen")), "{sums}");
    let kitchen_sha = vault_core::hash::sha256_bytes(&kitchen).0;
    assert!(audio_lines.iter().any(|l| l.starts_with(&kitchen_sha)));
    let custody: Value = serde_json::from_slice(&fs::read(dir.join("chain-of-custody.json"))?)?;
    let recs = custody["recordings"].as_array().ok_or("recordings")?;
    assert_eq!(recs.len(), 3);
    assert_eq!(custody["counts"]["recordings"], 3);
    let k = recs
        .iter()
        .find(|r| r["title"] == "Kitchen talk")
        .ok_or("kitchen in custody")?;
    assert_eq!(k["sha256"], kitchen_sha.as_str());
    assert!(
        k["audio_file_in_exhibit"]
            .as_str()
            .is_some_and(|f| f.starts_with("recordings/R-"))
    );
    assert!(k["time_set_by_user_utc"].is_string());
    let kinds: Vec<&str> = done["result"]["files"]
        .as_array()
        .ok_or("files")?
        .iter()
        .filter_map(|f| f["kind"].as_str())
        .collect();
    assert_eq!(kinds.iter().filter(|k| **k == "RecordingAudio").count(), 3);
    // No voice fingerprint anywhere in the exhibit folder.
    for entry in walk(&dir) {
        let bytes = fs::read(&entry)?;
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("centroid"), "{}", entry.display());
    }
    settle(&core);

    // ---- verify(): green, then red once a separation row is changed behind its back.
    assert!(core.vault_verify()?.ok);
    core.lock_case(desktop::types::LockReason::User);
    {
        let v = Vault::open(&case_dir, &secret(PASSPHRASE.into()))?;
        let log = serde_json::to_string(&v.audit_log()?)?;
        assert!(!log.contains("centroid") && !log.contains("0.999"));
        v.testkit_execute(
            "UPDATE speaker_separations SET separation_json = \
             replace(separation_json, 'Friday', 'Monday')",
        )?;
    }
    core.vault_open(&case_dir, &secret(PASSPHRASE.into()))?;
    assert!(!core.vault_verify()?.ok);
    Ok(())
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

// ------------------------------------------------------------------ a person named by typing

/// Text of a PDF (lopdf), whitespace collapsed.
fn pdf_text(path: &Path) -> String {
    let doc = lopdf::Document::load(path).expect("lopdf parses the PDF");
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    let raw = doc.extract_text(&pages).expect("lopdf extracts text");
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A case with recordings and no messages at all (contract change 2026-12-03, "A person in
/// the case"): she names Voice 2 by typing; the person is then a choice on every card, gets
/// voice-print suggestions, and counts as a person in Patterns, Ask and the exhibit.
#[test]
fn a_recordings_only_case_names_a_person_by_typing() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let (tx, rx) = channel();
    let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.ocr = false;
    opts.models_dir = root.join("models");
    let core = Core::new(opts, Arc::new(Sink(Mutex::new(tx))))?;
    let parent = root.join("Cases");
    fs::create_dir_all(&parent)?;
    let case = core.vault_create(&parent, "Example v. Sample", &secret(PASSPHRASE.into()))?;
    let case_dir = PathBuf::from(&case.path);

    let files = root.join("Recordings");
    fs::create_dir_all(&files)?;
    fs::write(files.join("20250314 180200.wav"), wav(220.0))?;
    fs::write(files.join("20250402 081500.wav"), wav(440.0))?;
    let job = core.recordings_add(vec![files.display().to_string()])?;
    let (done, _) = wait(&rx, "recordings-add-done", &job.job);
    let done: RecordingsAddDone = serde_json::from_value(done)?;
    assert_eq!(done.added.len(), 2);
    settle(&core);
    let first = done
        .added
        .iter()
        .find(|r| r.title == "20250314 180200")
        .ok_or("first")?
        .id
        .clone();
    let second = done
        .added
        .iter()
        .find(|r| r.title == "20250402 081500")
        .ok_or("second")?
        .id
        .clone();
    core.set_speech_test_hooks(Some(Arc::new(Words)), None);
    core.set_speaker_test_engine(Some(Arc::new(TwoVoices)));
    let job = core.recordings_listen(None)?;
    let (done, _) = wait(&rx, "recordings-listen-done", &job.job);
    let done: RecordingsListenDone = serde_json::from_value(done)?;
    assert_eq!(done.separated, 2);
    settle(&core);

    // No messages, so no people yet: only typing a name can name the other voice.
    let card = core.speaker_card(&first)?;
    assert!(card.people.is_empty());

    // Plain words for names that cannot be used.
    for (bad, words) in [
        ("   ", "Type the person's name."),
        (
            "Alex Example Alex Example Alex Example Alex Example Alex Example Alex Example Alex",
            "That name is too long. Use 80 letters or fewer.",
        ),
        ("me", "For your own voice, choose Me."),
        (
            "Voice 2",
            "Type the person's name, for example Alex Example.",
        ),
    ] {
        let e = core
            .speaker_name_person(&first, 2, bad)
            .expect_err("refused");
        assert_eq!(e.code, ErrorCode::InvalidInput);
        assert_eq!(e.message, words, "{bad:?}");
    }
    assert!(
        core.speaker_card(&first)?.people.is_empty(),
        "nothing added"
    );

    // "A person in the case..." with a typo, then the typo fixed.
    let named = core.speaker_name_person(&first, 2, "Alex Exmaple")?;
    assert!(named.existing.is_none());
    let alex = named.card.people.first().ok_or("the typed person")?.clone();
    assert!(alex.typed && alex.handle_key.starts_with("person-"));
    let v2 = named
        .card
        .voices
        .iter()
        .find(|v| v.voice == 2)
        .ok_or("voice 2")?;
    assert_eq!(v2.label, "Alex Exmaple");
    let fixed = core.person_rename(&alex.handle_key, "Alex Example")?;
    assert_eq!(fixed.name, "Alex Example");
    let e = core.person_rename(&alex.handle_key, "").expect_err("empty");
    assert_eq!(e.message, "Type the person's name.");
    // The same name again is offered back, never a twin, and decides nothing.
    let twin = core.speaker_name_person(&first, 1, "  alex   EXAMPLE")?;
    assert_eq!(
        twin.existing.as_ref().map(|p| p.handle_key.as_str()),
        Some(alex.handle_key.as_str())
    );
    assert_eq!(twin.card.people.len(), 1);
    assert!(
        twin.card
            .voices
            .iter()
            .find(|v| v.voice == 1)
            .is_some_and(|v| v.decision.is_none())
    );
    let card = core.speaker_decide(&first, 1, Some(SpeakerChoiceInput::Me), false)?;
    assert!(card.all_decided);
    let detail = core.recording_get(&first)?;
    assert_eq!(
        detail
            .turns
            .iter()
            .map(|t| (t.label.as_str(), t.confirmed))
            .collect::<Vec<_>>(),
        vec![("You", true), ("Alex Example", true)]
    );

    // The second recording: Alex Example is a one-tap choice and a suggestion (same prints).
    let card = core.speaker_card(&second)?;
    assert_eq!(card.people.len(), 1);
    assert_eq!(card.people[0].name, "Alex Example");
    let v2 = card.voices.iter().find(|v| v.voice == 2).ok_or("voice 2")?;
    assert_eq!(
        v2.suggestion.as_ref().map(|s| s.words.as_str()),
        Some("Looks like Alex Example. Right?")
    );
    // A handle's name is not hers to change here.
    let e = core
        .person_rename("+15550100", "Alex")
        .expect_err("not a typed person");
    assert_eq!(e.code, ErrorCode::InvalidInput);
    // A label is not a name: refused in plain words, for adding and for fixing.
    for label in ["Narcissist", "My abusive ex"] {
        let e = core
            .speaker_name_person(&second, 1, label)
            .expect_err("a label");
        assert_eq!(e.code, ErrorCode::InvalidInput);
        assert_eq!(
            e.message,
            "Type their name, not a description of them. For example, Alex Example."
        );
        let e = core
            .person_rename(&alex.handle_key, label)
            .expect_err("a label");
        assert_eq!(e.code, ErrorCode::InvalidInput);
    }
    // Undo right after "Add Jordan Smaple": the window undoes the voice, then takes the unused
    // person out again, so the typo is not left on every card.
    let added = core.speaker_name_person(&second, 1, "Jordan Smaple")?;
    let jordan = added
        .card
        .people
        .iter()
        .find(|p| p.name == "Jordan Smaple")
        .ok_or("added")?
        .clone();
    assert_eq!(jordan.recordings, 1);
    let e = core
        .person_remove(&second, &jordan.handle_key)
        .expect_err("still named on a recording");
    assert_eq!(e.code, ErrorCode::InvalidInput);
    core.speaker_decide(&second, 1, None, false)?;
    let card = core.person_remove(&second, &jordan.handle_key)?;
    assert_eq!(
        card.people
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Alex Example"]
    );
    assert_eq!(card.people[0].recordings, 1);
    // Alex names a voice on the first recording: stays.
    assert!(core.person_remove(&second, &alex.handle_key).is_err());

    // ---- The exhibit: the speaker key and the custody record name the person.
    let out = root.join("Exhibits");
    fs::create_dir_all(&out)?;
    let spec = ExportSpec {
        selection: UiExhibitSelection::default(),
        document_ids: Vec::new(),
        exhibit_label: "R".into(),
        bates_start: 1,
        timezone: "America/Chicago".into(),
        include_image_appendix: false,
        title: None,
        out_dir: Some(out.display().to_string()),
        stamped_copies: false,
        chronology_docx: false,
        chronology_xlsx: false,
        chronology_private_notes: false,
        print_tag_names: false,
        recording_ids: vec![first.clone()],
        include_recording_audio: false,
        print_recording_titles: false,
    };
    let job = core.export_run(spec)?;
    let (done, _) = wait(&rx, "export-done", &job.job);
    assert!(done["error"].is_null(), "{done}");
    let dir = PathBuf::from(done["result"]["out_dir"].as_str().ok_or("out_dir")?);
    let custody: Value = serde_json::from_slice(&fs::read(dir.join("chain-of-custody.json"))?)?;
    let voices = custody["recordings"][0]["speakers"]["voices"]
        .as_array()
        .ok_or("voices")?;
    let v2 = voices.iter().find(|v| v["voice"] == 2).ok_or("voice 2")?;
    assert_eq!(v2["label"], "Alex Example");
    assert_eq!(v2["decided_as"], "person");
    assert_eq!(v2["name_typed_by_case_owner"], true);
    // The name was fixed after she confirmed the voice: both names are on record.
    assert_eq!(v2["name_history"][0]["name"], "Alex Exmaple");
    assert_eq!(v2["name_history"][1]["name"], "Alex Example");
    let pdf = done["result"]["files"]
        .as_array()
        .ok_or("files")?
        .iter()
        .find(|f| f["kind"] == "Pdf")
        .and_then(|f| f["path"].as_str())
        .ok_or("pdf")?
        .to_string();
    let text = pdf_text(Path::new(&pdf));
    assert!(
        text.contains("Voice 2: Alex Example (confirmed by the case owner"),
        "{text}"
    );
    assert!(
        text.contains("as Alex Exmaple; name corrected on"),
        "the name she confirmed is printed too: {text}"
    );
    assert!(!text.contains("person-"), "never the key");
    settle(&core);
    assert!(core.vault_verify()?.ok);

    // ---- Patterns and Ask read the same vault.
    core.lock_case(desktop::types::LockReason::User);
    {
        let v = Vault::open(&case_dir, &secret(PASSPHRASE.into()))?;
        let names: std::collections::HashMap<String, String> =
            v.person_names()?.into_iter().collect();
        let (texts, _) = desktop::recording_texts(&v, &names)?;
        let months = case_review::plan_months(case_review::CaseText {
            messages: &[],
            names: &names,
            documents: &[],
            recordings: &texts,
            tz: chrono_tz::America::Chicago,
        });
        let (batch, item) = months
            .iter()
            .flat_map(|m| &m.batches)
            .find_map(|b| {
                b.items
                    .iter()
                    .find(|i| i.who == "Alex Example")
                    .map(|i| (b, i))
            })
            .ok_or("Alex's turn in a month")?;
        let date = item.date.ok_or("dated")?.format("%Y-%m-%d").to_string();
        let flag = format!(
            "FLAG: Threats | [{}] | Alex Example | {date} | \"I will pick them up at six\"",
            item.label
        );
        let checked = case_review::check_batch(&flag, batch);
        assert_eq!(checked.flags.len(), 1, "{:?} {}", checked, item.line);

        let ev = case_assistant::gather(
            &v,
            &case_assistant::AskInput {
                question: "Who will pick them up at six on Friday?".into(),
                chat_guids: Vec::new(),
                since: None,
                until: None,
                tag: None,
                starter: None,
            },
            4_000,
            &Utc,
        )?;
        let label_of = |who: &str, words: &str| {
            ev.items
                .iter()
                .find(|i| {
                    i.recording_id.as_deref() == Some(first.as_str())
                        && i.who == who
                        && i.text.contains(words)
                })
                .map(|i| i.label.clone())
        };
        let theirs = label_of("Alex Example", "pick them up").ok_or("Alex's turn in Ask")?;
        let hers = label_of("You", "take them Friday").ok_or("her turn in Ask")?;
        let kept = case_assistant::verify(
            &format!("Alex Example said \"I will pick them up at six\" [{theirs}]."),
            &ev,
        );
        assert!(kept.removed.is_empty(), "{:?}", kept.removed);
        let dropped = case_assistant::verify(
            &format!("Alex Example said \"Can you take them Friday\" [{hers}]."),
            &ev,
        );
        assert!(!dropped.removed.is_empty(), "her own words are not Alex's");

        // verify() catches a changed name of the typed person.
        v.testkit_execute("UPDATE case_people SET name = 'Jordan Sample'")?;
        let report = v.verify()?;
        assert_eq!(report.case_people_mismatched, vec![alex.handle_key.clone()]);
        assert!(!report.is_ok());
    }
    Ok(())
}
