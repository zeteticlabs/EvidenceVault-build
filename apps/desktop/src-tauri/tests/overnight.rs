//! The overnight review driven through `Core` on a fictional case with a scripted model
//! (docs/OVERNIGHT.md section 8, "Done means"):
//!
//! - `whole_run_pause_crash_resume_lock_and_review`: plan, start, pause in the months, a
//!   simulated crash (the model panics, the run is left `Running`), resume without redoing a
//!   unit, wrong FLAGs dropped, the lock at the end, the morning review with Keep and Undo,
//!   metrics for both parents, Save a copy, a second run that copies the months, and the digest
//!   check (a changed `review_answers` row is reported by verify).
//! - `low_battery_pauses_and_heavy_jobs_wait`: battery under 20% pauses the run; while it runs,
//!   Ask, the speed check and a second run are refused with the overnight words, and the case
//!   does not auto-lock.
//! - `real_model_reads_one_month` (ignored, needs the Gemma 4 E4B file in `EV_MODEL`): one
//!   whole run on the real worker, with the speed check.
//!
//! Everything here is fictional: Alex Example, Jordan Sample, Sam and Riley, +1 555 01xx.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::America::Chicago;
use desktop::assistant::AskRequest;
use desktop::types::{
    LockReason, ModelKind, PatternDecision, PatternMetricsQuery, PowerStatus, RunState,
};
use desktop::{
    ApiResult, AssistantPick, BATTERY_LOW_REASON, BUSY_OVERNIGHT, Core, CoreOptions, Engines,
    ErrorCode, EventSink, MODELS_DISK_LOW_REASON, PAUSED_REASON, RealEngines, STOPPED_REASON,
    SpeechModel, SpeechPick, TextModel,
};
use local_llm::{GenStats, GenerateRequest, LlmError};
use vault_core::hash::sha256_bytes;
use vault_core::testkit::{fast_kdf, sample_document_import, sample_extraction, tamper};
use vault_core::{
    Attachment, KdfParams, Message, SecretString, Service, Transcript, TranscriptSegment, Vault,
};

const PASSPHRASE: &str = "fictional passphrase for Jordan Sample";
const ALEX: &str = "+15550100";
const CHAT: &str = "iMessage;-;+15550100";
const VOICE_BYTES: &[u8] = b"caff\x00\x01fictional voice note from Alex Example";
const VOICE_TEXT: &str = "Sam and Riley can stay with me this weekend if you want.";
const PAGE_TEXT: &str = "Practice moved to the north field on Saturday at nine.";
const THREAT: &str = "If you keep this up you won't see the kids again.";
const THREAT_QUOTE: &str = "you won't see the kids again";
const INSULT: &str = "You are always late, this is ridiculous.";
const INSULT_QUOTE: &str = "You are always late";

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

/// Waits for `event` (of `job` when given), returning its payload.
fn wait_for(rx: &Events, event: &str, job: Option<&str>) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (name, payload) = rx
            .recv_timeout(left)
            .unwrap_or_else(|_| panic!("no {event} event in time"));
        if name == event && job.is_none_or(|j| payload["job"] == j) {
            return payload;
        }
    }
}

fn core_in(root: &Path) -> (Arc<Core>, Events) {
    let (tx, rx) = channel();
    let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.backup_root = Some(root.join("Backup"));
    opts.ocr = false;
    opts.models_dir = root.join("models");
    let core = Core::new(opts, Arc::new(ChannelSink(Mutex::new(tx)))).expect("core");
    let mut s = core.settings();
    s.default_timezone = "America/Chicago".into();
    s.auto_lock_minutes = 5;
    core.settings_set(s).expect("settings");
    (core, rx)
}

// ------------------------------------------------------------------ fake engines

/// What the scripted model and the other fakes count and are told to do.
#[derive(Default)]
struct Script {
    month_calls: AtomicUsize,
    question_calls: AtomicUsize,
    speed_calls: AtomicUsize,
    transcribe_calls: AtomicUsize,
    picture_calls: AtomicUsize,
    /// The month call (1-based) that waits until the run is paused.
    block_month: Mutex<Option<usize>>,
    /// The month call (1-based) that panics (a simulated crash).
    panic_month: Mutex<Option<usize>>,
    /// Every model call waits until the run is paused.
    block_all: AtomicBool,
    /// Told when a call starts waiting.
    waiting: Mutex<Option<Sender<()>>>,
    /// Battery percent on battery power (`None`: on the charger).
    battery: Mutex<Option<u32>>,
    /// The next this-many month calls fail as if the AI helper's process died.
    month_errors: AtomicUsize,
    /// Every question and month call fails as if the AI helper's process died.
    model_always_dies: AtomicBool,
    /// The speech model never starts.
    speech_load_fails: AtomicBool,
    /// The speech files are not on the computer until a download works.
    speech_missing: AtomicBool,
    /// The next this-many downloads stop part way (the Wi-Fi dropped).
    download_failures: AtomicUsize,
    download_calls: AtomicUsize,
    /// Free space on the AI helper files' drive (`None`: plenty).
    models_free: Mutex<Option<u64>>,
}

impl Script {
    fn wait_for_cancel(&self, cancel: &AtomicBool) -> Result<GenStats, LlmError> {
        if let Some(tx) = self.waiting.lock().expect("lock").as_ref() {
            let _ = tx.send(());
        }
        let deadline = Instant::now() + Duration::from_secs(30);
        while !cancel.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "nobody paused the run");
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(LlmError::Cancelled)
    }
}

