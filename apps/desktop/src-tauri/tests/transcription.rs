//! Voice-note transcription driven through `Core`, the way the window drives it, with a
//! stand-in speech engine (the real Parakeet files are 640 MB and are not used in tests):
//!
//! - the Settings switch, the counts, `transcribe_run` with its progress words, a damaged
//!   recording reported in plain words, `transcript_get` with the notice;
//! - Stop and a lock in the middle of a run keep every transcript saved before it;
//! - the library functions the overnight run calls (`voice_notes_pending`,
//!   `transcribe_pending`, `transcribe_voice_note`) with its own save step;
//! - the speech files' download (local HTTP server, fingerprint check), import and removal.
//!
//! Everything here is fictional: "Alex Example", Sam, Riley, +1 555 0100, example.com.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use desktop::transcription::{
    PendingVoiceNote, SpeechEngine, TranscribeDone, TranscribeProgress, VoiceNoteEvent,
    save_in_vault,
};
use desktop::types::LockReason;
use desktop::{ApiError, Core, CoreOptions, ErrorCode, EventSink};
use transcribe::{AudioInput, ModelFile, ModelSpec, TranscribeError};
use vault_core::hash::sha256_bytes;
use vault_core::testkit::{fast_kdf, sample_extraction};
use vault_core::{
    Attachment, KdfParams, SecretString, Sha256Hex, Transcript, TranscriptSegment, Vault,
};

const PASSPHRASE: &str = "fictional passphrase for Alex Example";
const WAIT: Duration = Duration::from_secs(60);

const ALEX_VOICE: &[u8] = b"VOICE:Pickup moved to six because of the dentist.";
const SAM_VOICE: &[u8] = b"VOICE:Riley left the blue backpack at practice.";
const DAMAGED_VOICE: &[u8] = b"DAMAGED fictional recording";

// ------------------------------------------------------------------ events

struct ChannelSink(Mutex<Sender<(String, serde_json::Value)>>);

impl EventSink for ChannelSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }
}

type Events = Receiver<(String, serde_json::Value)>;

fn new_core(root: &Path) -> (Arc<Core>, Events) {
    let (tx, rx) = channel();
    let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.backup_root = Some(root.join("Backup"));
    opts.ocr = false;
    opts.models_dir = root.join("models");
    let core = Core::new(opts, Arc::new(ChannelSink(Mutex::new(tx)))).expect("core");
    (core, rx)
}

/// Collects every `progress` event of `job` until its `done` event, returning both.
fn wait_done(
    rx: &Events,
    progress: &str,
    done: &str,
    job: &str,
) -> (serde_json::Value, Vec<serde_json::Value>) {
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (name, payload) = rx.recv_timeout(left).expect("event in time");
        if payload["job"] != job {
            continue;
        }
        if name == progress {
            seen.push(payload);
        } else if name == done {
            return (payload, seen);
        }
    }
}

fn run_to_end(core: &Arc<Core>, rx: &Events) -> (TranscribeDone, Vec<TranscribeProgress>) {
    let job = core.transcribe_run().expect("start").job;
    let (done, progress) = wait_done(rx, "transcribe-progress", "transcribe-done", &job);
    let done: TranscribeDone = serde_json::from_value(done).expect("done shape");
    let progress = progress
        .into_iter()
        .map(|p| serde_json::from_value(p).expect("progress shape"))
        .collect();
    (done, progress)
}

// ------------------------------------------------------------------ the stand-in engine

/// Reads the "recording" as text: `VOICE:<words>` is heard as `<words>`, `DAMAGED...` cannot be
/// decoded. When `hold` names a word, a recording containing it signals `reached` and then
/// waits until the run is cancelled (Stop or a lock).
#[derive(Default)]
struct FakeEngine {
    calls: AtomicUsize,
    hold: Mutex<Option<(String, Sender<()>)>>,
}

impl FakeEngine {
    fn hold_on(&self, word: &str) -> Receiver<()> {
        let (tx, rx) = channel();
        *self.hold.lock().expect("hold") = Some((word.to_string(), tx));
        rx
    }

    fn release(&self) {
        *self.hold.lock().expect("hold") = None;
    }
}

impl SpeechEngine for FakeEngine {
    fn model_id(&self) -> &str {
        "fake-speech"
    }