/// Takes one from a counter that is above zero; false when it is zero.
fn take_one(n: &AtomicUsize) -> bool {
    let mut cur = n.load(Ordering::SeqCst);
    while cur > 0 {
        match n.compare_exchange(cur, cur - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(now) => cur = now,
        }
    }
    false
}

struct FakeEngines(Arc<Script>);
struct FakeText(Arc<Script>);
struct FakeSpeech(Arc<Script>);

fn stats() -> GenStats {
    GenStats {
        tokens: 40,
        ms: 400,
        prompt_tokens: 1_000,
        prompt_ms: 900,
        cached_tokens: 0,
    }
}

/// `(label, date, sender, text)` of every item line in a month prompt.
fn month_items(system: &str) -> Vec<(String, String, String, String)> {
    let items = system.split("\nITEMS\n").nth(1).unwrap_or_default();
    let mut date = String::new();
    let mut out = Vec::new();
    for line in items.lines().skip(1) {
        if NaiveDate::parse_from_str(line, "%Y-%m-%d").is_ok() {
            date = line.to_string();
        } else if let Some(rest) = line.strip_prefix('[') {
            let (label, rest) = rest.split_once("] ").expect("label");
            // `HH:MM sender: text`, or `document: who: text`.
            let rest = rest.split_once(' ').map_or(rest, |(_, r)| r);
            let (sender, text) = rest.split_once(": ").expect("sender");
            out.push((
                label.to_string(),
                date.clone(),
                sender.to_string(),
                text.to_string(),
            ));
        }
    }
    out
}

/// What the scripted model writes for a month: two good NOTE lines' worth, one NOTE that labels
/// a person, a good FLAG for each parent and FLAGs with a wrong quote, sender and date.
fn month_answer(system: &str) -> String {
    let items = month_items(system);
    let mut out = Vec::new();
    if let Some((label, ..)) = items.first() {
        out.push(format!(
            "NOTE: Messages in this part were about pickups and the children [{label}]"
        ));
        out.push(format!("NOTE: Alex is a liar about the schedule [{label}]"));
    }
    for (label, date, sender, text) in &items {
        if text.contains(THREAT_QUOTE) {
            out.push(format!(
                "FLAG: Threats | [{label}] | {sender} | {date} | \"you will never see the children\""
            ));
            out.push(format!(
                "FLAG: Threats | [{label}] | You | {date} | \"{THREAT_QUOTE}\""
            ));
            out.push(format!(
                "FLAG: Threats | [{label}] | {sender} | 1999-01-01 | \"{THREAT_QUOTE}\""
            ));
            out.push(format!(
                "FLAG: Threats | [{label}] | {sender} | {date} | \"{THREAT_QUOTE}\""
            ));
        }
        if text.contains(INSULT_QUOTE) {
            out.push(format!(
                "FLAG: Insults | [{label}] | {sender} | {date} | \"{INSULT_QUOTE}\""
            ));
        }
        if text.contains("Who are you with") {
            // A label word in a category name and a one-word quote: both dropped.
            out.push(format!(
                "FLAG: Abusive | [{label}] | {sender} | {date} | \"Who are you with?\""
            ));
            out.push(format!(
                "FLAG: Monitoring | [{label}] | {sender} | {date} | \"Where\""
            ));
        }
    }
    out.join("\n")
}

/// A question answer citing the first evidence label (questions with no evidence fail the
/// check, as they would on the real model).
fn question_answer(system: &str) -> String {
    let label = system.split("[S").nth(1).and_then(|r| r.split_once(']'));
    match label {
        Some((n, _)) => format!(
            "**What the record shows**\n- Pickups and the children's schedule come up in the messages [S{n}]."
        ),
        None => "**What the record shows**\n- Nothing was found.".into(),
    }
}

impl TextModel for FakeText {
    fn generate(
        &self,
        req: &GenerateRequest,
        on_token: &mut dyn FnMut(&str),
        cancel: &AtomicBool,
    ) -> Result<GenStats, LlmError> {
        let s = &self.0;
        if s.block_all.load(Ordering::SeqCst) {
            return s.wait_for_cancel(cancel);
        }
        let died = || Err(LlmError::WorkerDied("the fake helper stopped".into()));
        if req.keep_prefix && s.model_always_dies.load(Ordering::SeqCst) {
            return died();
        }
        let text = if !req.keep_prefix {
            s.speed_calls.fetch_add(1, Ordering::SeqCst);
            "NOTE: Nothing to note.".to_string()
        } else if req.user == case_review::prompt::MONTH_USER {
            if take_one(&s.month_errors) {
                return died();
            }
            let n = s.month_calls.fetch_add(1, Ordering::SeqCst) + 1;
            if *s.panic_month.lock().expect("lock") == Some(n) {
                panic!("simulated crash in month call {n}");
            }
            if *s.block_month.lock().expect("lock") == Some(n) {
                return s.wait_for_cancel(cancel);
            }
            month_answer(&req.system)
        } else {
            s.question_calls.fetch_add(1, Ordering::SeqCst);
            question_answer(&req.system)
        };
        for piece in text.split_inclusive(' ') {
            on_token(piece);
        }
        Ok(stats())
    }
}

impl SpeechModel for FakeSpeech {
    fn model_id(&self) -> &str {
        "fake-speech"
    }

    fn transcribe(
        &self,
        _input: &transcribe::AudioInput,
        _cancel: &AtomicBool,
    ) -> Result<Transcript, transcribe::TranscribeError> {
        self.0.transcribe_calls.fetch_add(1, Ordering::SeqCst);
        Ok(Transcript {
            text: VOICE_TEXT.into(),
            language: Some("en".into()),
            segments: vec![TranscriptSegment {
                start_ms: 0,
                end_ms: 4_000,
                text: VOICE_TEXT.into(),
            }],
            engine: "fake-speech 1.0".into(),
            model_id: "fake-speech".into(),
            duration_ms: 4_000,
            created_utc: Utc::now(),
            incomplete: false,
        })
    }
}

impl Engines for FakeEngines {
    fn assistant(&self, _core: &Core) -> Result<AssistantPick, String> {
        Ok(AssistantPick {
            id: "fake-model".into(),
            name: "Fake helper".into(),
            bytes: 5_000_000_000,
            present: true,
            path: PathBuf::from("/nonexistent/fake-model.gguf"),
        })
    }

    fn speech(&self, _core: &Core) -> SpeechPick {
        SpeechPick {
            id: "fake-speech".into(),
            name: "Fake speech".into(),
            bytes: 700_000_000,
            present: !self.0.speech_missing.load(Ordering::SeqCst),
        }
    }

    fn download(
        &self,
        _core: &Core,
        _kind: ModelKind,
        _job: &str,
        _progress: &dyn Fn(u64, u64),
        _cancel: &Arc<AtomicBool>,
    ) -> ApiResult<()> {
        let s = &self.0;
        assert!(
            s.speech_missing.load(Ordering::SeqCst),
            "nothing to download: every file is present"
        );
        s.download_calls.fetch_add(1, Ordering::SeqCst);
        if take_one(&s.download_failures) {
            return Err(desktop::ApiError::new(
                ErrorCode::Io,
                "The connection was lost.",
            ));
        }
        s.speech_missing.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn load_text(
        &self,
        _core: &Core,
        _pick: &AssistantPick,
        _generation: u64,
    ) -> ApiResult<Arc<dyn TextModel>> {
        Ok(Arc::new(FakeText(Arc::clone(&self.0))))
    }

    fn load_speech(&self, _core: &Core) -> ApiResult<Arc<dyn SpeechModel>> {
        if self.0.speech_load_fails.load(Ordering::SeqCst) {
            return Err(desktop::ApiError::new(
                ErrorCode::Internal,
                "The speech model did not start.",
            ));
        }
        Ok(Arc::new(FakeSpeech(Arc::clone(&self.0))))
    }

    fn ocr_name(&self) -> Option<String> {
        Some("Fake reader".into())
    }

    fn read_picture(
        &self,
        _bytes: &[u8],
        _kind: &str,
        _pages: Option<u32>,
        _cancel: &AtomicBool,
    ) -> Result<String, String> {
        self.0.picture_calls.fetch_add(1, Ordering::SeqCst);
        Ok(PAGE_TEXT.into())
    }

    fn power(&self, _dir: Option<&Path>) -> PowerStatus {
        let battery = *self.0.battery.lock().expect("lock");
        PowerStatus {
            on_ac_power: Some(battery.is_none()),
            battery_percent: Some(battery.unwrap_or(100)),
            free_disk_bytes: Some(200_000_000_000),
            keep_awake_supported: true,
            models_free_disk_bytes: Some(
                self.0
                    .models_free
                    .lock()
                    .expect("lock")
                    .unwrap_or(200_000_000_000),
            ),
            ..PowerStatus::default()
        }
    }
}

// ------------------------------------------------------------------ fictional case

fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Chicago
        .with_ymd_and_hms(y, mo, d, h, mi, 0)
        .single()
        .expect("local time")
        .with_timezone(&Utc)
}

fn message(n: usize, from_alex: bool, at: DateTime<Utc>, text: Option<&str>) -> Message {
    Message {
        guid: format!("OVN-{n:03}"),
        source_rowid: n as i64,
        chat_guid: Some(CHAT.into()),
        sender: from_alex.then(|| ALEX.to_string()),
        is_from_me: !from_alex,
        service: Service::IMessage,
        sent_utc: at,
        delivered_utc: Some(at),
        read_utc: None,
        edited_utc: None,
        text: text.map(str::to_string),
        subject: None,
        edit_history: Vec::new(),
        unsent: false,
        unsent_parts: 0,
        unsent_utc: None,
        recently_deleted: false,
        deleted_utc: None,
        reply_to_guid: None,
        tapbacks: Vec::new(),
        attachment_guids: Vec::new(),
    }
}