    fn transcribe(
        &self,
        input: &AudioInput,
        cancel: &AtomicBool,
    ) -> Result<Transcript, TranscribeError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let AudioInput::Bytes { data, extension } = input else {
            return Err(TranscribeError::Unsupported("path input".into()));
        };
        assert!(extension.is_some(), "every fixture has a known extension");
        let heard = String::from_utf8_lossy(data).to_string();
        if heard.starts_with("DAMAGED") {
            return Err(TranscribeError::Decode("fictional damage".into()));
        }
        let words = heard.strip_prefix("VOICE:").unwrap_or(&heard).to_string();
        let held = self
            .hold
            .lock()
            .expect("hold")
            .as_ref()
            .filter(|(w, _)| words.contains(w.as_str()))
            .map(|(_, tx)| tx.clone());
        if let Some(reached) = held {
            let _ = reached.send(());
            let deadline = Instant::now() + WAIT;
            while !cancel.load(Ordering::SeqCst) {
                assert!(Instant::now() < deadline, "the run was never stopped");
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(TranscribeError::Cancelled);
        }
        Ok(Transcript {
            text: words.clone(),
            language: Some("en".into()),
            segments: vec![TranscriptSegment {
                start_ms: 0,
                end_ms: 3_000,
                text: words,
            }],
            engine: "fake engine 1.0".into(),
            model_id: self.model_id().to_string(),
            duration_ms: 3_200,
            created_utc: Utc.with_ymd_and_hms(2024, 3, 12, 9, 0, 0).unwrap(),
            incomplete: false,
        })
    }
}

// ------------------------------------------------------------------ fictional case

fn voice(
    work: &Path,
    guid: &str,
    message: &str,
    name: &str,
    mime: Option<&str>,
    uti: Option<&str>,
    bytes: &[u8],
) -> Attachment {
    let path = work.join(format!("{guid}-{name}"));
    fs::write(&path, bytes).expect("write audio");
    Attachment {
        guid: guid.into(),
        message_guid: message.into(),
        device_path: None,
        transfer_name: Some(name.into()),
        mime_type: mime.map(str::to_string),
        uti: uti.map(str::to_string),
        size_bytes: Some(bytes.len() as u64),
        sha256: Some(sha256_bytes(bytes)),
        local_path: Some(path),
        rendition: None,
        missing: false,
    }
}

/// The sample case plus four voice notes: Alex's (MSG-0001), her own damaged one (MSG-0002),
/// the same bytes as Alex's again (MSG-0004, counted once) and Sam's in the group (MSG-0005).
fn build_case(root: &Path) -> PathBuf {
    let work = root.join("seed");
    let mut ex = sample_extraction(&work, "rec-voice");
    let notes = [
        voice(
            &work,
            "ATT-V1",
            "MSG-0001",
            "Audio Message.m4a",
            Some("audio/mp4"),
            None,
            ALEX_VOICE,
        ),
        voice(
            &work,
            "ATT-V3",
            "MSG-0002",
            "Audio Message.caf",
            None,
            Some("com.apple.coreaudio-format"),
            DAMAGED_VOICE,
        ),
        voice(
            &work,
            "ATT-V4",
            "MSG-0004",
            "Audio Message copy.m4a",
            Some("audio/mp4"),
            None,
            ALEX_VOICE,
        ),
        voice(
            &work,
            "ATT-V2",
            "MSG-0005",
            "PTT-20240303-WA0001.opus",
            Some("audio/ogg"),
            None,
            SAM_VOICE,
        ),
    ];
    for a in &notes {
        for m in &mut ex.messages {
            if m.guid == a.message_guid {
                m.attachment_guids.push(a.guid.clone());
            }
        }
    }
    ex.attachments.extend(notes);
    let dir = root.join("Cases").join("Example v Example");
    fs::create_dir_all(root.join("Cases")).expect("mkdir");
    let mut v = Vault::create_with_params(
        &dir,
        "Example v. Example (fictional)",
        &SecretString::from(PASSPHRASE),
        fast_kdf(),
    )
    .expect("create vault");
    v.import_extraction(&ex).expect("import");
    drop(v);
    dir
}

fn open(core: &Core, case: &Path) {
    core.vault_open(case, &SecretString::from(PASSPHRASE))
        .expect("open case");
}

fn code(e: &ApiError) -> ErrorCode {
    e.code
}

// ------------------------------------------------------------------ tests