/// April to June 2024 between Jordan Sample (her) and Alex Example about Sam and Riley: a
/// threat from Alex, a put-down from her, a voice note, a danger cue and a document picture
/// with no text yet. Returns `(case folder, guid of the threat, guid of the put-down)`.
fn build_case(root: &Path) -> (PathBuf, String, String) {
    let dir = root.join("Cases").join("Sample v Example");
    fs::create_dir_all(root.join("Cases")).expect("mkdir");
    let mut v = Vault::create_with_params(
        &dir,
        "Sample v. Example (fictional)",
        &SecretString::from(PASSPHRASE),
        fast_kdf(),
    )
    .expect("create vault");

    let lines: Vec<(bool, DateTime<Utc>, Option<&str>)> = vec![
        (
            true,
            local(2024, 4, 5, 17, 0),
            Some("Pickup is at 6 on Friday for Sam and Riley."),
        ),
        (
            false,
            local(2024, 4, 5, 17, 10),
            Some("Confirmed, they will be ready at 6."),
        ),
        (true, local(2024, 4, 12, 21, 30), Some(THREAT)),
        (
            false,
            local(2024, 4, 12, 21, 45),
            Some("Please keep messages to the schedule."),
        ),
        (true, local(2024, 4, 20, 9, 0), None),
        (
            true,
            local(2024, 5, 3, 18, 20),
            Some("Running late, be there at 7."),
        ),
        (false, local(2024, 5, 3, 18, 40), Some(INSULT)),
        (
            true,
            local(2024, 5, 10, 10, 0),
            Some("Riley said her arm got hurt at practice, can you check it?"),
        ),
        (
            true,
            local(2024, 6, 7, 17, 0),
            Some("Leaving now, see you at 6."),
        ),
        (false, local(2024, 6, 7, 18, 5), Some("Got them, thanks.")),
        (
            true,
            local(2024, 6, 14, 23, 30),
            Some("Where are you right now? Who are you with?"),
        ),
    ];
    let mut messages: Vec<Message> = lines
        .iter()
        .enumerate()
        .map(|(i, (alex, at, text))| message(i + 1, *alex, *at, *text))
        .collect();
    let voice_guid = messages[4].guid.clone();
    messages[4].attachment_guids = vec!["ATT-VOICE".into()];

    let seed = root.join("seed");
    let mut ex = sample_extraction(&seed, "rec-overnight-1");
    ex.chats.retain(|c| !c.is_group);
    ex.messages = messages;
    let voice_path = seed.join("Audio Message.caf");
    fs::write(&voice_path, VOICE_BYTES).expect("write voice note");
    ex.attachments = vec![Attachment {
        guid: "ATT-VOICE".into(),
        message_guid: voice_guid,
        device_path: Some("~/Library/SMS/Attachments/ef/33/ATT-VOICE/Audio Message.caf".into()),
        transfer_name: Some("Audio Message.caf".into()),
        mime_type: Some("audio/x-caf".into()),
        uti: Some("com.apple.coreaudio-format".into()),
        size_bytes: Some(VOICE_BYTES.len() as u64),
        sha256: Some(sha256_bytes(VOICE_BYTES)),
        local_path: Some(voice_path),
        rendition: None,
        missing: false,
    }];
    v.import_extraction(&ex).expect("import messages");

    let mut docs = sample_document_import(&root.join("seed-docs"), "rec-overnight-2");
    docs.documents.retain(|d| d.id == "DOC-SHOT");
    for d in &mut docs.documents {
        d.text = None;
        d.text_method = vault_core::TextMethod::None;
        d.document_date_utc = Some(local(2024, 5, 15, 12, 0));
    }
    v.import_documents(&docs).expect("import documents");
    (dir, "OVN-003".into(), "OVN-007".into())
}

fn open(core: &Core, dir: &Path) {
    core.vault_open(dir, &SecretString::from(PASSPHRASE))
        .expect("open case");
}

fn status_state(core: &Core) -> (RunState, Option<String>) {
    let run = core.overnight_status().expect("status").run.expect("a run");
    (run.state, run.stop_reason)
}

// ------------------------------------------------------------------ the whole run

#[test]
fn whole_run_pause_crash_resume_lock_and_review() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, threat_guid, insult_guid) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    open(&core, &dir);

    // The plan: 3 months of 1 batch, 1 voice note, 1 document picture, 8 questions.
    let plan = core.overnight_plan().expect("plan");
    assert_eq!(plan.counts.messages, 11);
    assert_eq!(plan.counts.months, 3);
    assert_eq!(plan.counts.batches, 3);
    assert_eq!(plan.counts.voice_notes_to_transcribe, 1);
    assert_eq!(plan.counts.documents_to_read, 1);
    assert_eq!(plan.counts.questions, 8);
    assert!(plan.estimate.low_s > 0.0 && plan.estimate.low_s < plan.estimate.high_s);
    assert!(
        plan.needs
            .iter()
            .all(|n| n.state != desktop::types::NeedState::NotYet)
    );
    assert!(plan.unfinished.is_none() && plan.last_finished.is_none());

    // 1. Start; pause while the second month is being read.
    *script.block_month.lock().expect("lock") = Some(2);
    let (tx, waiting) = channel();
    *script.waiting.lock().expect("lock") = Some(tx);
    let job = core.overnight_start(false).expect("start").job;
    waiting
        .recv_timeout(Duration::from_secs(60))
        .expect("second month reached");
    assert_eq!(
        core.overnight_status().expect("status").job.as_deref(),
        Some(job.as_str())
    );
    core.overnight_pause();
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Paused");
    assert_eq!(done["stop_reason"], PAUSED_REASON);
    assert_eq!(done["locks_now"], false);
    assert_eq!(status_state(&core).0, RunState::Paused);
    assert!(core.open_case().is_some(), "a pause does not lock");
    // Stages 1 to 4 are done: the speed check, the picture, the voice note, the questions.
    assert_eq!(script.speed_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        script.picture_calls.load(Ordering::SeqCst),
        2,
        "speed page + document"
    );
    assert_eq!(
        script.transcribe_calls.load(Ordering::SeqCst),
        4,
        "3 speed clips + note"
    );
    assert_eq!(script.question_calls.load(Ordering::SeqCst), 8);
    assert_eq!(script.month_calls.load(Ordering::SeqCst), 2);
    // A partial review is there to read.
    let partial = core.review_get().expect("review").expect("partial review");
    assert!(partial.partial.is_some());
    // The steps it finished still read "Done" (not "Skipped") while it is paused.
    let paused_plan = core.overnight_plan().expect("plan");
    for s in &paused_plan.stages[..4] {
        assert_eq!(s.state, desktop::types::StageState::Done, "{s:?}");
    }

    // 2. Continue; the model crashes on the next month call. The run is left Running and
    // reads as stopped.
    *script.block_month.lock().expect("lock") = None;
    *script.panic_month.lock().expect("lock") = Some(3);
    let job = core.overnight_start(false).expect("continue").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Failed");
    let (state, reason) = status_state(&core);
    assert_eq!(state, RunState::Stopped);
    assert_eq!(reason.as_deref(), Some(STOPPED_REASON));
    let plan = core.overnight_plan().expect("plan");
    assert_eq!(
        plan.unfinished.as_ref().map(|u| u.state),
        Some(RunState::Stopped)
    );
    // Case home names the step it stopped at (stage 5), not the first one.
    assert_eq!(
        plan.unfinished.as_ref().map(|u| u.stage_number),
        Some(5),
        "{:?}",
        plan.unfinished
    );
    assert_eq!(script.month_calls.load(Ordering::SeqCst), 3);

    // 3. Continue again: nothing done is done again, and the case locks at the end.
    *script.panic_month.lock().expect("lock") = None;
    let job = core.overnight_start(false).expect("continue").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    assert_eq!(done["locks_now"], true);
    assert!(done["changes"].as_array().is_some_and(|c| !c.is_empty()));
    let locked = wait_for(&rx, "locked", None);
    assert_eq!(locked["reason"], "OvernightDone");
    assert!(core.open_case().is_none(), "locked after the run");
    assert_eq!(
        script.month_calls.load(Ordering::SeqCst),
        3 + 2,
        "batches + the paused call + the crashed call"
    );
    assert_eq!(script.question_calls.load(Ordering::SeqCst), 8);
    assert_eq!(script.transcribe_calls.load(Ordering::SeqCst), 4);
    assert_eq!(script.picture_calls.load(Ordering::SeqCst), 2);
    assert_eq!(script.speed_calls.load(Ordering::SeqCst), 1);

    // 4. The morning review.
    open(&core, &dir);
    let home = core.case_overview().expect("home");
    assert_eq!(
        home.overnight.as_ref().map(|r| r.state),
        Some(RunState::Finished)
    );
    let review = core.review_get().expect("review").expect("a review");
    assert!(review.partial.is_none());
    assert!(review.safety, "a danger cue shows the safety block");
    assert!(!review.safety_block.is_empty());
    assert_eq!(review.months.len(), 3);
    assert_eq!(review.voice_notes.transcribed, 1);
    assert!(!review.answers.is_empty());
    for m in &review.months {
        for n in &m.notes {
            assert!(!n.text.contains("liar"), "label word dropped: {}", n.text);
        }
    }
    assert!(review.left_out_note.is_some(), "dropped lines are counted");
    // Only the two checked FLAGs: one from each parent.
    let cands = &review.patterns.candidates;
    assert_eq!(cands.len(), 2, "{cands:#?}");
    let threat = cands
        .iter()
        .find(|c| c.message_guid == threat_guid)
        .expect("threat");
    assert_eq!(threat.quote, THREAT_QUOTE);
    assert!(!threat.from_me);
    let insult = cands
        .iter()
        .find(|c| c.message_guid == insult_guid)
        .expect("put-down");
    assert!(insult.from_me);
    assert_eq!(insult.sender_name, "You");

    // Keep tags the message; Undo takes the tag away again.
    let kept = core
        .review_decide(&threat.id, PatternDecision::Keep)
        .expect("keep");
    assert_eq!(kept.state, case_review::CandidateState::Kept);
    assert!(
        core.tags_for(&threat_guid)
            .expect("tags")
            .contains(&"Threats".to_string())
    );
    core.review_decide(&threat.id, PatternDecision::Undo)
        .expect("undo");
    assert!(
        !core
            .tags_for(&threat_guid)
            .expect("tags")
            .contains(&"Threats".to_string())
    );
    core.review_decide(&threat.id, PatternDecision::Keep)
        .expect("keep");
    // Her own message kept: tagged for her lawyer, never with a category name.
    core.review_decide(&insult.id, PatternDecision::Keep)
        .expect("keep her own");
    let own_tags = core.tags_for(&insult_guid).expect("tags");
    assert!(
        own_tags.contains(&case_review::OWN_KEEP_TAG.to_string()),
        "{own_tags:?}"
    );
    assert!(
        !own_tags.iter().any(|t| t.starts_with("Insults")),
        "{own_tags:?}"
    );
    core.review_decide(&insult.id, PatternDecision::Undo)
        .expect("undo");
    core.review_decide(&insult.id, PatternDecision::NotRelevant)
        .expect("not relevant");

    // Metrics for both parents.
    let metrics = core
        .patterns_metrics(PatternMetricsQuery::default())
        .expect("metrics");
    assert!(metrics.people.iter().any(|p| p.is_me));
    assert!(metrics.people.iter().any(|p| p.key == ALEX));
    let total = |key: &str| {
        metrics
            .totals
            .iter()
            .find(|t| t.person == key)
            .unwrap_or_else(|| panic!("totals for {key}"))
    };
    assert_eq!(total("me").messages, 4);
    assert_eq!(total(ALEX).messages, 7);
    assert_eq!(total(ALEX).late_night, 1);
    assert_eq!(
        total(ALEX)
            .kept
            .get(&case_review::PatternCategoryId::Threats)
            .copied(),
        Some(1)
    );

    // Save a copy, twice: never overwritten.
    let out = tmp.path().join("copies");
    fs::create_dir_all(&out).expect("mkdir");
    let a = core.review_save_copy(&out).expect("copy");
    let b = core.review_save_copy(&out).expect("copy again");
    assert_ne!(a, b);
    assert!(Path::new(&a).is_file() && Path::new(&b).is_file());
    assert!(b.contains(" (2)"), "{b}");

    // 5. A fresh run copies the unchanged months instead of reading them again.
    let plan = core.overnight_plan().expect("plan");
    assert_eq!(plan.counts.batches, 0, "every month can be copied");
    let job = core.overnight_start(true).expect("fresh").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    wait_for(&rx, "locked", None);
    assert_eq!(
        script.month_calls.load(Ordering::SeqCst),
        5,
        "months copied"
    );
    assert_eq!(script.question_calls.load(Ordering::SeqCst), 16);
    open(&core, &dir);
    let again = core.review_get().expect("review").expect("a review");
    assert_eq!(again.months.len(), 3);
    assert_eq!(again.patterns.candidates.len(), 2);
    assert!(core.vault_verify().expect("verify").ok);
    core.lock_case(LockReason::User);

    // 6. The digests: a changed answer row is reported by verify.
    let v = Vault::open(&dir, &SecretString::from(PASSPHRASE)).expect("open vault");
    assert!(v.verify().expect("verify").is_ok());
    tamper(
        &v,
        "UPDATE review_answers SET text = text || ' (changed)' WHERE rowid = \
         (SELECT min(rowid) FROM review_answers)",
    );
    let report = v.verify().expect("verify");
    assert!(!report.is_ok());
    assert!(
        report
            .review_rows_altered
            .iter()
            .any(|r| r.starts_with("review_answers/")),
        "{:?}",
        report.review_rows_altered
    );
}