#[test]
fn run_listens_saves_and_reports_progress() {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path();
    let case = build_case(root);
    let (core, rx) = new_core(root);
    let engine = Arc::new(FakeEngine::default());
    core.set_speech_test_hooks(Some(engine.clone()), None);

    // Nothing open: no counts, and no run.
    let status = core.transcribe_status();
    assert!(!status.enabled);
    assert!(
        status.model_present,
        "the stand-in engine counts as present"
    );
    assert_eq!(status.voice_notes_total, 0);
    assert_eq!(status.model_name, "Parakeet v3 (25 European languages)");
    assert_eq!(status.download_bytes, 670_576_784);
    assert!(!status.attribution.is_empty());
    assert_eq!(
        code(&core.transcribe_run().expect_err("no case")),
        ErrorCode::NoCaseOpen
    );

    open(&core, &case);
    let status = core.transcribe_status();
    assert_eq!(
        (status.voice_notes_total, status.voice_notes_transcribed),
        (3, 0),
        "three distinct recordings (one sent twice)"
    );
    let off = core.transcribe_run().expect_err("switch off");
    assert_eq!(code(&off), ErrorCode::InvalidInput);
    assert!(
        off.message.contains("Listen to voice notes and recordings"),
        "{}",
        off.message
    );

    assert!(core.transcribe_enable(true).expect("enable").enabled);
    let (done, progress) = run_to_end(&core, &rx);
    assert_eq!(done.transcribed, 2, "{done:?}");
    assert!(done.error.is_none(), "{done:?}");
    assert_eq!(done.failed.len(), 1);
    let failed = &done.failed[0];
    assert_eq!(failed.message_guid, "MSG-0002");
    assert_eq!(failed.sender_name, "You");
    assert!(failed.reason.contains("damaged"), "{}", failed.reason);
    assert!(
        !failed.reason.to_lowercase().contains("decode"),
        "plain words"
    );

    let words: Vec<&str> = progress.iter().map(|p| p.activity.as_str()).collect();
    assert_eq!(
        words,
        [
            "Getting the speech files ready",
            "Listening to voice note 1 of 3",
            "Listening to voice note 2 of 3",
            "Listening to voice note 2 of 3",
            "Listening to voice note 3 of 3",
            "Listening to voice note 3 of 3",
            "Listened to 3 voice notes",
        ]
    );
    assert_eq!(progress.last().map(|p| (p.done, p.total)), Some((3, 3)));
    assert!(progress.iter().all(|p| p.total == 3));

    let status = core.transcribe_status();
    assert_eq!(
        (status.voice_notes_total, status.voice_notes_transcribed),
        (3, 2)
    );

    // The transcript under Alex's voice note, with the notice beside it.
    let view = core
        .transcript_get(&sha256_bytes(ALEX_VOICE))
        .expect("get")
        .expect("saved");
    assert_eq!(view.text, "Pickup moved to six because of the dentist.");
    assert_eq!(view.segments.len(), 1);
    assert!(!view.incomplete);
    assert!(
        view.notice.contains("Machine transcript"),
        "{}",
        view.notice
    );
    assert!(view.notice.contains("fake-speech"), "{}", view.notice);
    // Upper-case hex finds it too; the damaged one has none; junk is refused.
    let upper = Sha256Hex(sha256_bytes(SAM_VOICE).0.to_ascii_uppercase());
    assert!(core.transcript_get(&upper).expect("get").is_some());
    assert!(
        core.transcript_get(&sha256_bytes(DAMAGED_VOICE))
            .expect("get")
            .is_none()
    );
    assert_eq!(
        code(
            &core
                .transcript_get(&Sha256Hex("not-a-fingerprint".into()))
                .expect_err("junk")
        ),
        ErrorCode::InvalidInput
    );

    // A second run only tries the one that failed.
    let calls = engine.calls.load(Ordering::SeqCst);
    let (done, progress) = run_to_end(&core, &rx);
    assert_eq!((done.transcribed, done.failed.len()), (0, 1));
    assert_eq!(engine.calls.load(Ordering::SeqCst), calls + 1);
    assert_eq!(
        progress.last().map(|p| p.activity.as_str()),
        Some("Listened to 1 voice note")
    );

    // The switch is remembered by the next start of the app.
    core.lock_case(LockReason::User);
    drop(core);
    let (again, _rx) = new_core(root);
    assert!(again.transcribe_status().enabled);
    assert!(
        !again.transcribe_status().model_present,
        "no speech files on disk without the stand-in"
    );
}