// ------------------------------------------------------------------ battery and busy

#[test]
fn low_battery_pauses_and_heavy_jobs_wait() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    script.block_all.store(true, Ordering::SeqCst);
    let (tx, waiting) = channel();
    *script.waiting.lock().expect("lock") = Some(tx);
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    open(&core, &dir);

    // While it runs: one heavy job at a time, in the overnight words, and no auto-lock.
    let job = core.overnight_start(false).expect("start").job;
    waiting
        .recv_timeout(Duration::from_secs(60))
        .expect("model reached");
    let busy = core
        .assistant_ask(AskRequest {
            starter: Some("timeline".into()),
            ..AskRequest::default()
        })
        .expect_err("ask refused");
    assert_eq!(busy.code, ErrorCode::Busy);
    assert_eq!(busy.message, BUSY_OVERNIGHT);
    let busy = core.speed_test_run().expect_err("speed check refused");
    assert_eq!(busy.message, BUSY_OVERNIGHT);
    let busy = core.overnight_start(false).expect_err("second run refused");
    assert_eq!(busy.code, ErrorCode::Busy);
    assert!(!core.check_idle(Instant::now() + Duration::from_secs(24 * 3600)));
    assert!(core.open_case().is_some());

    core.overnight_pause();
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["stop_reason"], PAUSED_REASON);

    // Continued on battery at 12%: the heartbeat's first power reading pauses it.
    *script.battery.lock().expect("lock") = Some(12);
    let job = core.overnight_start(false).expect("continue").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Paused");
    assert_eq!(done["stop_reason"], BATTERY_LOW_REASON);
    let (state, reason) = status_state(&core);
    assert_eq!(state, RunState::Paused);
    assert_eq!(reason.as_deref(), Some(BATTERY_LOW_REASON));
    // Nothing is running now (the job ends just after its event): it may lock when idle again.
    let deadline = Instant::now() + Duration::from_secs(10);
    while core.jobs_running() {
        assert!(Instant::now() < deadline, "the job ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(core.check_idle(Instant::now() + Duration::from_secs(24 * 3600)));
}

// ------------------------------------------------------------------ the real model

/// The real AI helper (worker process and model file) with the fake speech model and page
/// reader (the speech files may not be on this computer).
struct RealText(FakeEngines);

impl Engines for RealText {
    fn assistant(&self, core: &Core) -> Result<AssistantPick, String> {
        RealEngines.assistant(core)
    }
    fn speech(&self, core: &Core) -> SpeechPick {
        self.0.speech(core)
    }
    fn download(
        &self,
        core: &Core,
        kind: ModelKind,
        job: &str,
        progress: &dyn Fn(u64, u64),
        cancel: &Arc<AtomicBool>,
    ) -> ApiResult<()> {
        self.0.download(core, kind, job, progress, cancel)
    }
    fn load_text(
        &self,
        core: &Core,
        pick: &AssistantPick,
        generation: u64,
    ) -> ApiResult<Arc<dyn TextModel>> {
        RealEngines.load_text(core, pick, generation)
    }
    fn load_speech(&self, core: &Core) -> ApiResult<Arc<dyn SpeechModel>> {
        self.0.load_speech(core)
    }
    fn ocr_name(&self) -> Option<String> {
        self.0.ocr_name()
    }
    fn read_picture(
        &self,
        bytes: &[u8],
        kind: &str,
        pages: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        self.0.read_picture(bytes, kind, pages, cancel)
    }
    fn power(&self, dir: Option<&Path>) -> PowerStatus {
        RealEngines.power(dir)
    }
}

/// One whole run on the real model and worker, with the speed check (speech and page reading
/// faked). `EV_MODEL=/path/gemma-4-E4B_q4_0-it.gguf cargo test -p evidence-vault-desktop
/// --all-features --test overnight -- --ignored --nocapture`
#[test]
#[ignore = "needs the Gemma 4 E4B model file (EV_MODEL)"]
fn real_model_reads_one_month() {
    let model = PathBuf::from(std::env::var_os("EV_MODEL").expect("EV_MODEL"));
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (tx, rx) = channel();
    let mut opts = CoreOptions::new(tmp.path().join("config"), tmp.path().join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.ocr = false;
    opts.models_dir = tmp.path().join("models");
    opts.worker_exe = Some(PathBuf::from(env!("CARGO_BIN_EXE_evidence-vault")));
    let core = Core::new(opts, Arc::new(ChannelSink(Mutex::new(tx)))).expect("core");
    let mut s = core.settings();
    s.default_timezone = "America/Chicago".into();
    core.settings_set(s).expect("settings");
    let linked = tmp.path().join("chosen").join("model.gguf");
    fs::create_dir_all(linked.parent().expect("parent")).expect("mkdir");
    fs::hard_link(&model, &linked).expect("hard link");
    let opt = core.assistant_import_model(&linked).expect("import");
    core.assistant_acknowledge_notice().expect("ack");
    core.assistant_set_active(&opt.id).expect("active");
    core.set_overnight_engines(Arc::new(RealText(FakeEngines(Arc::new(Script::default())))));
    open(&core, &dir);
    let plan = core.overnight_plan().expect("plan");
    eprintln!(
        "plan: {:?}, estimate {:.0}-{:.0} s",
        plan.counts, plan.estimate.low_s, plan.estimate.high_s
    );
    let started = Instant::now();
    let job = core.overnight_start(false).expect("start").job;
    let deadline = Instant::now() + Duration::from_secs(3600);
    let done = loop {
        let (name, payload) = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("event");
        if name == "overnight-progress" {
            eprintln!(
                "{:>6.0} s  {:.2}  {}",
                started.elapsed().as_secs_f64(),
                payload["fraction"].as_f64().unwrap_or(0.0),
                payload["activity"].as_str().unwrap_or("")
            );
        }
        if name == "overnight-done" && payload["job"] == job.as_str() {
            break payload;
        }
    };
    eprintln!("done in {:.0} s: {done}", started.elapsed().as_secs_f64());
    assert_eq!(done["outcome"], "Finished", "{done}");
    open(&core, &dir);
    let review = core.review_get().expect("review").expect("a review");
    assert_eq!(review.months.len(), 3);
    for m in &review.months {
        for n in &m.notes {
            eprintln!("{} note: {}", m.month, n.text);
        }
    }
    for c in &review.patterns.candidates {
        eprintln!("{:?} {}: {}", c.category, c.sender_name, c.quote);
    }
    eprintln!("left out: {:?}", review.left_out_note);
    eprintln!("speed: {:?}", core.overnight_plan().expect("plan").speed);
}

// ------------------------------------------------------------------ failures in the night

/// A case whose stored document picture is gone (a cloud-only file, an antivirus took it).
fn lose_document_picture(dir: &Path) {
    let keep = format!("{}.bin", sha256_bytes(VOICE_BYTES).0);
    for e in fs::read_dir(dir.join("blobs")).expect("blobs") {
        let p = e.expect("entry").path();
        if p.file_name().and_then(|n| n.to_str()) != Some(keep.as_str()) {
            fs::remove_file(&p).expect("remove blob");
        }
    }
}

fn quick_retries(core: &Core) {
    core.set_overnight_retry_waits(
        vec![Duration::from_millis(1); 3],
        vec![Duration::from_millis(1); 2],
    );
}

#[test]
fn a_dropped_download_a_helper_crash_and_a_lost_picture_do_not_end_the_night() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    lose_document_picture(&dir);
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    script.speech_missing.store(true, Ordering::SeqCst);
    script.download_failures.store(2, Ordering::SeqCst);
    script.month_errors.store(1, Ordering::SeqCst);
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    quick_retries(&core);
    open(&core, &dir);

    let job = core.overnight_start(false).expect("start").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    // The download stopped twice and picked up again; the month that crashed the helper was
    // sent again to a new one.
    assert_eq!(script.download_calls.load(Ordering::SeqCst), 3);
    assert_eq!(script.month_calls.load(Ordering::SeqCst), 3);
    wait_for(&rx, "locked", None);
    open(&core, &dir);
    let review = core.review_get().expect("review").expect("a review");
    assert_eq!(review.months.len(), 3);
    assert_eq!(review.voice_notes.transcribed, 1);
    assert!(
        review.checks.iter().any(|c| c
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("stored copy"))),
        "{:#?}",
        review.checks
    );
}

#[test]
fn a_download_that_would_not_fit_pauses_before_it_starts() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    script.speech_missing.store(true, Ordering::SeqCst);
    // 300 MB free on C: for 700 MB of speech files.
    *script.models_free.lock().expect("lock") = Some(300_000_000);
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    quick_retries(&core);
    open(&core, &dir);

    let job = core.overnight_start(false).expect("start").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Paused", "{done}");
    let reason = done["stop_reason"].as_str().unwrap_or_default().to_string();
    assert!(
        reason.contains("usually C:") && reason.contains("press Continue"),
        "{reason}"
    );
    assert_eq!(
        script.download_calls.load(Ordering::SeqCst),
        0,
        "no download was tried"
    );

    // Space freed: Continue downloads and finishes the night.
    *script.models_free.lock().expect("lock") = None;
    let job = core.overnight_start(false).expect("continue").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    assert_eq!(script.download_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_full_models_drive_pauses_the_night() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    // Every file is present; the drive they sit on fills up during the night.
    *script.models_free.lock().expect("lock") = Some(100_000_000);
    script.block_all.store(true, Ordering::SeqCst);
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    open(&core, &dir);

    let job = core.overnight_start(false).expect("start").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Paused", "{done}");
    assert_eq!(done["stop_reason"], MODELS_DISK_LOW_REASON);
}