#[test]
fn stop_and_lock_keep_what_was_saved() {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path();
    let case = build_case(root);
    let (core, rx) = new_core(root);
    let engine = Arc::new(FakeEngine::default());
    core.set_speech_test_hooks(Some(engine.clone()), None);
    open(&core, &case);
    core.transcribe_enable(true).expect("enable");

    // Stop while Sam's note (the third) is being listened to.
    let reached = engine.hold_on("Riley");
    let job = core.transcribe_run().expect("start").job;
    reached.recv_timeout(WAIT).expect("reached the third note");
    let busy = core.transcribe_remove_model().expect_err("busy");
    assert_eq!(code(&busy), ErrorCode::Busy);
    let second = core.transcribe_run().expect_err("one run at a time");
    assert_eq!(code(&second), ErrorCode::Busy);
    core.job_cancel(&job);
    let (done, _) = wait_done(&rx, "transcribe-progress", "transcribe-done", &job);
    let done: TranscribeDone = serde_json::from_value(done).expect("done");
    assert_eq!(done.transcribed, 1);
    assert_eq!(done.failed.len(), 1);
    let error = done.error.expect("stopped");
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(error.message.contains("saved"), "{}", error.message);
    assert_eq!(core.transcribe_status().voice_notes_transcribed, 1);

    // Lock while it listens: the run ends with "locked", the case closes, nothing is lost.
    let reached = engine.hold_on("Riley");
    let job = core.transcribe_run().expect("start").job;
    reached.recv_timeout(WAIT).expect("reached Sam's note");
    core.lock_case(LockReason::User);
    let (done, _) = wait_done(&rx, "transcribe-progress", "transcribe-done", &job);
    let done: TranscribeDone = serde_json::from_value(done).expect("done");
    let error = done.error.expect("stopped by the lock");
    assert_eq!(error.code, ErrorCode::NoCaseOpen, "{error:?}");
    assert!(error.message.contains("locked"), "{}", error.message);
    assert_eq!(core.transcribe_status().voice_notes_total, 0, "locked");

    open(&core, &case);
    assert_eq!(core.transcribe_status().voice_notes_transcribed, 1);
    engine.release();
    let (done, _) = run_to_end(&core, &rx);
    assert_eq!((done.transcribed, done.failed.len()), (1, 1));
    assert!(done.error.is_none());
    assert_eq!(core.transcribe_status().voice_notes_transcribed, 2);
    // With the run over, the speech files may be removed again.
    core.transcribe_remove_model().expect("remove");
}