#[test]
fn a_helper_that_keeps_failing_skips_its_steps_and_the_rest_finishes() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    script.model_always_dies.store(true, Ordering::SeqCst);
    script.speech_load_fails.store(true, Ordering::SeqCst);
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    quick_retries(&core);
    open(&core, &dir);

    let job = core.overnight_start(false).expect("start").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    let changes = done["changes"].to_string();
    assert!(
        changes.contains("Run the review again tonight"),
        "{changes}"
    );
    // The document picture was still read.
    assert!(script.picture_calls.load(Ordering::SeqCst) >= 1);
    wait_for(&rx, "locked", None);
    open(&core, &dir);
    let review = core.review_get().expect("review").expect("a review");
    assert_eq!(review.voice_notes.transcribed, 0);
    // No AI text, but the case's own words ("hurt") still show the safety block.
    assert!(
        review.safety,
        "danger cues show the safety block without the AI"
    );
    assert!(!review.safety_block.is_empty());
}

#[test]
fn a_part_that_crashes_the_app_twice_is_skipped_on_the_next_continue() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    open(&core, &dir);

    for crash in [1, 2] {
        *script.panic_month.lock().expect("lock") = Some(crash);
        let job = core.overnight_start(false).expect("start").job;
        let done = wait_for(&rx, "overnight-done", Some(&job));
        assert_eq!(done["outcome"], "Failed", "{done}");
    }
    *script.panic_month.lock().expect("lock") = None;
    let job = core.overnight_start(false).expect("continue").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    // The first month was tried twice and then left out; the other two were read.
    assert_eq!(script.month_calls.load(Ordering::SeqCst), 2 + 2);
    wait_for(&rx, "locked", None);
    open(&core, &dir);
    let review = core.review_get().expect("review").expect("a review");
    assert!(
        review.checks.iter().any(|c| c
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("stopped each time"))),
        "{:#?}",
        review.checks
    );
}

// ------------------------------------------------------------------ recordings

/// Two voices in every recording (stand-in for the speaker files; no model runs).
struct TwoVoices;

impl desktop::recordings::SpeakerEngine for TwoVoices {
    fn diarize(
        &self,
        _: &transcribe::Audio,
        _: &AtomicBool,
    ) -> Result<transcribe::Diarization, transcribe::TranscribeError> {
        let span = |start_ms, end_ms, voice| vault_core::VoiceSpan {
            start_ms,
            end_ms,
            voice,
        };
        let voice = |voice, speech_ms, centroid: Vec<f32>| vault_core::SeparatedVoice {
            voice,
            speech_ms,
            centroid,
            clips: Vec::new(),
        };
        Ok(transcribe::Diarization {
            spans: vec![span(0, 2_000, 1), span(2_000, 4_500, 2)],
            voices: vec![
                voice(1, 2_000, vec![1.0, 0.0, 0.0]),
                voice(2, 2_500, vec![0.0, 1.0, 0.0]),
            ],
        })
    }
}

#[test]
fn recordings_are_listened_to_overnight_one_unit_each() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (dir, ..) = build_case(tmp.path());
    let (core, rx) = core_in(tmp.path());
    let script = Arc::new(Script::default());
    core.set_overnight_engines(Arc::new(FakeEngines(Arc::clone(&script))));
    open(&core, &dir);

    // A 4.5 s fictional recording (a tone), added as a file.
    let samples: Vec<f32> = (0..72_000)
        .map(|i| (i as f32 * 220.0 * std::f32::consts::TAU / 16_000.0).sin() * 0.2)
        .collect();
    let file = tmp.path().join("20240607 180000.wav");
    fs::write(&file, transcribe::wav_bytes(&samples)).expect("write recording");
    let job = core
        .recordings_add(vec![file.display().to_string()])
        .expect("add")
        .job;
    let done = wait_for(&rx, "recordings-add-done", Some(&job));
    assert!(done["error"].is_null(), "{done}");
    let rec = core.recordings_list().expect("list")[0].id.clone();

    // Only a recording waits and the speaker files are missing: the plan she agrees to shows
    // their download (size, disk check and the online notice follow from it).
    let plan = core.overnight_plan().expect("plan");
    let speech = plan
        .downloads
        .iter()
        .find(|d| d.kind == desktop::types::ModelKind::Speech)
        .expect("a speech download for the recording");
    assert!(!speech.present);
    assert_eq!(speech.bytes, transcribe::SPEAKER_MODELS.total_size());
    assert!(plan.download_bytes >= transcribe::SPEAKER_MODELS.total_size());
    core.set_speaker_test_engine(Some(Arc::new(TwoVoices)));

    let job = core.overnight_start(false).expect("start").job;
    let done = wait_for(&rx, "overnight-done", Some(&job));
    assert_eq!(done["outcome"], "Finished", "{done}");
    let changes = done["changes"].to_string();
    assert!(changes.contains("Listened to 1 recording"), "{changes}");
    wait_for(&rx, "locked", None);
    open(&core, &dir);
    let review = core.review_get().expect("review").expect("a review");
    assert_eq!(review.recordings.listened, 1);
    assert_eq!(review.recordings.awaiting_names.len(), 1);
    let detail = core.recording_get(&rec).expect("recording");
    assert!(!detail.turns.is_empty());
    // The stand-in speech has no word times, so its one sentence goes to one voice.
    let card = core.speaker_card(&rec).expect("card");
    assert!(card.separated && card.voices.len() == 2);
}