#[test]
fn library_transcribes_one_note_at_a_time_with_its_own_save() {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path();
    let case = build_case(root);
    let (core, _rx) = new_core(root);
    let engine = Arc::new(FakeEngine::default());
    core.set_speech_test_hooks(Some(engine.clone()), None);
    assert_eq!(
        code(&core.voice_notes_pending().expect_err("locked")),
        ErrorCode::NoCaseOpen
    );
    open(&core, &case);

    let notes = core.voice_notes_pending().expect("pending");
    let who: Vec<(&str, &str, bool)> = notes
        .iter()
        .map(|n| {
            (
                n.audio.message_guid.as_str(),
                n.sender_name.as_str(),
                n.from_me,
            )
        })
        .collect();
    assert_eq!(
        who,
        [
            ("MSG-0001", "Alex Example", false),
            ("MSG-0002", "You", true),
            ("MSG-0005", "sam@example.com", false),
        ],
        "oldest first, one per recording, names from the address book"
    );

    // Stopped before it starts: nothing happens.
    let loaded = core.load_speech_engine().expect("engine");
    let mut events: Vec<String> = Vec::new();
    let summary = core.transcribe_pending(
        loaded.as_ref(),
        &notes,
        &AtomicBool::new(true),
        &mut |_| events.push("event".into()),
        &mut save_in_vault,
    );
    assert_eq!(summary.transcribed, 0);
    assert_eq!(summary.stopped.map(|e| e.code), Some(ErrorCode::Cancelled));
    assert!(events.is_empty());

    // A save step that fails stops the run with its error; nothing else is saved.
    let refused = core.transcribe_voice_note(
        loaded.as_ref(),
        &notes[0],
        &AtomicBool::new(false),
        &mut |_: &mut Vault, _: &PendingVoiceNote, _: &Transcript| {
            Err(ApiError::internal("fictional checkpoint failure"))
        },
    );
    assert_eq!(
        refused.expect_err("save failed").message,
        "fictional checkpoint failure"
    );
    assert_eq!(core.transcribe_status().voice_notes_transcribed, 0);

    // The overnight run's own save: the transcript plus its own record, in order.
    let mut saved: Vec<(String, String)> = Vec::new();
    let mut save = |v: &mut Vault, note: &PendingVoiceNote, t: &Transcript| {
        save_in_vault(v, note, t)?;
        saved.push((note.audio.message_guid.clone(), t.text.clone()));
        Ok(())
    };
    let summary = core.transcribe_pending(
        loaded.as_ref(),
        &notes,
        &AtomicBool::new(false),
        &mut |e| {
            events.push(match e {
                VoiceNoteEvent::Started {
                    index,
                    total,
                    note,
                    activity,
                } => format!(
                    "start {index}/{total} {} {activity}",
                    note.audio.message_guid
                ),
                VoiceNoteEvent::Finished { index, failure, .. } => {
                    format!("end {index} {}", failure.map_or("saved", |_| "failed"))
                }
            })
        },
        &mut save,
    );
    assert_eq!(summary.transcribed, 2);
    assert!(summary.stopped.is_none());
    assert_eq!(summary.failed.len(), 1);
    assert_eq!(summary.failed[0].message_guid, "MSG-0002");
    assert_eq!(
        events,
        [
            "start 0/3 MSG-0001 Listening to voice note 1 of 3",
            "end 0 saved",
            "start 1/3 MSG-0002 Listening to voice note 2 of 3",
            "end 1 failed",
            "start 2/3 MSG-0005 Listening to voice note 3 of 3",
            "end 2 saved",
        ]
    );
    assert_eq!(
        saved,
        [
            (
                "MSG-0001".to_string(),
                "Pickup moved to six because of the dentist.".to_string()
            ),
            (
                "MSG-0005".to_string(),
                "Riley left the blue backpack at practice.".to_string()
            ),
        ]
    );
    let left: Vec<String> = core
        .voice_notes_pending()
        .expect("pending")
        .into_iter()
        .map(|n| n.audio.message_guid)
        .collect();
    assert_eq!(left, ["MSG-0002"]);
}

// ------------------------------------------------------------------ speech files

/// An HTTP/1.1 server for named files that honours `Range: bytes=N-`.
fn serve(files: BTreeMap<String, Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!(
        "http://127.0.0.1:{}",
        listener.local_addr().expect("addr").port()
    );
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut path = String::new();
            let mut from = 0usize;
            let mut first = true;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if first {
                    path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    first = false;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                    from = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                }
            }
            let name = path.trim_start_matches('/');
            let Some(data) = files.get(name) else {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            };
            let body = &data[from.min(data.len())..];
            let head = if from > 0 {
                format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    data.len() - 1,
                    data.len()
                )
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
            };
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
            let mut sink = [0u8; 1];
            let _ = stream.set_read_timeout(Some(Duration::from_millis(10)));
            let _ = stream.read(&mut sink);
        }
    });
    base
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Four small fictional "speech files" and a spec pointing at `base`. `wrong_sha` gives the
/// tokens file a fingerprint that does not match.
fn test_spec(
    base: &str,
    dir_name: &str,
    files: &BTreeMap<String, Vec<u8>>,
    wrong_sha: bool,
) -> &'static ModelSpec {
    let file = |name: &str| {
        let data = &files[name];
        let sha = if wrong_sha && name == "tokens.txt" {
            "0".repeat(64)
        } else {
            sha256_bytes(data).0
        };
        ModelFile {
            file_name: leak(name.to_string()),
            url: leak(format!("{base}/{name}")),
            size: data.len() as u64,
            sha256: leak(sha),
        }
    };
    Box::leak(Box::new(ModelSpec {
        id: "test-speech",
        name: "Test speech files",
        dir_name: leak(dir_name.to_string()),
        encoder: file("encoder.int8.onnx"),
        decoder: file("decoder.int8.onnx"),
        joiner: file("joiner.int8.onnx"),
        tokens: file("tokens.txt"),
        license: "CC-BY-4.0",
        attribution: "Fictional test files.",
        made_by: "a test",
    }))
}

fn speech_files() -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for (i, name) in [
        "encoder.int8.onnx",
        "decoder.int8.onnx",
        "joiner.int8.onnx",
        "tokens.txt",
    ]
    .iter()
    .enumerate()
    {
        let data: Vec<u8> = (0..(40_000 + i as u32 * 1_000))
            .map(|n| ((n * 7 + i as u32) % 251) as u8)
            .collect();
        files.insert((*name).to_string(), data);
    }
    files
}

#[test]
fn speech_files_download_import_and_remove() {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path();
    let case = build_case(root);
    let (core, rx) = new_core(root);
    let files = speech_files();
    let base = serve(files.clone());
    let spec = test_spec(&base, "test-speech", &files, false);
    core.set_speech_test_hooks(None, Some(spec));

    let status = core.transcribe_status();
    assert!(!status.model_present);
    assert_eq!(status.model_name, "Test speech files");
    assert_eq!(status.download_bytes, spec.total_size());
    open(&core, &case);
    core.transcribe_enable(true).expect("enable");
    assert_eq!(
        code(&core.transcribe_run().expect_err("no speech files")),
        ErrorCode::NotFound
    );

    // Download: progress up to the whole size, then present.
    let job = core.transcribe_download().expect("start").job;
    let (done, progress) = wait_done(
        &rx,
        "transcribe-download-progress",
        "transcribe-download-done",
        &job,
    );
    assert_eq!(done["ok"], true, "{done}");
    assert!(
        progress
            .iter()
            .all(|p| p["total_bytes"] == spec.total_size())
    );
    let dir = root.join("models").join("test-speech");
    for (name, data) in &files {
        assert_eq!(&fs::read(dir.join(name)).expect("downloaded"), data);
    }
    let status = core.transcribe_status();
    assert!(status.model_present);
    assert!(status.download.is_none());

    // Remove: gone, the folder too.
    core.transcribe_remove_model().expect("remove");
    assert!(!core.transcribe_status().model_present);
    assert!(!dir.exists());

    // Import from a folder she already has.
    let have = root.join("have");
    fs::create_dir_all(&have).expect("mkdir");
    for (name, data) in &files {
        if name != "joiner.int8.onnx" {
            fs::write(have.join(name), data).expect("write");
        }
    }
    let missing = core
        .transcribe_import_model(&have)
        .expect_err("one file missing");
    assert_eq!(code(&missing), ErrorCode::NotFound);
    assert!(
        missing.message.contains("joiner.int8.onnx"),
        "{}",
        missing.message
    );
    // Same size, other bytes: refused, nothing kept.
    let mut wrong = files["joiner.int8.onnx"].clone();
    wrong[0] ^= 0xff;
    fs::write(have.join("joiner.int8.onnx"), &wrong).expect("write");
    let refused = core
        .transcribe_import_model(&have)
        .expect_err("wrong bytes");
    assert_eq!(code(&refused), ErrorCode::InvalidInput, "{refused:?}");
    assert!(!core.transcribe_status().model_present);
    fs::write(have.join("joiner.int8.onnx"), &files["joiner.int8.onnx"]).expect("write");
    assert!(
        core.transcribe_import_model(&have)
            .expect("import")
            .model_present
    );
    assert_eq!(
        code(
            &core
                .transcribe_import_model(&root.join("nowhere"))
                .expect_err("no folder")
        ),
        ErrorCode::NotFound
    );
    core.transcribe_remove_model().expect("remove");

    // A download whose fingerprint does not match is refused and nothing is kept.
    let bad = test_spec(&base, "test-speech-bad", &files, true);
    core.set_speech_test_hooks(None, Some(bad));
    let job = core.transcribe_download().expect("start").job;
    let (done, _) = wait_done(
        &rx,
        "transcribe-download-progress",
        "transcribe-download-done",
        &job,
    );
    assert_eq!(done["ok"], false);
    assert_eq!(done["error"]["code"], "InvalidInput", "{done}");
    assert!(
        done["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("fingerprint"),
        "{done}"
    );
    assert!(!core.transcribe_status().model_present);
    assert!(
        !root
            .join("models")
            .join("test-speech-bad")
            .join("tokens.txt")
            .exists()
    );
}
