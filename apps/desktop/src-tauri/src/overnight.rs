//! The overnight case review (docs/OVERNIGHT.md section 2): one job that reads the whole case on
//! this computer and leaves a morning review in the vault.
//!
//! - Six stages, each made of units (a model file, a document, a voice note, a starter
//!   question, one batch of one month, the review). Each unit's results and its
//!   `review_units` row are written in one vault transaction, so a run picks up where it
//!   stopped (pause, lock, crash, power loss) without redoing a unit.
//! - The models run where they always do: the AI helper in the worker process (which never
//!   holds the vault key and is killed on every lock), speech in this process, page pictures
//!   through the platform OCR. [`Engines`] is the seam: tests drive a whole run with a scripted
//!   model behind it.
//! - While it runs the computer is kept awake ([`crate::power::KeepAwake`]) and auto-lock waits
//!   (any running job holds it off). A finished run locks the case (`LockReason::OvernightDone`).
//! - The morning review is put together by code from checked rows (`case_review::assemble`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use case_assistant::{
    APP_NAME, AskInput, CPU_EVIDENCE_TOKENS, Evidence, EvidenceKind, gather, items_block,
    system_prompt, verify,
};
use case_review::prompt::{
    MONTH_MAX_TOKENS, MONTH_TEMPERATURE, MONTH_USER, OVERNIGHT_N_CTX, QUESTION_MAX_TOKENS,
    QUESTION_TEMPERATURE,
};
use case_review::{
    AssembleInput, Batch, CaseText, DEFAULT_SPEED, DocItem, MonthInput, MonthPlan, RecordingText,
    RecordingTurnText, ReviewRecordings, WorkLeft, assemble, batch_count, check_batch, estimate,
    month_label, month_system_prompt, plan_months, render_items, time_left, work_seconds,
};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use local_llm::{GenStats, GenerateRequest, LlmError, WorkerHandle};
use serde::{Deserialize, Serialize};
use vault_core::{
    AudioAttachment, AudioNote, CandidateDecision, DocumentNeedingText, DocumentQuery,
    ReviewAnswerRow, ReviewMessage, ReviewMonthRow, ReviewRow, ReviewRun, ReviewUnit, Transcript,
    UnitSave, UnitState, Vault,
};
use zeroize::Zeroize;

use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::power::{KeepAwake, keep_awake_supported, power_status};
use crate::types::{
    CandidateState, CheckKind, DurationRange, JobStarted, ModelFileNeed, ModelKind, MorningReview,
    NeedId, NeedState, OvernightCounts, OvernightDone, OvernightNeed, OvernightOutcome,
    OvernightPlan, OvernightProgress, OvernightRunInfo, OvernightStage, OvernightStageId,
    OvernightStatus, PatternCandidate, PatternCategoryId, PatternDecision, PatternMetrics,
    PatternMetricsQuery, PowerStatus, ReviewAnswer, ReviewAnswerSource, ReviewCheck, ReviewNote,
    ReviewVoiceNotes, RunState, SpeedProfile, StageState, VoiceNoteItem,
};
use crate::util::{lock, parse_tz};

// ------------------------------------------------------------------ words

/// Busy words while a run is going.
pub const BUSY_OVERNIGHT: &str =
    "Your overnight review is running. Pause it first, or wait for it to finish.";
/// Always on the running card.
pub const LOCK_NOTE: &str = "Your case file will lock itself when this finishes.";
/// Stop reason of a run left `Running` by a crash, a power cut or a forced quit.
pub const STOPPED_REASON: &str = "The app or the computer stopped before it finished.";
/// Stop reason of a run stopped by a lock.
pub const LOCKED_REASON: &str = "The case was locked.";
/// Stop reason when she paused it.
pub const PAUSED_REASON: &str = "You paused it.";
/// Stop reason when the battery ran low.
pub const BATTERY_LOW_REASON: &str =
    "Paused because the battery is low. Plug in the charger and press Continue.";
/// Warning while running on battery.
pub const ON_BATTERY_WARNING: &str =
    "The laptop is on battery. Plug it in so it doesn't run out overnight.";
/// Warning when the system refused to stay awake.
pub const NO_KEEP_AWAKE_WARNING: &str =
    "This computer may go to sleep on its own. Keep it plugged in with the lid open.";
/// Stop reason when the disk is almost full.
pub const DISK_LOW_REASON: &str = "Paused because this computer's disk is almost full. Free up \
     some space (empty the Recycle Bin, or delete big files you don't need), then press Continue.";
/// Stop reason when the drive that holds the AI helper files (usually C:) is almost full.
pub const MODELS_DISK_LOW_REASON: &str = "Paused because the drive this app is installed on \
     (usually C:) is almost full. Free up some space there (empty the Recycle Bin, or delete big \
     files you don't need), then press Continue.";

/// Stop reason when a download would not fit: said before it starts, not after it fails.
pub fn download_disk_low_reason(what: &str, needed: u64) -> String {
    format!(
        "Paused before downloading {what}: the drive this app is installed on (usually C:) needs \
         about {} GB free for them. Free up some space there (empty the Recycle Bin, or delete \
         big files you don't need), then press Continue.",
        needed.div_ceil(1_000_000_000)
    )
}

/// Bytes in unfinished downloads (`*.part`) in the models folder and the folders inside it.
fn partial_bytes(dir: &Path) -> u64 {
    fn walk(dir: &Path, depth: u32) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .map(|e| {
                let path = e.path();
                match e.metadata() {
                    Ok(m) if m.is_dir() && depth > 0 => walk(&path, depth - 1),
                    Ok(m) if m.is_file() && path.extension().is_some_and(|x| x == "part") => {
                        m.len()
                    }
                    _ => 0,
                }
            })
            .sum()
    }
    walk(dir, 2)
}

/// Battery percent under which a run pauses.
const LOW_BATTERY_PERCENT: u32 = 20;
/// Free space under which a run pauses (before a write fails).
const LOW_DISK_BYTES: u64 = 500 * 1024 * 1024;
/// Seconds waited before each new try of a download that stopped (Wi-Fi at night drops out;
/// the file picks up where it stopped). About 40 minutes in all before the step is skipped.
const DOWNLOAD_WAITS_S: [u64; 7] = [30, 60, 120, 300, 600, 600, 600];
/// Seconds waited before each new try when the AI helper or the speech files stop.
const MODEL_WAITS_S: [u64; 3] = [30, 120, 300];
/// A unit that was started this many times and never finished (the app or the computer
/// stopped each time) is not tried again: it is saved as not read and the run moves on.
const MAX_TRIES: u32 = 2;
/// Units in a row the AI helper failed on before its remaining steps are skipped.
const MAX_FAILED_IN_A_ROW: u32 = 3;
/// A gap this long between two heartbeats means the computer was asleep.
const SLEEP_GAP_S: i64 = 180;
/// Free memory the AI helper wants (its 5.2 GB file plus room to work).
const MEMORY_WANTED: u64 = 6_500_000_000;
/// How often the battery is read while running.
const POWER_EVERY: Duration = Duration::from_secs(60);
/// How often progress is sent while a unit runs.
const PROGRESS_EVERY: Duration = Duration::from_secs(2);
/// Free space wanted on top of the downloads.
const SPARE_DISK_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Most pages read from one scanned PDF.
const MAX_OCR_PAGES: u32 = 30;
/// Estimated seconds of the speed check inside stage 1.
const SPEED_CHECK_S: f64 = 120.0;
/// Estimated seconds to assemble the review.
const ASSEMBLE_S: f64 = 2.0;
/// Characters of a transcript shown in the review.
const VOICE_EXCERPT_CHARS: usize = 200;

// ------------------------------------------------------------------ stored switches

/// What the app remembers for the overnight review (in `settings.json`; no case data).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OvernightConfig {
    /// This computer's measured speeds (the speed check), if measured.
    pub speed: Option<SpeedProfile>,
    /// Case folders whose "Add your documents" step she skipped ("I have no documents").
    pub skipped_documents: BTreeSet<String>,
}

// ------------------------------------------------------------------ engines (the test seam)

/// The AI helper as a run uses it: the worker process in the app, a scripted model in tests.
pub trait TextModel: Send + Sync {
    /// Generates one answer (see `local_llm::WorkerHandle::generate`).
    fn generate(
        &self,
        req: &GenerateRequest,
        on_token: &mut dyn FnMut(&str),
        cancel: &AtomicBool,
    ) -> Result<GenStats, LlmError>;
}

impl TextModel for WorkerHandle {
    fn generate(
        &self,
        req: &GenerateRequest,
        on_token: &mut dyn FnMut(&str),
        cancel: &AtomicBool,
    ) -> Result<GenStats, LlmError> {
        WorkerHandle::generate(self, req, on_token, cancel)
    }
}

/// The speech model a run uses is the one `transcribe_run` uses
/// ([`crate::transcription::SpeechEngine`]), so both listen and save the same way.
pub use crate::transcription::SpeechEngine as SpeechModel;

/// The assistant model a run uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssistantPick {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub present: bool,
    pub path: PathBuf,
}

/// The speech model a run uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechPick {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub present: bool,
}

/// Everything a run needs from outside the vault. The app uses [`RealEngines`]; tests set
/// their own with [`Core::set_overnight_engines`].
pub trait Engines: Send + Sync + 'static {
    /// The assistant model, or the plain reason this computer cannot run one.
    fn assistant(&self, core: &Core) -> Result<AssistantPick, String>;
    /// The speech model.
    fn speech(&self, core: &Core) -> SpeechPick;
    /// Downloads a missing model (resumable, fingerprint checked). `job` is the overnight
    /// job's id (the speech download shares its slot with the Settings download).
    fn download(
        &self,
        core: &Core,
        kind: ModelKind,
        job: &str,
        progress: &dyn Fn(u64, u64),
        cancel: &Arc<AtomicBool>,
    ) -> ApiResult<()>;
    /// Loads the assistant (returns once it is ready to read).
    fn load_text(
        &self,
        core: &Core,
        pick: &AssistantPick,
        generation: u64,
    ) -> ApiResult<Arc<dyn TextModel>>;
    /// Loads the speech model (about 1 GB; dropped after stage 3).
    fn load_speech(&self, core: &Core) -> ApiResult<Arc<dyn SpeechModel>>;
    /// The page reader's name, or `None` when this computer cannot read text from pictures.
    fn ocr_name(&self) -> Option<String>;
    /// Reads the text of a picture (`kind` "image") or a scanned PDF (`kind` "pdf").
    fn read_picture(
        &self,
        bytes: &[u8],
        kind: &str,
        pages: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<String, String>;
    /// Charger, battery and free space.
    fn power(&self, dir: Option<&Path>) -> PowerStatus;
}

/// The real engines: the worker process, sherpa-onnx and the platform OCR.
#[derive(Debug, Default)]
pub struct RealEngines;

/// The speech download for the run. When she already started it in Settings, the run waits
/// for that download (same files, same slot) instead of failing as busy.
fn speech_download_waiting(
    core: &Core,
    job: &str,
    progress: &dyn Fn(u64, u64),
    cancel: &Arc<AtomicBool>,
) -> ApiResult<()> {
    loop {
        match core.download_speech_model(job, Arc::clone(cancel), progress) {
            Err(e) if e.code == ErrorCode::Busy => {
                while core.transcribe.downloading() {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(ApiError::cancelled("Stopped."));
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                if core.speech_model_present() {
                    return Ok(());
                }
            }
            other => return other.map(|_| ()),
        }
    }
}

impl Engines for RealEngines {
    fn assistant(&self, core: &Core) -> Result<AssistantPick, String> {
        core.overnight_assistant()
    }

    fn speech(&self, core: &Core) -> SpeechPick {
        let spec = &transcribe::PARAKEET_V3_INT8;
        SpeechPick {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            bytes: spec.total_size(),
            present: core.speech_model_present(),
        }
    }

    fn download(
        &self,
        core: &Core,
        kind: ModelKind,
        job: &str,
        progress: &dyn Fn(u64, u64),
        cancel: &Arc<AtomicBool>,
    ) -> ApiResult<()> {
        match kind {
            ModelKind::Assistant => {
                let pick = core
                    .overnight_assistant()
                    .map_err(|r| ApiError::new(ErrorCode::Unsupported, r))?;
                core.download_assistant_now(&pick.id, progress, cancel)
            }
            ModelKind::Speech => speech_download_waiting(core, job, progress, cancel),
        }
    }

    fn load_text(
        &self,
        core: &Core,
        pick: &AssistantPick,
        generation: u64,
    ) -> ApiResult<Arc<dyn TextModel>> {
        let worker = core.shared_worker(&pick.id, &pick.path, generation)?;
        worker
            .wait_ready(Duration::from_secs(15 * 60))
            .map_err(crate::assistant::llm_error)?;
        Ok(worker)
    }

    fn load_speech(&self, core: &Core) -> ApiResult<Arc<dyn SpeechModel>> {
        core.load_speech_engine()
    }

    fn ocr_name(&self) -> Option<String> {
        ingest_docs::ocr::engine_name().map(str::to_string)
    }

    fn read_picture(
        &self,
        bytes: &[u8],
        kind: &str,
        pages: Option<u32>,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        if kind == "pdf" {
            let max = pages.unwrap_or(MAX_OCR_PAGES).clamp(1, MAX_OCR_PAGES);
            let mut keep_going = |_: u32, _: u32| !cancel.load(Ordering::Relaxed);
            let read = ingest_docs::ocr::recognize_pdf(bytes, None, max, &mut keep_going)
                .map_err(|e| e.0)?;
            Ok(read
                .pages
                .into_iter()
                .filter_map(|(_, r)| r.ok())
                .collect::<Vec<_>>()
                .join("\n"))
        } else {
            ingest_docs::ocr::recognize_image(bytes).map_err(|e| e.0)
        }
    }

    fn power(&self, dir: Option<&Path>) -> PowerStatus {
        power_status(dir)
    }
}

// ------------------------------------------------------------------ state in Core

struct Live {
    job: String,
    run_id: String,
    progress: Option<OvernightProgress>,
}

/// The waits before a new try (downloads, then the models). Tests make them short.
#[derive(Clone, Debug)]
struct RetryWaits {
    download: Vec<Duration>,
    model: Vec<Duration>,
}

impl Default for RetryWaits {
    fn default() -> Self {
        RetryWaits {
            download: DOWNLOAD_WAITS_S.map(Duration::from_secs).to_vec(),
            model: MODEL_WAITS_S.map(Duration::from_secs).to_vec(),
        }
    }
}

/// The live run and the engines. Lives in [`Core`].
pub struct OvernightState {
    engines: Mutex<Arc<dyn Engines>>,
    live: Mutex<Option<Live>>,
    /// Runs stopped by a lock (the vault was gone, so the state could not be written).
    locked_runs: Mutex<HashSet<String>>,
    waits: Mutex<RetryWaits>,
}

impl Default for OvernightState {
    fn default() -> Self {
        OvernightState {
            engines: Mutex::new(Arc::new(RealEngines)),
            live: Mutex::new(None),
            locked_runs: Mutex::new(HashSet::new()),
            waits: Mutex::new(RetryWaits::default()),
        }
    }
}

impl OvernightState {
    pub(crate) fn engines(&self) -> Arc<dyn Engines> {
        Arc::clone(&lock(&self.engines))
    }

    fn live_run(&self) -> Option<String> {
        lock(&self.live).as_ref().map(|l| l.run_id.clone())
    }
}

/// The `overnight-done` event for a job that died (see `Core::start_job`).
pub(crate) fn emit_failed(core: &Core, job: String, err: ApiError) {
    let run_id = {
        let mut live = lock(&core.overnight.live);
        let id = live.as_ref().map(|l| l.run_id.clone()).unwrap_or_default();
        if live.as_ref().is_some_and(|l| l.job == job) {
            live.take();
        }
        id
    };
    core.emit(
        "overnight-done",
        &OvernightDone {
            job,
            run_id,
            outcome: OvernightOutcome::Failed,
            changes: Vec::new(),
            stop_reason: Some(err.message.clone()),
            error: Some(err),
            locks_now: false,
        },
    );
}

// ------------------------------------------------------------------ reading the case

/// What a run reads from the vault (once at the start, and again before the months).
struct CaseRead {
    tz: Tz,
    messages: Vec<ReviewMessage>,
    names: HashMap<String, String>,
    chat_names: HashMap<String, String>,
    documents: Vec<DocItem>,
    docs_needing: Vec<DocumentNeedingText>,
    audio: Vec<AudioNote>,
    audio_needing: Vec<AudioAttachment>,
    runs: Vec<ReviewRun>,
    /// Every recording's turns for the month pass (with or without a recorded time).
    recordings: Vec<RecordingText>,
    /// Every recording's saved transcript text (dated or not), for the safety check.
    recording_transcripts: Vec<String>,
    /// Recordings with no transcript yet.
    recordings_needing_transcript: Vec<vault_core::Recording>,
    /// Recordings with no transcript, or no current speaker separation.
    recordings_needing_any: Vec<vault_core::Recording>,
    /// All recordings in the case.
    recording_count: u64,
    /// Recordings needing listening that already hold her "Who is speaking?" choices.
    recordings_named: std::collections::HashSet<String>,
}

/// The recordings' turns as the month pass reads them: confirmed names only, `may_flag` for
/// her and the people in the case.
fn recording_texts(
    vault: &Vault,
    names: &HashMap<String, String>,
) -> ApiResult<(Vec<RecordingText>, Vec<String>)> {
    let mut texts = Vec::new();
    let mut transcripts = Vec::new();
    for r in vault.recordings()? {
        let Some(rt) = vault.recording_turns(&r.id)? else {
            continue;
        };
        transcripts.push(rt.transcript.text.clone());
        let turns = rt
            .turns
            .iter()
            .map(|t| {
                let (who, confirmed) = case_assistant::voice_name(t, |k| {
                    names.get(k).cloned().unwrap_or_else(|| k.to_string())
                });
                let may_flag = matches!(
                    t.decision.as_ref().map(|d| &d.choice),
                    Some(vault_core::SpeakerChoice::Me | vault_core::SpeakerChoice::Person { .. })
                );
                RecordingTurnText {
                    voice: t.voice,
                    who: confirmed.then_some(who),
                    may_flag,
                    offset_ms: t.start_ms,
                    end_ms: t.end_ms,
                    text: t.text.clone(),
                }
            })
            .collect();
        texts.push(RecordingText {
            id: r.id.clone(),
            shown_utc: r.shown_utc(),
            title: r.title.clone(),
            separation_sha256: rt.separation_sha256.map(|s| s.0),
            turns,
        });
    }
    Ok((texts, transcripts))
}

/// Minutes of a recording, rounded up (its length as read, else a guess from its size).
fn recording_minutes(r: &vault_core::Recording) -> f64 {
    match r.duration_ms {
        Some(ms) => (ms as f64 / 60_000.0).ceil(),
        None => guess_minutes(Some(&r.file_name), Some(r.size_bytes)),
    }
}

impl CaseRead {
    fn load(vault: &Vault, tz: Tz) -> ApiResult<CaseRead> {
        let names: HashMap<String, String> = vault
            .handles()?
            .into_iter()
            .map(|h| {
                let name = h
                    .display_name
                    .clone()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| h.raw.clone());
                (h.key, name)
            })
            .collect();
        let chat_names: HashMap<String, String> = vault
            .chats()?
            .into_iter()
            .filter_map(|c| c.display_name.clone().map(|n| (c.guid, n)))
            .collect();
        let texts = vault.document_texts()?;
        let documents = vault
            .documents(&DocumentQuery::default())?
            .into_iter()
            .filter_map(|d| {
                let own = d.text.clone().filter(|t| !t.trim().is_empty());
                let (text, from_picture) = match own {
                    Some(t) => (t, false),
                    None => (texts.get(&d.id)?.clone(), true),
                };
                Some(DocItem {
                    id: d.id,
                    title: d.title,
                    date_utc: d.document_date_utc,
                    text,
                    from_picture,
                })
            })
            .collect();
        let (recordings, recording_transcripts) = recording_texts(vault, &names)?;
        let recordings_needing_any =
            vault.recordings_needing_listening(transcribe::PARAKEET_V3_INT8.id, true)?;
        let mut recordings_named = std::collections::HashSet::new();
        for r in &recordings_needing_any {
            if !vault.speaker_decisions(&r.id)?.is_empty() {
                recordings_named.insert(r.id.clone());
            }
        }
        Ok(CaseRead {
            tz,
            messages: vault.review_messages()?,
            names,
            chat_names,
            documents,
            docs_needing: vault.documents_needing_text()?,
            audio: vault.audio_notes()?,
            audio_needing: vault.attachments_needing_transcripts()?,
            runs: vault.review_runs()?,
            recordings,
            recording_transcripts,
            recordings_needing_transcript: vault
                .recordings_needing_listening(transcribe::PARAKEET_V3_INT8.id, false)?,
            recordings_needing_any,
            recording_count: vault.recordings()?.len() as u64,
            recordings_named,
        })
    }

    /// The recordings stage 3 listens to: those without a transcript, and (when the speaker
    /// files are here) those without a current speaker separation.
    fn recordings_to_listen(&self, speakers: bool) -> &[vault_core::Recording] {
        if speakers {
            &self.recordings_needing_any
        } else {
            &self.recordings_needing_transcript
        }
    }

    fn months(&self) -> Vec<MonthPlan> {
        plan_months(CaseText {
            messages: &self.messages,
            names: &self.names,
            documents: &self.documents,
            recordings: &self.recordings,
            tz: self.tz,
        })
    }

    fn last_finished(&self) -> Option<&ReviewRun> {
        self.runs.iter().find(|r| r.state == "Finished")
    }
}

/// Months of the last finished run that can be copied: month -> (fingerprint, batches read).
fn copyable_months(
    vault: &Vault,
    last: Option<&ReviewRun>,
) -> ApiResult<HashMap<String, (String, u32)>> {
    let mut out: HashMap<String, (String, u32)> = HashMap::new();
    if let Some(run) = last {
        for row in vault.review_months(&run.id)? {
            let e = out
                .entry(row.month.clone())
                .or_insert((row.fingerprint.clone(), 0));
            if e.0 == row.fingerprint {
                e.1 += 1;
            }
        }
    }
    Ok(out)
}

fn copy_from(copyable: &HashMap<String, (String, u32)>, m: &MonthPlan) -> bool {
    copyable
        .get(&m.month)
        .is_some_and(|(fp, n)| *fp == m.fingerprint && *n as usize == m.batches.len())
}

/// Minutes of a recording before it is transcribed, guessed from its size.
fn guess_minutes(file_name: Option<&str>, size: Option<u64>) -> f64 {
    let ext = file_name
        .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()))
        .unwrap_or_default();
    let bytes_per_s = match ext.as_str() {
        "caf" | "opus" | "ogg" | "oga" => 2_000.0,
        "m4a" | "aac" | "mp3" => 12_000.0,
        "wav" | "aif" | "aiff" => 88_200.0,
        "flac" => 50_000.0,
        _ => 4_000.0,
    };
    size.map(|b| b as f64 / bytes_per_s / 60.0)
        .unwrap_or(0.5)
        .max(0.05)
}

// ------------------------------------------------------------------ the plan

/// What a run will do, from the case as it is now.
struct Planned {
    counts: OvernightCounts,
    stages: Vec<OvernightStage>,
    assistant: Result<AssistantPick, String>,
    speech: SpeechPick,
    ocr: Option<String>,
}

fn stage(
    id: OvernightStageId,
    state: StageState,
    total: u64,
    note: Option<String>,
) -> OvernightStage {
    OvernightStage {
        id,
        number: id.number(),
        label: id.label().to_string(),
        state,
        units_done: 0,
        units_total: total,
        note,
    }
}

fn plan_from(
    core: &Core,
    engines: &dyn Engines,
    read: &CaseRead,
    copyable: &HashMap<String, (String, u32)>,
    speed_known: bool,
) -> Planned {
    let assistant = engines.assistant(core);
    let speech = engines.speech(core);
    let ocr = engines.ocr_name();
    let months = read.months();
    let ai = assistant.is_ok();
    let new_batches: u64 = months
        .iter()
        .filter(|m| !copy_from(copyable, m))
        .map(|m| m.batches.len() as u64)
        .sum();
    let voice_minutes: f64 = read
        .audio_needing
        .iter()
        .map(|a| guess_minutes(a.file_name.as_deref(), a.size_bytes))
        .sum();
    let pages: u64 = read
        .docs_needing
        .iter()
        .map(|d| u64::from(d.page_count.unwrap_or(1).clamp(1, MAX_OCR_PAGES)))
        .sum();
    let speakers = core.speakers_present();
    let to_listen = read.recordings_to_listen(speakers);
    let counts = OvernightCounts {
        messages: read.messages.len() as u64,
        months: months.len() as u64,
        batches: if ai { new_batches } else { 0 },
        voice_notes: read.audio.len() as u64,
        voice_notes_to_transcribe: read.audio_needing.len() as u64,
        voice_minutes: voice_minutes.ceil() as u64,
        documents_to_read: if ocr.is_some() {
            read.docs_needing.len() as u64
        } else {
            0
        },
        document_pages_to_read: if ocr.is_some() { pages } else { 0 },
        questions: if ai {
            case_assistant::starters().len() as u64
        } else {
            0
        },
        recordings: read.recording_count,
        recordings_to_listen: if speakers {
            read.recordings_needing_any.len() as u64
        } else {
            read.recordings_needing_transcript.len() as u64
        },
        recording_minutes: read
            .recordings_needing_transcript
            .iter()
            .map(recording_minutes)
            .sum::<f64>() as u64,
        separate_minutes: if speakers {
            read.recordings_needing_any
                .iter()
                .map(recording_minutes)
                .sum::<f64>() as u64
        } else {
            0
        },
        recordings_relisten_named: to_listen
            .iter()
            .filter(|r| read.recordings_named.contains(&r.id))
            .count() as u64,
    };
    let reason = assistant.as_ref().err().cloned();

    let mut files = 0u64;
    if let Ok(p) = &assistant
        && !p.present
    {
        files += 1;
    }
    if (!read.audio_needing.is_empty() || !to_listen.is_empty()) && !speech.present {
        files += 1;
    }
    if !to_listen.is_empty() && speech.present && !speakers {
        files += 1;
    }
    let speed_unit = u64::from(!speed_known && ai);
    let prepare = if files + speed_unit == 0 {
        stage(
            OvernightStageId::Prepare,
            StageState::Skipped,
            0,
            Some("Already on this computer".into()),
        )
    } else {
        stage(
            OvernightStageId::Prepare,
            StageState::Later,
            files + speed_unit,
            None,
        )
    };
    let documents = if read.docs_needing.is_empty() {
        stage(
            OvernightStageId::Documents,
            StageState::Skipped,
            0,
            Some("No document pictures need reading".into()),
        )
    } else if ocr.is_none() {
        stage(
            OvernightStageId::Documents,
            StageState::Skipped,
            0,
            Some(
                "This computer can't read text from pictures (no reading language installed)"
                    .into(),
            ),
        )
    } else {
        stage(
            OvernightStageId::Documents,
            StageState::Later,
            read.docs_needing.len() as u64,
            None,
        )
    };
    let voice = if read.audio.is_empty() && read.recording_count == 0 {
        stage(
            OvernightStageId::VoiceNotes,
            StageState::Skipped,
            0,
            Some("No voice notes or recordings in your case".into()),
        )
    } else if read.audio_needing.is_empty() && to_listen.is_empty() {
        stage(
            OvernightStageId::VoiceNotes,
            StageState::Skipped,
            0,
            Some(if read.recording_count == 0 {
                "All voice notes already listened to".into()
            } else {
                "All voice notes and recordings already listened to".into()
            }),
        )
    } else {
        stage(
            OvernightStageId::VoiceNotes,
            StageState::Later,
            (read.audio_needing.len() + to_listen.len()) as u64,
            None,
        )
    };
    let questions = match &reason {
        Some(r) => stage(
            OvernightStageId::Questions,
            StageState::Skipped,
            0,
            Some(r.clone()),
        ),
        None => stage(
            OvernightStageId::Questions,
            StageState::Later,
            counts.questions,
            None,
        ),
    };
    let months_stage = if read.messages.is_empty() {
        stage(
            OvernightStageId::Months,
            StageState::Skipped,
            0,
            Some("No messages yet".into()),
        )
    } else if let Some(r) = &reason {
        stage(
            OvernightStageId::Months,
            StageState::Skipped,
            0,
            Some(r.clone()),
        )
    } else {
        stage(
            OvernightStageId::Months,
            StageState::Later,
            batch_count(&months),
            None,
        )
    };
    let assemble = stage(OvernightStageId::Assemble, StageState::Later, 1, None);
    Planned {
        counts,
        stages: vec![prepare, documents, voice, questions, months_stage, assemble],
        assistant,
        speech,
        ocr,
    }
}

/// What the run was asked to do, kept in `review_runs.plan_json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct RunRecord {
    counts: Option<OvernightCounts>,
    assistant_id: Option<String>,
    assistant_name: Option<String>,
    speech_id: Option<String>,
    speech_name: Option<String>,
    timezone: String,
    estimate: Option<DurationRange>,
    /// The unit being worked on, and how many times it was started without finishing: a unit
    /// that stops the app every time (a file that crashes the reader) is skipped after
    /// [`MAX_TRIES`], instead of stopping every Continue at the same place.
    attempt: Option<String>,
    attempts: u32,
    /// Lines for the done card the run collected (a skipped step, a sleep).
    notes: Vec<String>,
}

fn run_record(run: &ReviewRun) -> RunRecord {
    serde_json::from_str(&run.plan_json).unwrap_or_default()
}

// ------------------------------------------------------------------ run info

impl Core {
    /// Tests: run the overnight review on these engines instead of the real models.
    #[doc(hidden)]
    pub fn set_overnight_engines(&self, engines: Arc<dyn Engines>) {
        *lock(&self.overnight.engines) = engines;
    }

    /// Tests: the waits before a new try of a download and of a model (normally minutes).
    #[doc(hidden)]
    pub fn set_overnight_retry_waits(&self, download: Vec<Duration>, model: Vec<Duration>) {
        *lock(&self.overnight.waits) = RetryWaits { download, model };
    }

    /// A stored run as Case home and the overnight screen show it.
    pub(crate) fn run_info(&self, run: &ReviewRun) -> OvernightRunInfo {
        let stage = OvernightStageId::parse(&run.stage).unwrap_or(OvernightStageId::Prepare);
        let mut state = RunState::parse(&run.state);
        let mut stop_reason = run.stop_reason.clone();
        if state == RunState::Running && self.overnight.live_run().as_deref() != Some(&run.id) {
            if lock(&self.overnight.locked_runs).contains(&run.id) {
                state = RunState::Paused;
                stop_reason = Some(LOCKED_REASON.into());
            } else {
                state = RunState::Stopped;
                stop_reason = Some(STOPPED_REASON.into());
            }
        }
        OvernightRunInfo {
            run_id: run.id.clone(),
            state,
            stop_reason,
            started_utc: run.started_utc,
            updated_utc: run.updated_utc,
            finished_utc: run.finished_utc,
            stage,
            stage_number: stage.number(),
            stage_label: stage.label().to_string(),
        }
    }

    fn tz(&self) -> ApiResult<Tz> {
        parse_tz(&self.settings().default_timezone)
    }

    fn speed(&self) -> SpeedProfile {
        lock(&self.config)
            .overnight
            .speed
            .clone()
            .unwrap_or(DEFAULT_SPEED)
    }

    // -------------------------------------------------------------- commands

    /// `power_status()`.
    pub fn power_status(&self) -> PowerStatus {
        self.power_now(self.overnight.engines().as_ref())
    }

    /// Power, the case folder's disk and the AI helper files' disk (often C: while the case
    /// sits on another drive or a USB stick).
    fn power_now(&self, engines: &dyn Engines) -> PowerStatus {
        let mut p = engines.power(self.case_dir().as_deref());
        if p.models_free_disk_bytes.is_none() {
            p.models_free_disk_bytes = crate::power::free_space(&self.opts.models_dir);
        }
        p
    }

    /// The open case's folder (for the free-space check).
    fn case_dir(&self) -> Option<PathBuf> {
        self.open_case().map(|c| PathBuf::from(c.path))
    }

    /// `overnight_plan()`: what a run would do now, how long it would take on this computer
    /// and what it needs. Fast; no model is loaded.
    pub fn overnight_plan(&self) -> ApiResult<OvernightPlan> {
        let tz = self.tz()?;
        let engines = self.overnight.engines();
        let speed = self.speed();
        let speed_known = lock(&self.config).overnight.speed.is_some();
        let (read, copyable, run_units) = self.with_vault(|open| {
            let read = CaseRead::load(&open.vault, tz)?;
            let copyable = copyable_months(&open.vault, read.last_finished())?;
            // The units an unfinished run already did: a step it finished stays "Done" after a
            // pause instead of turning into "Skipped" (there is nothing left for it to do).
            let run_units = match read.runs.first().filter(|r| r.state != "Finished") {
                Some(r) => {
                    let at = OvernightStageId::parse(&r.stage).map_or(0, OvernightStageId::number);
                    (at, open.vault.review_units(&r.id)?)
                }
                None => (0, Vec::new()),
            };
            Ok((read, copyable, run_units))
        })?;
        let mut planned = plan_from(self, engines.as_ref(), &read, &copyable, speed_known);
        let (stopped_at, run_units) = run_units;
        for s in &mut planned.stages {
            let did = run_units
                .iter()
                .any(|u| u.stage == s.id.as_str() && u.state == UnitState::Done);
            let before = s.number < stopped_at;
            if did && (s.state == StageState::Skipped || before) {
                s.state = StageState::Done;
                s.note = None;
                s.units_done = s.units_total;
            }
        }
        let mut downloads = Vec::new();
        if let Ok(p) = &planned.assistant {
            downloads.push(ModelFileNeed {
                kind: ModelKind::Assistant,
                id: p.id.clone(),
                name: p.name.clone(),
                bytes: p.bytes,
                present: p.present,
            });
        }
        // Voice notes need the speech files; recordings also need the speaker files. The
        // night's download fetches whatever is missing, so the plan shows the same.
        let recordings_waiting = !read.recordings_needing_any.is_empty();
        if planned.counts.voice_notes_to_transcribe > 0 || recordings_waiting {
            downloads.push(speech_need(
                &planned.speech,
                recordings_waiting && !self.speakers_present(),
            ));
        }
        let download_bytes: u64 = downloads
            .iter()
            .filter(|d| !d.present)
            .map(|d| d.bytes)
            .sum();
        let power = self.power_now(engines.as_ref());
        let needs = needs_from(&power, download_bytes, planned.assistant.is_ok());
        let unfinished = read
            .runs
            .first()
            .filter(|r| r.state != "Finished")
            .map(|r| self.run_info(r))
            .filter(|i| i.state != RunState::Running);
        let last_finished = read.last_finished().map(|r| self.run_info(r));
        let notice_needed = !lock(&self.config).assistant.notice_acknowledged;
        Ok(OvernightPlan {
            estimate: estimate(&planned.counts, &speed),
            counts: planned.counts,
            stages: planned.stages,
            speed,
            needs,
            downloads,
            download_bytes,
            assistant_available: planned.assistant.is_ok(),
            unavailable_reason: planned.assistant.err(),
            notice_needed,
            unfinished,
            last_finished,
        })
    }

    /// `overnight_status()`.
    pub fn overnight_status(&self) -> ApiResult<OvernightStatus> {
        let (job, progress) = match lock(&self.overnight.live).as_ref() {
            Some(l) => (Some(l.job.clone()), l.progress.clone()),
            None => (None, None),
        };
        let run = self.with_vault(|open| Ok(open.vault.review_runs()?.into_iter().next()))?;
        Ok(OvernightStatus {
            job,
            progress,
            run: run.map(|r| self.run_info(&r)),
        })
    }

    /// `overnight_pause()`: stops the current unit at once; what is done stays saved.
    pub fn overnight_pause(&self) {
        let job = lock(&self.overnight.live).as_ref().map(|l| l.job.clone());
        if let Some(job) = job {
            self.job_cancel(&job);
        }
    }

    /// `overnight_start(fresh)`: continues the newest unfinished run (unless `fresh`) or starts
    /// a new one. Events `overnight-progress` and `overnight-done`.
    pub fn overnight_start(self: &Arc<Self>, fresh: bool) -> ApiResult<JobStarted> {
        if !self.is_unlocked() {
            return Err(ApiError::no_case());
        }
        self.check_not_busy(JobKind::Overnight)?;
        let tz = self.tz()?;
        let tz_name = self.settings().default_timezone;
        let engines = self.overnight.engines();
        let speed_known = lock(&self.config).overnight.speed.is_some();
        let speed = self.speed();
        let generation = self.generation();
        // Pick or begin the run first, then the job: a Busy job leaves a begun run behind
        // as `Running`, which reads as Stopped and is continued next time.
        let run_id = self.with_vault_mut(|open| {
            let runs = open.vault.review_runs()?;
            let unfinished = runs.first().filter(|r| r.state != "Finished").cloned();
            match unfinished {
                Some(run) if !fresh => {
                    open.vault.set_run_state(
                        &run.id,
                        RunState::Running.as_str(),
                        None,
                        &run.stage,
                    )?;
                    Ok(run.id)
                }
                other => {
                    if let Some(old) = other {
                        open.vault.set_run_state(
                            &old.id,
                            RunState::Stopped.as_str(),
                            Some("You started over."),
                            &old.stage,
                        )?;
                    }
                    let read = CaseRead::load(&open.vault, tz)?;
                    let copyable = copyable_months(&open.vault, read.last_finished())?;
                    let planned = plan_from(self, engines.as_ref(), &read, &copyable, speed_known);
                    let record = RunRecord {
                        estimate: Some(estimate(&planned.counts, &speed)),
                        counts: Some(planned.counts),
                        assistant_id: planned.assistant.as_ref().ok().map(|p| p.id.clone()),
                        assistant_name: planned.assistant.as_ref().ok().map(|p| p.name.clone()),
                        speech_id: Some(planned.speech.id.clone()),
                        speech_name: Some(planned.speech.name.clone()),
                        timezone: tz_name.clone(),
                        ..RunRecord::default()
                    };
                    let json = serde_json::to_string(&record)
                        .map_err(|e| ApiError::internal(format!("plan: {e}")))?;
                    Ok(open
                        .vault
                        .begin_run(&json, OvernightStageId::Prepare.as_str())?
                        .id)
                }
            }
        })?;
        lock(&self.overnight.locked_runs).remove(&run_id);
        let id_for_job = run_id.clone();
        self.start_job(JobKind::Overnight, move |core, ctx| {
            *lock(&core.overnight.live) = Some(Live {
                job: ctx.id.clone(),
                run_id: id_for_job.clone(),
                progress: None,
            });
            run_job(core, ctx, id_for_job, generation, engines);
        })
    }

    // -------------------------------------------------------------- review

    /// `review_get()`: the newest review (finished, or partial after a pause once the
    /// questions were answered), put together again from the saved rows so her decisions show.
    /// Marks a finished review as opened the first time.
    pub fn review_get(&self) -> ApiResult<Option<MorningReview>> {
        let tz = self.tz()?;
        self.with_vault_mut(|open| {
            let Some(run) = open
                .vault
                .review_runs()?
                .into_iter()
                .find(|r| r.review_json.is_some())
            else {
                return Ok(None);
            };
            let read = CaseRead::load(&open.vault, tz)?;
            let review = build_review(&open.vault, &read, &run)?;
            if run.state == "Finished" {
                open.vault.mark_review_opened(&run.id)?;
            }
            Ok(Some(review))
        })
    }

    /// `review_decide(candidate_id, decision)`: Keep tags the message, Not relevant sets it
    /// aside, Undo reverts (and removes the tag only if Keep added it).
    pub fn review_decide(
        &self,
        candidate_id: &str,
        decision: PatternDecision,
    ) -> ApiResult<PatternCandidate> {
        let tz = self.tz()?;
        let (guid, category) = candidate_id
            .split_once('|')
            .and_then(|(g, c)| PatternCategoryId::parse(c).map(|c| (g.to_string(), c)))
            .ok_or_else(|| ApiError::not_found("That item is not in your review."))?;
        let d = match decision {
            PatternDecision::Keep => Some(CandidateDecision::Kept),
            PatternDecision::NotRelevant => Some(CandidateDecision::NotRelevant),
            PatternDecision::Undo => None,
        };
        self.with_vault_mut(|open| {
            let read = CaseRead::load(&open.vault, tz)?;
            // Her own message never gets a category tag (it would print on an exhibit as her
            // own characterisation of herself): "Keep for my lawyer" adds a neutral tag.
            let from_me = read
                .messages
                .iter()
                .find(|m| m.guid == guid)
                .is_some_and(|m| m.from_me);
            let tag = if from_me {
                case_review::OWN_KEEP_TAG
            } else {
                category.info().tag
            };
            open.vault
                .pattern_decide(&guid, category.as_str(), d, tag)?;
            candidates(&open.vault, &read)?
                .into_iter()
                .find(|c| c.id == candidate_id)
                .ok_or_else(|| ApiError::not_found("That item is not in your review."))
        })
    }

    /// `review_save_copy(dir)`: the review as a Word file (an AI draft, never evidence),
    /// created new in `dir`. Audited as `review_copy_saved`.
    pub fn review_save_copy(&self, dir: &Path) -> ApiResult<String> {
        if !dir.is_dir() {
            return Err(ApiError::not_found(
                "That folder does not exist any more. Choose another folder.",
            ));
        }
        let tz = self.tz()?;
        self.with_vault_mut(|open| {
            let run = open
                .vault
                .review_runs()?
                .into_iter()
                .find(|r| r.review_json.is_some())
                .ok_or_else(|| ApiError::not_found("There is no morning review yet."))?;
            let read = CaseRead::load(&open.vault, tz)?;
            let review = build_review(&open.vault, &read, &run)?;
            let date = review
                .finished_utc
                .with_timezone(&tz)
                .format("%Y-%m-%d")
                .to_string();
            let bytes = case_review::docx::review_docx(&review, &date, tz)
                .map_err(|e| ApiError::internal(format!("The copy could not be made ({e}).")))?;
            let path =
                case_review::docx::write_new(dir, &case_review::docx::file_stem(&date), &bytes)
                    .map_err(|e| ApiError::io("save the copy", &e))?;
            open.vault.record_review_copy(&run.id, &bytes)?;
            Ok(path.display().to_string())
        })
    }

    /// `patterns_metrics(query)`: counts per person and month, by code (no AI).
    pub fn patterns_metrics(&self, query: PatternMetricsQuery) -> ApiResult<PatternMetrics> {
        if query.late_start_hour > 23 || query.late_end_hour > 23 {
            return Err(ApiError::invalid(
                "Late night starts and ends on an hour from 0 to 23.",
            ));
        }
        let tz = self.tz()?;
        self.with_vault(|open| {
            let read = CaseRead::load(&open.vault, tz)?;
            let facts: Vec<case_review::CandidateFact> = candidates(&open.vault, &read)?
                .into_iter()
                .map(|c| case_review::CandidateFact {
                    message_guid: c.message_guid,
                    category: c.category,
                    state: c.state,
                })
                .collect();
            Ok(case_review::metrics(
                &read.messages,
                &read.names,
                &facts,
                tz,
                query,
            ))
        })
    }

    /// `path_skip_documents(skip)`: she has no documents (or changed her mind).
    pub fn path_skip_documents(&self, skip: bool) -> ApiResult<crate::types::CasePath> {
        let key = self
            .open_case()
            .map(|c| c.path)
            .ok_or_else(ApiError::no_case)?;
        {
            let mut config = lock(&self.config);
            if skip {
                config.overnight.skipped_documents.insert(key);
            } else {
                config.overnight.skipped_documents.remove(&key);
            }
            self.save_config(&config)?;
        }
        Ok(self.case_overview()?.path)
    }

    /// True when "Add your documents" was skipped for the case in `path`.
    pub(crate) fn documents_skipped(&self, path: &Path) -> bool {
        lock(&self.config)
            .overnight
            .skipped_documents
            .contains(&path.display().to_string())
    }
}

fn needs_from(power: &PowerStatus, download_bytes: u64, assistant: bool) -> Vec<OvernightNeed> {
    let gb = |b: u64| b.div_ceil(1_000_000_000);
    let (power_state, power_hint) = match power.on_ac_power {
        Some(true) => (NeedState::Ok, None),
        Some(false) => (NeedState::NotYet, Some("Plug in the charger".to_string())),
        None => (NeedState::Unknown, None),
    };
    // The AI helper files go to the app's own folder (usually drive C:); the case folder may
    // sit on another drive. The same numbers mean the same drive.
    let case_free = power.free_disk_bytes;
    let models_free = power.models_free_disk_bytes.or(case_free);
    let same_drive = case_free == models_free;
    let models_need = download_bytes + SPARE_DISK_BYTES;
    let (disk_state, disk_hint) = match (case_free, models_free) {
        (Some(c), Some(m)) if same_drive || download_bytes == 0 => {
            let need = if same_drive {
                models_need
            } else {
                SPARE_DISK_BYTES
            };
            if c.min(m) >= need || (!same_drive && c >= SPARE_DISK_BYTES) {
                (NeedState::Ok, None)
            } else {
                (
                    NeedState::NotYet,
                    Some(format!("Free up space: about {} GB is needed", gb(need))),
                )
            }
        }
        (Some(c), Some(m)) => {
            if m < models_need {
                (
                    NeedState::NotYet,
                    Some(format!(
                        "Free up space on the drive this app is installed on (usually C:): about \
                         {} GB is needed for the AI helper files",
                        gb(models_need)
                    )),
                )
            } else if c < SPARE_DISK_BYTES {
                (
                    NeedState::NotYet,
                    Some(format!(
                        "Free up space on the drive that holds your case folder: about {} GB is \
                         needed",
                        gb(SPARE_DISK_BYTES)
                    )),
                )
            } else {
                (NeedState::Ok, None)
            }
        }
        _ => (NeedState::Unknown, None),
    };
    let mut needs = vec![
        OvernightNeed {
            id: NeedId::Power,
            label: "Plugged in to power".into(),
            state: power_state,
            hint: power_hint,
        },
        OvernightNeed {
            id: NeedId::Disk,
            label: "Enough free space".into(),
            state: disk_state,
            hint: disk_hint,
        },
    ];
    if download_bytes > 0 {
        needs.push(OvernightNeed {
            id: NeedId::Internet,
            label: "Connected to the internet until the download finishes".into(),
            state: NeedState::Unknown,
            hint: Some(
                "Only the AI helper files are downloaded. Your case never leaves this computer."
                    .into(),
            ),
        });
    }
    if assistant {
        let (state, hint) = match power.available_memory_bytes {
            Some(free) if free >= MEMORY_WANTED => (NeedState::Ok, None),
            Some(free) => (
                NeedState::NotYet,
                Some(format!(
                    "About {:.1} GB of memory is free and the AI helper needs about {:.1} GB. \
                     Close your web browser and other apps.",
                    free as f64 / 1e9,
                    MEMORY_WANTED as f64 / 1e9
                )),
            ),
            None => (NeedState::Unknown, None),
        };
        needs.push(OvernightNeed {
            id: NeedId::OtherApps,
            label: "Close your web browser and other apps".into(),
            state,
            hint,
        });
    }
    needs.push(OvernightNeed {
        id: NeedId::LidOpen,
        label: "Keep the lid open".into(),
        state: NeedState::Unknown,
        hint: (power.modern_standby == Some(true)).then(|| {
            "This laptop goes to sleep when the lid is closed, even while the app is working. \
             Leave it open; the app dims its own window."
                .to_string()
        }),
    });
    needs.push(OvernightNeed {
        id: NeedId::NoShutdown,
        label: "Don't shut down or restart".into(),
        state: NeedState::Unknown,
        hint: Some(if cfg!(windows) {
            "If Windows asks to restart for updates tonight, choose a later time.".into()
        } else {
            "If the computer asks to restart for updates tonight, choose a later time.".into()
        }),
    });
    if power.restart_pending == Some(true) {
        needs.push(OvernightNeed {
            id: NeedId::Restart,
            label: "Restart for the waiting Windows update first".into(),
            state: NeedState::NotYet,
            hint: Some(
                "Windows wants to restart for an update, and it may do that tonight, which \
                 stops the review. Restart the computer now (Start, Power, Update and restart), \
                 open your case again, then start the review."
                    .into(),
            ),
        });
    }
    needs
}

// ------------------------------------------------------------------ the review

/// Every checked candidate with her decision, as the review shows it (only candidates whose
/// message is still in the case).
fn candidates(vault: &Vault, read: &CaseRead) -> ApiResult<Vec<PatternCandidate>> {
    let by_guid: HashMap<&str, &ReviewMessage> =
        read.messages.iter().map(|m| (m.guid.as_str(), m)).collect();
    let mut out = Vec::new();
    for row in vault.pattern_candidates()? {
        let (Some(m), Some(category)) = (
            by_guid.get(row.message_guid.as_str()),
            PatternCategoryId::parse(&row.category),
        ) else {
            continue;
        };
        let state = match row.decision.as_deref() {
            Some("Kept") => CandidateState::Kept,
            Some("NotRelevant") => CandidateState::NotRelevant,
            _ => CandidateState::Pending,
        };
        let from_transcript = quote_only_heard(m, &row.quote);
        out.push(PatternCandidate {
            id: format!("{}|{}", row.message_guid, category.as_str()),
            category,
            message_guid: row.message_guid,
            quote: row.quote,
            sent_utc: m.sent_utc,
            month: case_review::batch::month_of(m.sent_utc, read.tz),
            sender_name: sender_name(m, &read.names),
            from_me: m.from_me,
            chat_name: m
                .chat_guid
                .as_ref()
                .and_then(|g| read.chat_names.get(g).cloned())
                .or_else(|| (!m.from_me).then(|| sender_name(m, &read.names))),
            state,
            decided_utc: row.decided_utc,
            from_transcript,
        });
    }
    Ok(out)
}

/// True when `quote` is in one of the message's voice-note transcripts and not in its typed
/// text: words the app heard, which may be misheard.
fn quote_only_heard(m: &ReviewMessage, quote: &str) -> bool {
    let typed = m
        .text
        .as_deref()
        .is_some_and(|t| case_review::check::exact_span(t, quote).is_some());
    !typed
        && m.transcripts
            .iter()
            .any(|(_, t)| case_review::check::exact_span(t, quote).is_some())
}

/// The unit key of one batch: the month, the batch and the month's fingerprint, so a month
/// that changed after a pause (messages brought in meanwhile) is read again in full instead
/// of matching batches that now hold different messages.
fn batch_key(m: &MonthPlan, b: &Batch) -> String {
    let fp: String = m.fingerprint.chars().take(12).collect();
    format!("{}:{fp}", b.unit_key())
}

/// The speech download a run needs: the speech files when missing, plus the speaker files
/// (which tell voices apart in recordings) when `speakers_missing`.
fn speech_need(speech: &SpeechPick, speakers_missing: bool) -> ModelFileNeed {
    let speaker_bytes = transcribe::SPEAKER_MODELS.total_size();
    let mut bytes = if speech.present { 0 } else { speech.bytes };
    if speakers_missing {
        bytes += speaker_bytes;
    }
    ModelFileNeed {
        kind: ModelKind::Speech,
        id: speech.id.clone(),
        name: if speakers_missing {
            format!("{} and the files that tell voices apart", speech.name)
        } else {
            speech.name.clone()
        },
        bytes: if bytes == 0 { speech.bytes } else { bytes },
        present: speech.present && !speakers_missing,
    }
}

/// "voice notes", "recordings" or "voice notes and recordings": what the speech files were
/// wanted for.
fn listened_what(voice_notes: bool, recordings: bool) -> &'static str {
    match (voice_notes, recordings) {
        (true, true) => "voice notes and recordings",
        (false, true) => "recordings",
        _ => "voice notes",
    }
}

/// True when a danger cue is in any of the case's own words (messages and transcripts):
/// the safety block then shows, whatever the AI managed to read.
fn case_has_danger_cue(read: &CaseRead) -> bool {
    messages_have_danger_cue(read) || recordings_have_danger_cue(read)
}

/// A danger cue in a message or a voice note's transcript.
fn messages_have_danger_cue(read: &CaseRead) -> bool {
    read.messages.iter().any(|m| {
        m.text
            .as_deref()
            .is_some_and(case_assistant::safety::danger_cue)
            || m.transcripts
                .iter()
                .any(|(_, t)| case_assistant::safety::danger_cue(t))
    })
}

/// A danger cue in a recorded conversation's transcript.
fn recordings_have_danger_cue(read: &CaseRead) -> bool {
    read.recording_transcripts
        .iter()
        .any(|t| case_assistant::safety::danger_cue(t))
}

fn sender_name(m: &ReviewMessage, names: &HashMap<String, String>) -> String {
    if m.from_me {
        return "You".into();
    }
    m.sender
        .as_ref()
        .map(|k| names.get(k).cloned().unwrap_or_else(|| k.clone()))
        .unwrap_or_else(|| "Unknown".into())
}

/// Lines left out, kept in a Done month unit's detail as "N lines left out".
fn left_out_of(unit: &ReviewUnit) -> u64 {
    unit.detail
        .as_deref()
        .filter(|_| unit.state == UnitState::Done && unit.unit_key.starts_with("month:"))
        .and_then(|d| d.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

/// Puts the morning review of `run` together from its saved rows (pure code).
fn build_review(vault: &Vault, read: &CaseRead, run: &ReviewRun) -> ApiResult<MorningReview> {
    let record = run_record(run);
    let units = vault.review_units(&run.id)?;
    let unit_keys: HashMap<&str, &ReviewUnit> =
        units.iter().map(|u| (u.unit_key.as_str(), u)).collect();
    let months = read.months();

    // Answers.
    let mut left_out: u64 = units.iter().map(left_out_of).sum();
    let mut answers = Vec::new();
    for row in vault.review_answers(&run.id)? {
        left_out += row.removed_count;
        let starter = case_assistant::starter(&row.starter_id);
        answers.push(ReviewAnswer {
            label: starter.map(|s| s.label.to_string()).unwrap_or_default(),
            question: starter.map(|s| s.question.to_string()).unwrap_or_default(),
            starter_id: row.starter_id,
            text: row.text,
            sources: serde_json::from_str(&row.sources_json).unwrap_or_default(),
            items_considered: row.items_considered,
            safety: row.safety,
        });
    }
    // Starter order.
    let order: HashMap<&str, usize> = case_assistant::starters()
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id, i))
        .collect();
    answers.sort_by_key(|a| {
        order
            .get(a.starter_id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });

    // Months, oldest first.
    let mut month_rows: BTreeMap<String, Vec<ReviewMonthRow>> = BTreeMap::new();
    for row in vault.review_months(&run.id)? {
        month_rows.entry(row.month.clone()).or_default().push(row);
    }
    let mut inputs = Vec::new();
    for m in months.iter().rev() {
        let copied = unit_keys.contains_key(format!("month:{}:copy", m.month).as_str());
        let read_all = copied
            || (!m.batches.is_empty()
                && m.batches
                    .iter()
                    .all(|b| unit_keys.contains_key(batch_key(m, b).as_str())));
        let mut rows = month_rows.remove(&m.month).unwrap_or_default();
        // Rows of an earlier reading of a month that has changed since are left out.
        rows.retain(|r| r.fingerprint == m.fingerprint);
        let mut notes: Vec<ReviewNote> = Vec::new();
        for r in &rows {
            notes
                .extend(serde_json::from_str::<Vec<ReviewNote>>(&r.notes_json).unwrap_or_default());
        }
        inputs.push(MonthInput {
            month: m.month.clone(),
            messages: m.message_count,
            voice_notes: m.voice_notes,
            safety: rows.iter().any(|r| r.safety),
            notes,
            read: read_all,
        });
    }

    // Voice notes.
    let transcripts: HashMap<&str, &str> = read
        .messages
        .iter()
        .flat_map(|m| m.transcripts.iter().map(|(s, t)| (s.as_str(), t.as_str())))
        .collect();
    let by_guid: HashMap<&str, &ReviewMessage> =
        read.messages.iter().map(|m| (m.guid.as_str(), m)).collect();
    let mut items = Vec::new();
    let mut transcribed = 0u64;
    let mut ms_this_run = 0u64;
    for a in &read.audio {
        let Some(ms) = a.transcript_duration_ms else {
            continue;
        };
        let done_here = unit_keys
            .get(format!("voice:{}", a.sha256).as_str())
            .is_some_and(|u| u.state == UnitState::Done);
        if done_here {
            transcribed += 1;
            ms_this_run += ms;
        }
        let Some(m) = by_guid.get(a.message_guid.as_str()) else {
            continue;
        };
        let text = transcripts.get(a.sha256.as_str()).copied().unwrap_or("");
        let mut excerpt: String = text.chars().take(VOICE_EXCERPT_CHARS).collect();
        if text.chars().count() > VOICE_EXCERPT_CHARS {
            excerpt.push('…');
        }
        items.push(VoiceNoteItem {
            message_guid: a.message_guid.clone(),
            attachment_sha256: a.sha256.clone(),
            sent_utc: m.sent_utc,
            sender_name: sender_name(m, &read.names),
            from_me: m.from_me,
            duration_ms: ms,
            excerpt,
            incomplete: a.transcript_incomplete,
        });
    }
    items.sort_by_key(|a| std::cmp::Reverse(a.sent_utc));

    // Things to check.
    let mut checks = Vec::new();
    let doc_titles: HashMap<&str, &str> = read
        .documents
        .iter()
        .map(|d| (d.id.as_str(), d.title.as_str()))
        .collect();
    let audio_guid: HashMap<&str, &str> = read
        .audio
        .iter()
        .map(|a| (a.sha256.as_str(), a.message_guid.as_str()))
        .collect();
    for u in &units {
        let (kind, rest) = u
            .unit_key
            .split_once(':')
            .unwrap_or((u.unit_key.as_str(), ""));
        match (kind, u.state) {
            ("voice", UnitState::Failed) => checks.push(ReviewCheck {
                kind: CheckKind::VoiceNoteUnreadable,
                label: "A voice note couldn't be listened to".into(),
                detail: u.detail.clone(),
                message_guid: audio_guid.get(rest).map(|g| g.to_string()),
                document_id: None,
            }),
            ("doc", UnitState::Failed) => checks.push(ReviewCheck {
                kind: CheckKind::DocumentUnreadable,
                label: match doc_titles.get(rest) {
                    Some(t) => format!("The text of \"{t}\" couldn't be read"),
                    None => "The text of a document picture couldn't be read".into(),
                },
                detail: u.detail.clone(),
                message_guid: None,
                document_id: Some(rest.to_string()),
            }),
            ("q", UnitState::Failed) => checks.push(ReviewCheck {
                kind: CheckKind::AnswerNotChecked,
                label: format!(
                    "No checked answer for {}",
                    case_assistant::starter(rest)
                        .map(|s| s.label)
                        .unwrap_or("a question")
                ),
                detail: u.detail.clone(),
                message_guid: None,
                document_id: None,
            }),
            ("month", UnitState::Failed) => {
                let month = rest.split(':').next().unwrap_or(rest);
                checks.push(ReviewCheck {
                    kind: CheckKind::MonthNotRead,
                    label: format!("Part of {} could not be read", month_label(month)),
                    detail: u.detail.clone(),
                    message_guid: None,
                    document_id: None,
                });
            }
            ("skip", UnitState::Skipped) if !stage_did_work(&units, rest) => {
                checks.push(ReviewCheck {
                    kind: CheckKind::StageSkipped,
                    label: format!(
                        "Skipped: {}",
                        OvernightStageId::parse(rest)
                            .map(|s| s.label())
                            .unwrap_or("a step")
                    ),
                    detail: u.detail.clone(),
                    message_guid: None,
                    document_id: None,
                })
            }
            _ => {}
        }
    }
    if left_out > 0 {
        checks.push(ReviewCheck {
            kind: CheckKind::LinesLeftOut,
            label: format!(
                "Lines the app could not check were left out: {}",
                case_review::count(left_out)
            ),
            detail: Some(
                "The AI helper wrote them, but they did not match your records word for word, \
                 so they are not shown."
                    .into(),
            ),
            message_guid: None,
            document_id: None,
        });
    }

    let stopped_early = inputs.iter().any(|m| !m.read) && run.state != "Finished"
        || (run.state != "Finished" && inputs.iter().all(|m| !m.read));
    Ok(assemble(AssembleInput {
        run_id: run.id.clone(),
        finished_utc: run.finished_utc.unwrap_or(run.updated_utc),
        model_name: record
            .assistant_name
            .clone()
            .unwrap_or_else(|| "The AI helper".into()),
        speech_model_name: (!items.is_empty())
            .then(|| record.speech_name.clone())
            .flatten(),
        answers,
        months: inputs,
        candidates: candidates(vault, read)?,
        voice_notes: ReviewVoiceNotes {
            transcribed,
            minutes: ms_this_run.div_ceil(60_000),
            items,
            notice: vault_core::TRANSCRIPT_NOTICE.to_string(),
        },
        recordings: review_recordings(
            vault,
            units_failed_recordings(&units_of_run(vault, &run.id)?),
        )?,
        checks,
        left_out,
        stopped_early,
        case_safety: case_has_danger_cue(read),
        safety_only_in_recordings: !messages_have_danger_cue(read)
            && recordings_have_danger_cue(read),
    }))
}

/// Ids of recordings whose `recording:<id>` unit failed in this run.
fn units_failed_recordings(units: &[ReviewUnit]) -> Vec<String> {
    units
        .iter()
        .filter(|u| u.state == UnitState::Failed)
        .filter_map(|u| u.unit_key.strip_prefix("recording:").map(str::to_string))
        .collect()
}

/// The units saved for run `run_id`.
fn units_of_run(vault: &Vault, run_id: &str) -> ApiResult<Vec<ReviewUnit>> {
    Ok(vault.review_units(run_id)?)
}

/// The review's "Recorded conversations" section: how many were listened to, the ones
/// waiting for "Who is speaking?", the ones that failed, and the ones with no date.
fn review_recordings(vault: &Vault, failed: Vec<String>) -> ApiResult<ReviewRecordings> {
    let mut out = ReviewRecordings::default();
    for r in vault.recordings()? {
        let reference = case_review::RecordingRef {
            id: r.id.clone(),
            title: r.title.clone(),
            shown_utc: r.shown_utc(),
            duration_ms: r.duration_ms,
        };
        if failed.contains(&r.id) {
            out.failed.push(reference.clone());
        }
        let Some(rt) = vault.recording_turns(&r.id)? else {
            continue;
        };
        out.listened += 1;
        if r.shown_utc().is_none() {
            out.no_date.push(reference.clone());
        }
        let waiting = rt.separated && rt.turns.iter().any(|t| t.voice > 0 && t.decision.is_none());
        if waiting {
            out.awaiting_names.push(reference);
        }
    }
    Ok(out)
}

/// True when the stage `stage` (`OvernightStageId::as_str`) saved a unit of work in this run
/// (a skip noted on an earlier night no longer applies then).
fn stage_did_work(units: &[ReviewUnit], stage: &str) -> bool {
    let prefix = match OvernightStageId::parse(stage) {
        Some(OvernightStageId::Documents) => "doc:",
        Some(OvernightStageId::VoiceNotes) => "voice:",
        Some(OvernightStageId::Questions) => "q:",
        Some(OvernightStageId::Months) => "month:",
        _ => return false,
    };
    units
        .iter()
        .any(|u| u.unit_key.starts_with(prefix) && u.state != UnitState::Skipped)
}

// ------------------------------------------------------------------ progress

#[derive(Clone)]
struct UnitEst {
    stage: OvernightStageId,
    est_s: f64,
}

/// Shared between the run and its heartbeat thread.
struct Tracker {
    job: String,
    run_id: String,
    stages: Vec<OvernightStage>,
    stage: OvernightStageId,
    activity: String,
    warning: Option<String>,
    keep_awake_warning: Option<String>,
    /// "The computer went to sleep at 11:42 PM and woke at 6:50 AM": shown while running.
    sleep_note: Option<String>,
    /// Estimated seconds of every unit of the run, done or not.
    total_s: f64,
    /// Estimated seconds of the units finished (this job or earlier).
    done_s: f64,
    /// Estimated seconds of the units not started yet, per stage.
    left_s: BTreeMap<OvernightStageId, f64>,
    /// The unit running now.
    current: Option<(UnitEst, Instant)>,
    /// Per stage: (estimated, actual) seconds of units finished in this job, and how many.
    measured: BTreeMap<OvernightStageId, (f64, f64, u32)>,
    last_fraction: f64,
    last_left: Option<(OvernightStageId, DurationRange)>,
}

impl Tracker {
    fn ratio(&self, stage: OvernightStageId) -> f64 {
        match self.measured.get(&stage) {
            Some((est, actual, n)) if *n >= 3 && *est > 0.0 => (actual / est).clamp(0.2, 5.0),
            _ => 1.0,
        }
    }

    fn begin(&mut self, est: UnitEst) {
        if let Some(left) = self.left_s.get_mut(&est.stage) {
            *left = (*left - est.est_s).max(0.0);
        }
        self.current = Some((est, Instant::now()));
    }

    fn end(&mut self) {
        if let Some((u, started)) = self.current.take() {
            self.done_s += u.est_s;
            let e = self.measured.entry(u.stage).or_insert((0.0, 0.0, 0));
            e.0 += u.est_s;
            e.1 += started.elapsed().as_secs_f64();
            e.2 += 1;
        }
    }

    fn snapshot(&mut self) -> OvernightProgress {
        let mut work: f64 = self
            .left_s
            .iter()
            .map(|(s, left)| left * self.ratio(*s))
            .sum();
        let mut partial = 0.0;
        if let Some((u, started)) = &self.current {
            let elapsed = started.elapsed().as_secs_f64();
            work += (u.est_s * self.ratio(u.stage) - elapsed).max(0.0);
            if u.est_s > 0.0 {
                partial = (elapsed / (u.est_s * self.ratio(u.stage))).min(0.95) * u.est_s;
            }
        }
        let fraction = if self.total_s > 0.0 {
            ((self.done_s + partial) / self.total_s).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fraction = fraction.max(self.last_fraction);
        self.last_fraction = fraction;
        let mut left = time_left(work);
        if let Some((stage, prev)) = &self.last_left
            && *stage == self.stage
        {
            left.low_s = left.low_s.min(prev.low_s * 1.2);
            left.high_s = left.high_s.min(prev.high_s * 1.2).max(left.low_s);
        }
        self.last_left = Some((self.stage, left));
        OvernightProgress {
            job: self.job.clone(),
            run_id: self.run_id.clone(),
            stage: self.stage,
            activity: self.activity.clone(),
            stages: self.stages.clone(),
            time_left: Some(left),
            fraction,
            lock_note: LOCK_NOTE.to_string(),
            warning: self
                .warning
                .clone()
                .or_else(|| self.sleep_note.clone())
                .or_else(|| self.keep_awake_warning.clone()),
        }
    }
}

// ------------------------------------------------------------------ the job

/// Why a run stopped before the end.
enum Stop {
    /// Paused (by her, the battery or a stage that cannot go on), with the reason.
    Paused(Option<String>),
    /// The case locked: the vault is gone, nothing more can be written.
    Locked,
    /// A whole stage failed.
    Failed(ApiError),
    /// The AI helper could not be started (or kept failing) after every new try: its steps
    /// are skipped with this reason and the rest of the run goes on.
    NoModel(String),
}

type Step<T> = Result<T, Stop>;

struct Runner<'a> {
    core: &'a Arc<Core>,
    ctx: &'a JobCtx,
    run_id: String,
    generation: u64,
    engines: Arc<dyn Engines>,
    tracker: Arc<Mutex<Tracker>>,
    /// Why the heartbeat paused the run (low battery, a full disk).
    auto_pause: Arc<Mutex<Option<String>>>,
    done: HashSet<String>,
    speed: SpeedProfile,
    text: Option<Arc<dyn TextModel>>,
    pick: Result<AssistantPick, String>,
    /// What the run was asked to do, with the unit in progress (kept in the vault).
    record: RunRecord,
    waits: RetryWaits,
    /// Units in a row the AI helper failed on.
    failed_in_a_row: u32,
    /// The speech files could not be downloaded: stage 3 is skipped with this reason.
    speech_skip: Option<String>,
}

fn run_job(
    core: &Arc<Core>,
    ctx: &JobCtx,
    run_id: String,
    generation: u64,
    engines: Arc<dyn Engines>,
) {
    let awake = KeepAwake::start();
    let keep_awake_warning =
        (awake.is_none() && keep_awake_supported()).then(|| NO_KEEP_AWAKE_WARNING.to_string());
    let tracker = Arc::new(Mutex::new(Tracker {
        job: ctx.id.clone(),
        run_id: run_id.clone(),
        stages: Vec::new(),
        stage: OvernightStageId::Prepare,
        activity: "Getting ready".into(),
        warning: None,
        keep_awake_warning,
        sleep_note: None,
        total_s: 0.0,
        done_s: 0.0,
        left_s: BTreeMap::new(),
        current: None,
        measured: BTreeMap::new(),
        last_fraction: 0.0,
        last_left: None,
    }));
    let auto_pause = Arc::new(Mutex::new(None));
    let stop_heartbeat = Arc::new(AtomicBool::new(false));
    // Stops the heartbeat even if the run panics (the job then reports itself failed).
    let _stop_on_exit = StopOnDrop(Arc::clone(&stop_heartbeat));
    let heartbeat = spawn_heartbeat(
        Arc::clone(core),
        Arc::clone(&tracker),
        Arc::clone(&ctx.cancel),
        Arc::clone(&auto_pause),
        Arc::clone(&stop_heartbeat),
        Arc::clone(&engines),
        generation,
        core.case_dir(),
        core.opts.models_dir.clone(),
    );

    let mut runner = Runner {
        core,
        ctx,
        run_id: run_id.clone(),
        generation,
        pick: engines.assistant(core),
        engines,
        tracker,
        auto_pause,
        done: HashSet::new(),
        speed: core.speed(),
        text: None,
        record: RunRecord::default(),
        waits: lock(&core.overnight.waits).clone(),
        failed_in_a_row: 0,
        speech_skip: None,
    };
    let result = runner.run();
    stop_heartbeat.store(true, Ordering::SeqCst);
    if let Some(h) = heartbeat {
        let _ = h.join();
    }
    runner.text = None;
    drop(awake);

    let job = ctx.id.clone();
    let done = match result {
        Ok(changes) => OvernightDone {
            job,
            run_id: run_id.clone(),
            outcome: OvernightOutcome::Finished,
            changes,
            stop_reason: None,
            error: None,
            locks_now: true,
        },
        Err(Stop::Paused(reason)) => {
            runner.finish_paused(reason.as_deref());
            OvernightDone {
                job,
                run_id: run_id.clone(),
                outcome: OvernightOutcome::Paused,
                changes: Vec::new(),
                stop_reason: reason,
                error: None,
                locks_now: false,
            }
        }
        Err(Stop::Locked) => {
            lock(&core.overnight.locked_runs).insert(run_id.clone());
            OvernightDone {
                job,
                run_id: run_id.clone(),
                outcome: OvernightOutcome::Paused,
                changes: Vec::new(),
                stop_reason: Some(LOCKED_REASON.into()),
                error: None,
                locks_now: false,
            }
        }
        Err(Stop::NoModel(reason)) => {
            // Only reached if a stage forgot to turn it into a skip: report it as a failure.
            let err = ApiError::new(ErrorCode::Internal, reason);
            let stage = lock(&runner.tracker).stage;
            let _ = core.with_vault_mut(|open| {
                Ok(open.vault.set_run_state(
                    &run_id,
                    RunState::Failed.as_str(),
                    Some(&err.message),
                    stage.as_str(),
                )?)
            });
            OvernightDone {
                job,
                run_id: run_id.clone(),
                outcome: OvernightOutcome::Failed,
                changes: Vec::new(),
                stop_reason: Some(err.message.clone()),
                error: Some(err),
                locks_now: false,
            }
        }
        Err(Stop::Failed(err)) => {
            let stage = lock(&runner.tracker).stage;
            let _ = core.with_vault_mut(|open| {
                Ok(open.vault.set_run_state(
                    &run_id,
                    RunState::Failed.as_str(),
                    Some(&err.message),
                    stage.as_str(),
                )?)
            });
            OvernightDone {
                job,
                run_id: run_id.clone(),
                outcome: OvernightOutcome::Failed,
                changes: Vec::new(),
                stop_reason: Some(err.message.clone()),
                error: Some(err),
                locks_now: false,
            }
        }
    };
    lock(&core.overnight.live).take();
    // The job is over once she hears it is: Continue or Ask right after the event must not
    // find it still running (the job thread removes it again, harmlessly).
    core.end_job(&ctx.id);
    let locks_now = done.locks_now;
    core.emit("overnight-done", &done);
    if locks_now {
        core.lock_case(crate::types::LockReason::OvernightDone);
    }
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Sends progress every 2 s; every 60 s reads the battery and the case folder's free space
/// (pausing the run before it runs out), and notices when the computer was asleep (a gap
/// between two beats of the wall clock).
#[allow(clippy::too_many_arguments)]
fn spawn_heartbeat(
    core: Arc<Core>,
    tracker: Arc<Mutex<Tracker>>,
    cancel: Arc<AtomicBool>,
    auto_pause: Arc<Mutex<Option<String>>>,
    stop: Arc<AtomicBool>,
    engines: Arc<dyn Engines>,
    generation: u64,
    case_dir: Option<PathBuf>,
    models_dir: PathBuf,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("evault-overnight-beat".into())
        .spawn(move || {
            let mut last_power: Option<Instant> = None;
            let mut last_emit = Instant::now();
            let mut last_beat = Utc::now();
            while !stop.load(Ordering::SeqCst) && core.generation() == generation {
                let now = Utc::now();
                if (now - last_beat).num_seconds() >= SLEEP_GAP_S {
                    let note = sleep_words(last_beat, now, core.tz().ok());
                    let mut t = lock(&tracker);
                    t.sleep_note = Some(format!(
                        "{note} The review was paused while it slept and is going again now. \
                         Keep the lid open and the charger in."
                    ));
                }
                last_beat = now;
                if last_power.is_none_or(|t| t.elapsed() >= POWER_EVERY) {
                    last_power = Some(Instant::now());
                    let mut p = engines.power(case_dir.as_deref());
                    // The AI helper files' drive too (often C: while the case is elsewhere).
                    if p.models_free_disk_bytes.is_none() {
                        p.models_free_disk_bytes = crate::power::free_space(&models_dir);
                    }
                    let pause = match (p.on_ac_power, p.battery_percent) {
                        (Some(false), Some(pct)) if pct < LOW_BATTERY_PERCENT => {
                            Some(BATTERY_LOW_REASON)
                        }
                        _ if p.free_disk_bytes.is_some_and(|b| b < LOW_DISK_BYTES) => {
                            Some(DISK_LOW_REASON)
                        }
                        _ if p.models_free_disk_bytes.is_some_and(|b| b < LOW_DISK_BYTES) => {
                            Some(MODELS_DISK_LOW_REASON)
                        }
                        _ => None,
                    };
                    if let Some(reason) = pause {
                        *lock(&auto_pause) = Some(reason.to_string());
                        cancel.store(true, Ordering::SeqCst);
                    }
                    let warning = match p.on_ac_power {
                        Some(false) if pause.is_none() => Some(ON_BATTERY_WARNING.to_string()),
                        _ => None,
                    };
                    lock(&tracker).warning = warning;
                }
                if last_emit.elapsed() >= PROGRESS_EVERY {
                    last_emit = Instant::now();
                    let p = lock(&tracker).snapshot();
                    publish(&core, p);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        })
        .ok()
}

/// "2 minutes", "30 seconds": a wait in her words (rounded up).
fn wait_words(d: Duration) -> String {
    let s = d.as_secs_f64().ceil() as u64;
    if s < 60 {
        format!("{s} second{}", if s == 1 { "" } else { "s" })
    } else {
        let m = s.div_ceil(60);
        format!("{m} minute{}", if m == 1 { "" } else { "s" })
    }
}

/// An error sentence made to sit inside another sentence ("The download failed." ->
/// "the download failed").
fn lower_first(s: &str) -> String {
    let t = s.trim().trim_end_matches('.');
    let mut c = t.chars();
    match c.next() {
        Some(f) if c.clone().next().is_some_and(char::is_lowercase) => {
            f.to_lowercase().chain(c).collect()
        }
        Some(f) => std::iter::once(f).chain(c).collect(),
        None => String::new(),
    }
}

/// "The computer went to sleep at 11:42 PM and woke at 6:50 AM."
fn sleep_words(from: DateTime<Utc>, to: DateTime<Utc>, tz: Option<Tz>) -> String {
    let tz = tz.unwrap_or(chrono_tz::UTC);
    format!(
        "The computer went to sleep at {} and woke at {}.",
        from.with_timezone(&tz).format("%-I:%M %p"),
        to.with_timezone(&tz).format("%-I:%M %p")
    )
}

fn publish(core: &Core, p: OvernightProgress) {
    {
        let mut live = lock(&core.overnight.live);
        if let Some(l) = live.as_mut()
            && l.job == p.job
        {
            l.progress = Some(p.clone());
        }
    }
    core.emit("overnight-progress", &p);
}

impl Runner<'_> {
    fn locked(&self) -> bool {
        self.core.generation() != self.generation
    }

    /// Maps a vault call's error: a lock wins over everything.
    fn vault_err(&self, e: ApiError) -> Stop {
        if self.locked() || e.code == ErrorCode::NoCaseOpen {
            Stop::Locked
        } else {
            Stop::Failed(e)
        }
    }

    fn stopped(&self) -> Option<Stop> {
        if self.locked() {
            return Some(Stop::Locked);
        }
        if self.ctx.cancelled() {
            let reason = lock(&self.auto_pause)
                .clone()
                .unwrap_or_else(|| PAUSED_REASON.into());
            return Some(Stop::Paused(Some(reason)));
        }
        None
    }

    fn check(&self) -> Step<()> {
        match self.stopped() {
            Some(s) => Err(s),
            None => Ok(()),
        }
    }

    fn with_vault<T>(&self, f: impl FnOnce(&Vault) -> ApiResult<T>) -> Step<T> {
        self.core
            .with_vault(|open| f(&open.vault))
            .map_err(|e| self.vault_err(e))
    }

    fn with_vault_mut<T>(&self, f: impl FnOnce(&mut Vault) -> ApiResult<T>) -> Step<T> {
        self.core
            .with_vault_mut(|open| f(&mut open.vault))
            .map_err(|e| self.vault_err(e))
    }

    fn emit_now(&self) {
        if self.locked() {
            return;
        }
        let p = lock(&self.tracker).snapshot();
        publish(self.core, p);
    }

    fn set_stage(&self, id: OvernightStageId, state: StageState, note: Option<String>) {
        if state == StageState::Now && lock(&self.tracker).stage != id {
            // Kept in the vault too, so after a crash Case home can say which step it
            // stopped at (bookkeeping only; a failure here changes nothing she sees now).
            let run = self.run_id.clone();
            let _ = self
                .core
                .with_vault_mut(|open| Ok(open.vault.touch_run(&run, id.as_str())?));
        }
        let mut t = lock(&self.tracker);
        if state == StageState::Now {
            t.stage = id;
        }
        if let Some(s) = t.stages.iter_mut().find(|s| s.id == id) {
            s.state = state;
            if note.is_some() {
                s.note = note;
            }
        }
    }

    fn begin_unit(&self, stage: OvernightStageId, est_s: f64, activity: String) {
        let mut t = lock(&self.tracker);
        t.activity = activity;
        t.begin(UnitEst { stage, est_s });
    }

    fn end_unit(&self, stage: OvernightStageId) {
        {
            let mut t = lock(&self.tracker);
            t.end();
            if let Some(s) = t.stages.iter_mut().find(|s| s.id == stage) {
                s.units_done += 1;
            }
        }
        self.emit_now();
    }

    fn save(&mut self, unit: UnitSave) -> Step<()> {
        let key = unit.unit_key.clone();
        let run = self.run_id.clone();
        self.with_vault_mut(|v| Ok(v.save_unit(&run, &unit)?))?;
        self.done.insert(key);
        Ok(())
    }

    fn save_simple(
        &mut self,
        key: String,
        stage: OvernightStageId,
        state: UnitState,
        detail: Option<String>,
        ms: u64,
        rows: Vec<ReviewRow>,
    ) -> Step<()> {
        self.save(UnitSave {
            unit_key: key,
            stage: stage.as_str().to_string(),
            state,
            detail,
            ms,
            rows,
        })
    }

    /// Notes a stage skipped for a reason she should know about ("Things to check").
    fn note_skip(&mut self, stage: OvernightStageId, reason: &str) -> Step<()> {
        self.set_stage(stage, StageState::Skipped, Some(reason.to_string()));
        {
            // Its work is not coming: out of the time left and the progress.
            let mut t = lock(&self.tracker);
            if let Some(left) = t.left_s.remove(&stage) {
                t.total_s = (t.total_s - left).max(t.done_s);
            }
        }
        let key = format!("skip:{}", stage.as_str());
        if self.done.contains(&key) {
            return Ok(());
        }
        self.save_simple(
            key,
            stage,
            UnitState::Skipped,
            Some(reason.to_string()),
            0,
            Vec::new(),
        )
    }

    /// The AI helper, loaded once. A load that fails is tried again after a wait
    /// ([`MODEL_WAITS_S`]); when it still fails, `Stop::NoModel` (its steps are skipped).
    fn text_model(&mut self) -> Step<Arc<dyn TextModel>> {
        if let Some(m) = &self.text {
            return Ok(Arc::clone(m));
        }
        let pick = self.pick.clone().map_err(Stop::NoModel)?;
        let mut waits = self.waits.model.clone().into_iter();
        loop {
            match self.engines.load_text(self.core, &pick, self.generation) {
                Ok(m) => {
                    self.text = Some(Arc::clone(&m));
                    return Ok(m);
                }
                Err(_) if self.locked() => return Err(Stop::Locked),
                Err(e) => {
                    self.check()?;
                    match waits.next() {
                        Some(w) => self.wait_to_retry("The AI helper didn't start.", w)?,
                        None => {
                            return Err(Stop::NoModel(format!(
                                "The AI helper couldn't start on this computer ({}). If it \
                                 happens again, restart the computer, close other apps and \
                                 run the review again.",
                                lower_first(&e.message)
                            )));
                        }
                    }
                }
            }
        }
    }

    /// Generates with the run's model; a lock or pause wins over the model's own error. When
    /// the AI helper stops unexpectedly (its process died, it reported an error, it hung), it
    /// is started again and the same request is sent again, after a wait, a few times; what
    /// is still an error after that is returned for the caller to save as a failed unit.
    fn generate(
        &mut self,
        req: &GenerateRequest,
        raw: &mut String,
    ) -> Step<Result<GenStats, LlmError>> {
        let mut waits = self.waits.model.clone().into_iter();
        loop {
            let model = self.text_model()?;
            raw.zeroize();
            raw.clear();
            let out = model.generate(req, &mut |t| raw.push_str(t), &self.ctx.cancel);
            if let Some(s) = self.stopped() {
                raw.zeroize();
                return Err(s);
            }
            match &out {
                Err(LlmError::WorkerDied(_) | LlmError::Worker(_) | LlmError::Io(_)) => {
                    // A new worker for the next try (the shared one is started again).
                    self.text = None;
                    match waits.next() {
                        Some(w) => {
                            raw.zeroize();
                            self.wait_to_retry("The AI helper stopped unexpectedly.", w)?;
                        }
                        None => return Ok(out),
                    }
                }
                _ => return Ok(out),
            }
        }
    }

    /// Waits `wait` before a new try, saying so in the activity line with a countdown. A
    /// pause or a lock ends the wait at once.
    fn wait_to_retry(&self, why: &str, wait: Duration) -> Step<()> {
        let until = Instant::now() + wait;
        loop {
            self.check()?;
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            lock(&self.tracker).activity = format!("{why} Trying again in {}.", wait_words(left));
            std::thread::sleep(left.min(Duration::from_millis(200)));
        }
    }

    /// Notes that `key` is being worked on (in the vault, so a crash is remembered). Returns
    /// false when this unit was already started [`MAX_TRIES`] times without finishing: it is
    /// then saved as not read (it shows under "Things to check") and the run moves on.
    fn attempt(&mut self, key: &str, stage: OvernightStageId, what: &str) -> Step<bool> {
        let tries = if self.record.attempt.as_deref() == Some(key) {
            self.record.attempts + 1
        } else {
            1
        };
        if tries > MAX_TRIES {
            self.save_simple(
                key.to_string(),
                stage,
                UnitState::Failed,
                Some(format!(
                    "The app stopped each time it worked on {what}, so it was skipped. Your \
                     case file is safe."
                )),
                0,
                Vec::new(),
            )?;
            self.record.attempt = None;
            self.record.attempts = 0;
            return Ok(false);
        }
        self.record.attempt = Some(key.to_string());
        self.record.attempts = tries;
        self.save_record()?;
        Ok(true)
    }

    /// Writes the run's record (plan, unit in progress, notes) back to the vault.
    fn save_record(&self) -> Step<()> {
        let json = serde_json::to_string(&self.record)
            .map_err(|e| Stop::Failed(ApiError::internal(format!("plan: {e}"))))?;
        let run = self.run_id.clone();
        self.with_vault_mut(|v| Ok(v.set_run_plan(&run, &json)?))
    }

    /// A line for the done card (kept with the run, so a pause does not lose it).
    fn morning_note(&mut self, line: String) {
        if !self.record.notes.contains(&line) {
            self.record.notes.push(line);
            let _ = self.save_record();
        }
    }

    /// The AI helper failed on a unit after every new try: counted, and after
    /// [`MAX_FAILED_IN_A_ROW`] in a row its remaining steps are skipped.
    fn model_unit_failed(&mut self, e: &LlmError) -> Step<String> {
        self.failed_in_a_row += 1;
        if self.failed_in_a_row >= MAX_FAILED_IN_A_ROW {
            return Err(Stop::NoModel(format!(
                "The AI helper kept stopping on this computer ({e}). If it happens again, \
                 restart the computer, close other apps and run the review again."
            )));
        }
        Ok("The AI helper stopped while working on this part, so it was skipped.".into())
    }

    // -------------------------------------------------------------- the run

    fn run(&mut self) -> Step<Vec<String>> {
        let tz = self.core.tz().map_err(Stop::Failed)?;
        let run_id = self.run_id.clone();
        let (read, copyable, units, record) = self.with_vault(|v| {
            let read = CaseRead::load(v, tz)?;
            let copyable = copyable_months(v, read.last_finished())?;
            let units = v.review_units(&run_id)?;
            let record = v
                .review_run(&run_id)?
                .map(|r| run_record(&r))
                .unwrap_or_default();
            Ok((read, copyable, units, record))
        })?;
        self.done = units.iter().map(|u| u.unit_key.clone()).collect();
        self.record = record;
        let speed_known = lock(&self.core.config).overnight.speed.is_some();
        let planned = plan_from(
            self.core,
            self.engines.as_ref(),
            &read,
            &copyable,
            speed_known,
        );
        self.init_tracker(&planned, &read, &copyable);
        self.emit_now();

        let speed_before = self.speed.clone();
        self.prepare(&read)?;
        if self.speed != speed_before {
            // The speed check measured this computer: the rest of the run is estimated again
            // with its numbers, so the progress and the time left follow what it really does.
            let planned = plan_from(self.core, self.engines.as_ref(), &read, &copyable, true);
            self.init_tracker(&planned, &read, &copyable);
            self.emit_now();
        }
        self.documents(&read, planned.ocr.as_deref())?;
        self.voice_notes(&read)?;
        self.questions(tz)?;
        self.months(tz)?;
        self.assemble_and_finish(tz)
    }

    fn init_tracker(
        &self,
        planned: &Planned,
        read: &CaseRead,
        copyable: &HashMap<String, (String, u32)>,
    ) {
        let s = &self.speed;
        let mut stages = planned.stages.clone();
        let mut left: BTreeMap<OvernightStageId, f64> = BTreeMap::new();
        let mut done_s = 0.0;
        let mut add =
            |stage: OvernightStageId, est: f64, done: bool, stages: &mut Vec<OvernightStage>| {
                if done {
                    done_s += est;
                    if let Some(st) = stages.iter_mut().find(|x| x.id == stage) {
                        st.units_done += 1;
                    }
                } else {
                    *left.entry(stage).or_default() += est;
                }
            };
        if !speed_known_in(self.core) && planned.assistant.is_ok() {
            add(
                OvernightStageId::Prepare,
                SPEED_CHECK_S,
                self.done.contains("speed"),
                &mut stages,
            );
        }
        if planned.ocr.is_some() {
            for d in &read.docs_needing {
                let pages = f64::from(d.page_count.unwrap_or(1).clamp(1, MAX_OCR_PAGES));
                add(
                    OvernightStageId::Documents,
                    pages * s.s_per_document_page,
                    self.done.contains(&format!("doc:{}", d.id)),
                    &mut stages,
                );
            }
        }
        for (i, a) in read.audio_needing.iter().enumerate() {
            let load = if i == 0 { s.speech_load_s } else { 0.0 };
            add(
                OvernightStageId::VoiceNotes,
                load + guess_minutes(a.file_name.as_deref(), a.size_bytes) * s.s_per_audio_minute,
                self.done.contains(&format!("voice:{}", a.sha256.0)),
                &mut stages,
            );
        }
        let speakers = self.core.speakers_present();
        for (i, r) in read.recordings_to_listen(speakers).iter().enumerate() {
            let load = if i == 0 && read.audio_needing.is_empty() {
                s.speech_load_s
            } else {
                0.0
            };
            let per = s.s_per_audio_minute
                + if speakers {
                    s.s_per_separate_minute
                } else {
                    0.0
                };
            add(
                OvernightStageId::VoiceNotes,
                load + recording_minutes(r) * per,
                self.done.contains(&format!("recording:{}", r.id)),
                &mut stages,
            );
        }
        if planned.assistant.is_ok() {
            let per_q = work_seconds(
                &WorkLeft {
                    questions: 1.0,
                    ..WorkLeft::default()
                },
                s,
            );
            let first = s.assistant_load_s
                + work_seconds(
                    &WorkLeft {
                        question_instructions: true,
                        questions: 1.0,
                        ..WorkLeft::default()
                    },
                    s,
                )
                - per_q;
            for (i, q) in case_assistant::starters().iter().enumerate() {
                add(
                    OvernightStageId::Questions,
                    per_q + if i == 0 { first } else { 0.0 },
                    self.done.contains(&format!("q:{}", q.id)),
                    &mut stages,
                );
            }
            let per_b = work_seconds(
                &WorkLeft {
                    batches: 1.0,
                    ..WorkLeft::default()
                },
                s,
            );
            for m in read.months() {
                if copy_from(copyable, &m) {
                    continue;
                }
                for b in &m.batches {
                    add(
                        OvernightStageId::Months,
                        per_b,
                        self.done.contains(&batch_key(&m, b)),
                        &mut stages,
                    );
                }
            }
        }
        add(OvernightStageId::Assemble, ASSEMBLE_S, false, &mut stages);
        let mut t = lock(&self.tracker);
        // Planned again mid-run: stages already started keep what they show.
        for st in &mut stages {
            if let Some(old) = t
                .stages
                .iter()
                .find(|o| o.id == st.id && o.state != StageState::Later)
            {
                st.state = old.state;
                st.note = old.note.clone();
            }
        }
        t.total_s = done_s + left.values().sum::<f64>();
        t.done_s = done_s;
        t.left_s = left;
        t.stages = stages;
    }

    // -------------------------------------------------------------- stage 1

    fn prepare(&mut self, read: &CaseRead) -> Step<()> {
        let id = OvernightStageId::Prepare;
        let mut any = false;
        if let Ok(pick) = self.pick.clone()
            && !pick.present
        {
            any = true;
            self.set_stage(id, StageState::Now, None);
            match self.download(ModelKind::Assistant, &pick.id, "the AI helper", pick.bytes)? {
                Ok(()) => self.pick = self.engines.assistant(self.core),
                Err(e) => {
                    // Reading documents and listening to voice notes need no AI helper: they
                    // still run tonight, and the review is put together from what they did.
                    self.pick = Err(format!(
                        "The AI helper files could not be downloaded ({}), so this step was \
                         skipped. Check the internet connection and run the review again; the \
                         download picks up where it stopped.",
                        lower_first(&e.message)
                    ));
                    self.morning_note(
                        "The AI helper files could not be downloaded, so the questions and the \
                         month-by-month reading were skipped. Run the review again tonight to \
                         do them."
                            .into(),
                    );
                }
            }
        }
        let speech = self.engines.speech(self.core);
        // Recordings without a transcript or a speaker separation want the speech files and
        // the speaker files (one download fetches whatever is missing).
        let recordings_waiting = !read.recordings_needing_any.is_empty();
        let speakers_missing = recordings_waiting && !self.core.speakers_present();
        if ((!read.audio_needing.is_empty() || recordings_waiting) && !speech.present)
            || speakers_missing
        {
            any = true;
            self.set_stage(id, StageState::Now, None);
            if let Err(e) = self.download(
                ModelKind::Speech,
                &speech.id,
                "the speech files",
                speech.bytes,
            )? {
                let what = listened_what(!read.audio_needing.is_empty(), recordings_waiting);
                self.speech_skip = Some(format!(
                    "The speech files could not be downloaded ({}), so the {what} were not \
                     listened to. Run the review again to do them.",
                    lower_first(&e.message)
                ));
                self.morning_note(format!(
                    "The speech files could not be downloaded, so the {what} were not \
                     listened to. Run the review again tonight to do them."
                ));
            }
        }
        if !speed_known_in(self.core)
            && let Ok(pick) = self.pick.clone()
            && pick.present
            && !self.done.contains("speed")
        {
            any = true;
            self.set_stage(id, StageState::Now, None);
            self.begin_unit(id, SPEED_CHECK_S, "Checking this computer's speed".into());
            let started = Instant::now();
            let mut progress = |_: &str, _: u32, _: u32| {};
            let measured = crate::speed::measure(
                self.core,
                self.engines.as_ref(),
                &pick,
                self.generation,
                &self.ctx.cancel,
                &mut progress,
            );
            self.check()?;
            // The speed check is a nicety: on an error the defaults stay and the run goes on.
            if let Ok(p) = measured {
                self.core.store_speed(&p);
                self.speed = p;
            }
            self.save_simple(
                "speed".into(),
                id,
                UnitState::Done,
                None,
                started.elapsed().as_millis() as u64,
                Vec::new(),
            )?;
            self.end_unit(id);
        }
        if any {
            self.set_stage(id, StageState::Done, None);
        }
        Ok(())
    }

    /// Downloads a missing model file. A download that stops (Wi-Fi drops out at night, the
    /// computer slept) is tried again after a wait, picking up where it stopped, for about 40
    /// minutes ([`DOWNLOAD_WAITS_S`]). The inner error is returned when it still fails: the
    /// steps that need the file are then skipped and the rest of the night goes on.
    fn download(
        &mut self,
        kind: ModelKind,
        model_id: &str,
        what: &str,
        bytes: u64,
    ) -> Step<Result<(), ApiError>> {
        let id = OvernightStageId::Prepare;
        // A download that cannot fit pauses the night with plain words now, instead of
        // failing part way through at 3 AM.
        // Bytes already downloaded (a `.part` file from an earlier try) need no new room.
        let needed = bytes
            .saturating_sub(partial_bytes(&self.core.opts.models_dir))
            .saturating_add(LOW_DISK_BYTES);
        if self
            .core
            .power_now(self.engines.as_ref())
            .models_free_disk_bytes
            .is_some_and(|free| free < needed)
        {
            return Err(Stop::Paused(Some(download_disk_low_reason(what, needed))));
        }
        let key = format!("file:{model_id}");
        self.begin_unit(id, 0.0, format!("Downloading {what}"));
        let started = Instant::now();
        let tracker = Arc::clone(&self.tracker);
        let what_owned = what.to_string();
        let progress = move |done: u64, total: u64| {
            let gb = |b: u64| b as f64 / 1_000_000_000.0;
            lock(&tracker).activity = format!(
                "Downloading {what_owned}: {:.1} of {:.1} GB",
                gb(done),
                gb(total)
            );
        };
        let mut waits = self.waits.download.clone().into_iter();
        let result = loop {
            let result =
                self.engines
                    .download(self.core, kind, &self.ctx.id, &progress, &self.ctx.cancel);
            self.check()?;
            match result {
                Ok(()) => break Ok(()),
                Err(e) if e.code == ErrorCode::Unsupported => break Err(e),
                Err(e) => match waits.next() {
                    Some(w) => self.wait_to_retry(
                        &format!(
                            "The download of {what} stopped (the internet connection may have \
                             dropped). It picks up where it stopped."
                        ),
                        w,
                    )?,
                    None => break Err(e),
                },
            }
        };
        if result.is_ok() && !self.done.contains(&key) {
            self.save_simple(
                key,
                id,
                UnitState::Done,
                None,
                started.elapsed().as_millis() as u64,
                Vec::new(),
            )?;
        }
        self.end_unit(id);
        Ok(result)
    }

    /// The speech model, loaded (tried again after a wait when it does not start). The inner
    /// error is the reason stage 3 is skipped.
    fn load_speech(&mut self) -> Step<Result<Arc<dyn SpeechModel>, String>> {
        let mut waits = self.waits.model.clone().into_iter();
        loop {
            match self.engines.load_speech(self.core) {
                Ok(m) => return Ok(Ok(m)),
                Err(_) if self.locked() => return Err(Stop::Locked),
                Err(e) => {
                    self.check()?;
                    match waits.next() {
                        Some(w) => self.wait_to_retry("The app couldn't start listening.", w)?,
                        None => {
                            return Ok(Err(format!(
                                "The app couldn't start listening to voice notes on this \
                                 computer ({}), so they were not listened to. The other steps \
                                 went ahead.",
                                lower_first(&e.message)
                            )));
                        }
                    }
                }
            }
        }
    }

    /// The AI helper's steps are skipped for `reason` (the questions, if this is where it
    /// happened, and the months).
    fn skip_model_steps(&mut self, stage: OvernightStageId, reason: String) -> Step<()> {
        self.text = None;
        self.pick = Err(reason.clone());
        self.morning_note(
            "The AI helper stopped working during the night, so some questions or months were \
             not read. Run the review again tonight to finish them."
                .into(),
        );
        self.note_skip(stage, &reason)
    }

    // -------------------------------------------------------------- stage 2

    fn documents(&mut self, read: &CaseRead, ocr: Option<&str>) -> Step<()> {
        let id = OvernightStageId::Documents;
        if read.docs_needing.is_empty() {
            return Ok(());
        }
        let Some(engine) = ocr else {
            return self.note_skip(
                id,
                "This computer can't read text from pictures (no reading language installed).",
            );
        };
        self.set_stage(id, StageState::Now, None);
        let n = read.docs_needing.len();
        let mut read_ok = 0u64;
        for (i, d) in read.docs_needing.iter().enumerate() {
            let key = format!("doc:{}", d.id);
            if self.done.contains(&key) {
                continue;
            }
            self.check()?;
            if !self.attempt(&key, id, "this document picture")? {
                continue;
            }
            let pages = d.page_count.unwrap_or(1).clamp(1, MAX_OCR_PAGES);
            self.begin_unit(
                id,
                f64::from(pages) * self.speed.s_per_document_page,
                format!("Reading text from document {} of {n}", i + 1),
            );
            let started = Instant::now();
            let doc_id = d.id.clone();
            let bytes = match self.with_vault(|v| Ok(v.document_bytes(&doc_id)?)) {
                Ok(b) => b,
                // One stored copy that cannot be read (a cloud-only file while offline, a
                // copy an antivirus took away) is noted and skipped; the run goes on.
                Err(Stop::Failed(_)) => {
                    self.save_simple(
                        key,
                        id,
                        UnitState::Failed,
                        Some(
                            "The stored copy of this document could not be read. Use \
                             \u{201c}Check this case\u{201d} in Settings."
                                .into(),
                        ),
                        started.elapsed().as_millis() as u64,
                        Vec::new(),
                    )?;
                    self.end_unit(id);
                    continue;
                }
                Err(stop) => return Err(stop),
            };
            let text = self
                .engines
                .read_picture(&bytes, &d.kind, d.page_count, &self.ctx.cancel);
            drop(bytes);
            self.check()?;
            let ms = started.elapsed().as_millis() as u64;
            match text {
                Ok(t) if !t.trim().is_empty() => {
                    read_ok += 1;
                    self.save_simple(
                        key,
                        id,
                        UnitState::Done,
                        None,
                        ms,
                        vec![ReviewRow::DocumentText {
                            document_id: d.id.clone(),
                            method: format!("Ocr:{engine}"),
                            text: t,
                        }],
                    )?;
                }
                Ok(_) => self.save_simple(
                    key,
                    id,
                    UnitState::Failed,
                    Some("No text was found in the picture.".into()),
                    ms,
                    Vec::new(),
                )?,
                Err(reason) => self.save_simple(
                    key,
                    id,
                    UnitState::Failed,
                    Some(crate::error::sentence(&reason)),
                    ms,
                    Vec::new(),
                )?,
            }
            self.end_unit(id);
        }
        self.set_stage(
            id,
            StageState::Done,
            Some(format!("{read_ok} of {n} document pictures read")),
        );
        Ok(())
    }

    // -------------------------------------------------------------- stage 3

    fn voice_notes(&mut self, read: &CaseRead) -> Step<()> {
        let id = OvernightStageId::VoiceNotes;
        let speakers_here = self.core.speakers_present();
        let recordings: Vec<vault_core::Recording> =
            read.recordings_to_listen(speakers_here).to_vec();
        if read.audio_needing.is_empty() && recordings.is_empty() {
            return Ok(());
        }
        if let Some(reason) = self.speech_skip.clone() {
            return self.note_skip(id, &reason);
        }
        if !self.engines.speech(self.core).present {
            return self.note_skip(id, "The speech files are not on this computer.");
        }
        self.set_stage(id, StageState::Now, None);
        // The same list, listening and saving as `transcribe_run` (docs/OVERNIGHT.md section 9,
        // integration join 2); only the save also writes this run's checkpoint row.
        let notes = if read.audio_needing.is_empty() {
            Vec::new()
        } else {
            self.core
                .voice_notes_pending()
                .map_err(|e| self.vault_err(e))?
        };
        let n = notes.len();
        let mut speech: Option<Arc<dyn SpeechModel>> = None;
        let mut ok = 0u64;
        for (i, note) in notes.iter().enumerate() {
            let key = format!("voice:{}", note.audio.sha256.0);
            if self.done.contains(&key) {
                continue;
            }
            self.check()?;
            if !self.attempt(&key, id, "this voice note")? {
                continue;
            }
            let minutes = guess_minutes(note.audio.file_name.as_deref(), note.audio.size_bytes);
            let load = if speech.is_none() {
                self.speed.speech_load_s
            } else {
                0.0
            };
            self.begin_unit(
                id,
                load + minutes * self.speed.s_per_audio_minute,
                crate::transcription::listening_words(i, n),
            );
            let started = Instant::now();
            let model = match &speech {
                Some(m) => Arc::clone(m),
                None => match self.load_speech()? {
                    Ok(m) => {
                        speech = Some(Arc::clone(&m));
                        m
                    }
                    Err(reason) => {
                        self.end_unit(id);
                        self.morning_note(
                            "The app couldn't listen to voice notes on this computer, so they \
                             were skipped. The other steps went ahead."
                                .into(),
                        );
                        return self.note_skip(id, &reason);
                    }
                },
            };
            let run = self.run_id.clone();
            let unit_key = key.clone();
            // The transcript is saved on its own (Vault::save_transcript audits it), then the
            // unit row; a crash between the two only means the unit row is missing, and the
            // note is no longer listed as needing a transcript (contract change B3).
            let mut save = |v: &mut Vault,
                            note: &crate::transcription::PendingVoiceNote,
                            t: &Transcript|
             -> ApiResult<()> {
                v.save_transcript(&note.audio.sha256, t)?;
                v.save_unit(
                    &run,
                    &UnitSave {
                        unit_key: unit_key.clone(),
                        stage: id.as_str().to_string(),
                        state: UnitState::Done,
                        detail: None,
                        ms: started.elapsed().as_millis() as u64,
                        rows: Vec::new(),
                    },
                )?;
                Ok(())
            };
            let result =
                self.core
                    .transcribe_voice_note(model.as_ref(), note, &self.ctx.cancel, &mut save);
            if let Some(stop) = self.stopped() {
                return Err(stop);
            }
            let ms = started.elapsed().as_millis() as u64;
            match result {
                Ok(Ok(_)) => {
                    ok += 1;
                    self.done.insert(key);
                }
                Ok(Err(failure)) => {
                    self.save_simple(
                        key,
                        id,
                        UnitState::Failed,
                        Some(failure.reason),
                        ms,
                        Vec::new(),
                    )?;
                }
                Err(e) if e.code == ErrorCode::Cancelled => {
                    return Err(self.stopped().unwrap_or(Stop::Paused(None)));
                }
                Err(e) if self.locked() || e.code == ErrorCode::NoCaseOpen => {
                    return Err(Stop::Locked);
                }
                Err(e) => {
                    // The speech engine itself stopped (not one voice note): stage 3 is
                    // skipped and the rest of the night goes on.
                    self.end_unit(id);
                    self.morning_note(
                        "Listening to voice notes stopped partway, so some were skipped. The \
                         other steps went ahead."
                            .into(),
                    );
                    return self.note_skip(
                        id,
                        &format!(
                            "Listening to voice notes stopped on this computer ({}). The other \
                             steps went ahead.",
                            lower_first(&e.message)
                        ),
                    );
                }
            }
            self.end_unit(id);
        }
        // Recordings: one unit each, `recording:<id>` (transcript and speaker separation saved
        // together, docs/RECORDINGS.md section 4.7).
        let m = recordings.len();
        let mut rec_ok = 0u64;
        let mut separator: Option<Option<Arc<dyn crate::recordings::SpeakerEngine>>> = None;
        for (i, r) in recordings.iter().enumerate() {
            let key = format!("recording:{}", r.id);
            if self.done.contains(&key) {
                rec_ok += 1;
                continue;
            }
            self.check()?;
            if !self.attempt(&key, id, "this recording")? {
                continue;
            }
            let load = if speech.is_none() {
                self.speed.speech_load_s
            } else {
                0.0
            };
            let per = self.speed.s_per_audio_minute
                + if speakers_here {
                    self.speed.s_per_separate_minute
                } else {
                    0.0
                };
            self.begin_unit(
                id,
                load + recording_minutes(r) * per,
                crate::recordings::listen_words(crate::recordings::ListenPhase::Listening, i, m),
            );
            let started = Instant::now();
            let model = match &speech {
                Some(m) => Arc::clone(m),
                None => match self.load_speech()? {
                    Ok(m) => {
                        speech = Some(Arc::clone(&m));
                        m
                    }
                    Err(reason) => {
                        self.end_unit(id);
                        self.morning_note(
                            "The app couldn't listen to recordings on this computer, so they \
                             were skipped. The other steps went ahead."
                                .into(),
                        );
                        return self.note_skip(id, &reason);
                    }
                },
            };
            if separator.is_none() {
                separator = Some(match self.core.load_speaker_engine() {
                    Ok(s) => s,
                    Err(_) => {
                        self.morning_note(
                            "The files that tell voices apart could not be opened, so the \
                             recordings were listened to without telling the voices apart."
                                .into(),
                        );
                        None
                    }
                });
            }
            let sep_engine = separator.clone().flatten();
            let run = self.run_id.clone();
            let unit_key = key.clone();
            let mut save =
                |v: &mut Vault,
                 rec: &vault_core::Recording,
                 t: &Transcript,
                 sep: Option<(&vault_core::SpeakerSeparation, &vault_core::SeparationIds)>|
                 -> ApiResult<()> {
                    v.save_listening(&rec.id, t, sep)?;
                    v.save_unit(
                        &run,
                        &UnitSave {
                            unit_key: unit_key.clone(),
                            stage: id.as_str().to_string(),
                            state: UnitState::Done,
                            detail: None,
                            ms: started.elapsed().as_millis() as u64,
                            rows: Vec::new(),
                        },
                    )?;
                    Ok(())
                };
            let mut on_phase = |phase: crate::recordings::ListenPhase| {
                if phase == crate::recordings::ListenPhase::Separating {
                    lock(&self.tracker).activity = crate::recordings::listen_words(phase, i, m);
                    self.emit_now();
                }
            };
            let result = self.core.listen_recording(
                model.as_ref(),
                sep_engine.as_deref(),
                r,
                &self.ctx.cancel,
                &mut on_phase,
                &mut save,
            );
            if let Some(stop) = self.stopped() {
                return Err(stop);
            }
            let ms = started.elapsed().as_millis() as u64;
            match result {
                Ok(Ok(_)) => {
                    rec_ok += 1;
                    self.done.insert(key);
                }
                Ok(Err(failure)) => {
                    self.save_simple(
                        key,
                        id,
                        UnitState::Failed,
                        Some(failure.reason),
                        ms,
                        Vec::new(),
                    )?;
                }
                Err(e) if e.code == ErrorCode::Cancelled => {
                    return Err(self.stopped().unwrap_or(Stop::Paused(None)));
                }
                Err(e) if self.locked() || e.code == ErrorCode::NoCaseOpen => {
                    return Err(Stop::Locked);
                }
                Err(e) => {
                    self.end_unit(id);
                    self.morning_note(
                        "Listening to recordings stopped partway, so some were skipped. The \
                         other steps went ahead."
                            .into(),
                    );
                    return self.note_skip(
                        id,
                        &format!(
                            "Listening to recordings stopped on this computer ({}). The other \
                             steps went ahead.",
                            lower_first(&e.message)
                        ),
                    );
                }
            }
            self.end_unit(id);
        }
        drop(separator);
        drop(speech);
        let note = match (n, m) {
            (_, 0) => format!("{ok} of {n} voice notes"),
            (0, _) => format!("{rec_ok} of {m} recordings"),
            _ => format!("{ok} of {n} voice notes, {rec_ok} of {m} recordings"),
        };
        self.set_stage(id, StageState::Done, Some(note));
        Ok(())
    }

    // -------------------------------------------------------------- stage 4

    fn questions(&mut self, tz: Tz) -> Step<()> {
        let id = OvernightStageId::Questions;
        let pick = match self.pick.clone() {
            Ok(p) => p,
            Err(reason) => return self.note_skip(id, &reason),
        };
        self.set_stage(id, StageState::Now, None);
        let starters = case_assistant::starters();
        let n = starters.len();
        let mut answered = 0u64;
        'questions: for (i, s) in starters.iter().enumerate() {
            let key = format!("q:{}", s.id);
            if self.done.contains(&key) {
                answered += 1;
                continue;
            }
            self.check()?;
            if !self.attempt(&key, id, "this question")? {
                continue;
            }
            let est = work_seconds(
                &WorkLeft {
                    questions: 1.0,
                    question_instructions: self.text.is_none(),
                    assistant_load: self.text.is_none(),
                    ..WorkLeft::default()
                },
                &self.speed,
            );
            self.begin_unit(
                id,
                est,
                format!("Answering: {} (question {} of {n})", s.label, i + 1),
            );
            let started = Instant::now();
            let input = AskInput {
                question: s.question.to_string(),
                chat_guids: Vec::new(),
                since: None,
                until: None,
                tag: None,
                starter: Some(s.id.to_string()),
            };
            let mut budget = CPU_EVIDENCE_TOKENS;
            let mut raw = String::new();
            let evidence: Evidence = loop {
                let evidence = self.with_vault(|v| Ok(gather(v, &input, budget, &tz)?))?;
                let req = GenerateRequest {
                    system: system_prompt(APP_NAME, &items_block(&evidence)),
                    user: input.question.clone(),
                    max_tokens: QUESTION_MAX_TOKENS,
                    temperature: QUESTION_TEMPERATURE,
                    n_ctx: OVERNIGHT_N_CTX,
                    keep_prefix: true,
                };
                raw.clear();
                let out = match self.generate(&req, &mut raw) {
                    Err(Stop::NoModel(reason)) => {
                        self.end_unit(id);
                        return self.skip_model_steps(id, reason);
                    }
                    other => other?,
                };
                match out {
                    Ok(_) => break evidence,
                    Err(LlmError::PromptTooLong) if budget > 800 && raw.is_empty() => {
                        budget = budget * 3 / 5;
                    }
                    Err(e) => {
                        raw.zeroize();
                        let reason = match self.model_unit_failed(&e) {
                            Ok(r) => r,
                            Err(Stop::NoModel(reason)) => {
                                self.end_unit(id);
                                return self.skip_model_steps(id, reason);
                            }
                            Err(stop) => return Err(stop),
                        };
                        let ms = started.elapsed().as_millis() as u64;
                        self.save_simple(key, id, UnitState::Failed, Some(reason), ms, Vec::new())?;
                        self.end_unit(id);
                        continue 'questions;
                    }
                }
            };
            self.failed_in_a_row = 0;
            // Only the four sections of an answer are kept (nothing before the first heading
            // or under another one), after every line was checked against her records.
            let checked = case_assistant::verify::keep_known_sections(verify(&raw, &evidence));
            raw.zeroize();
            let sources: Vec<ReviewAnswerSource> = checked
                .used_labels
                .iter()
                .filter_map(|l| evidence.get(l))
                .filter(|item| item.kind != EvidenceKind::Fact)
                .map(|item| ReviewAnswerSource {
                    label: item.label.clone(),
                    item_id: item.item_id.clone(),
                    kind: item.kind.label().to_string(),
                    when_utc: item.when_utc,
                    who: match &item.to {
                        Some(to) => format!("{} -> {to}", item.who),
                        None => item.who.clone(),
                    },
                    excerpt: crate::assistant::excerpt(&item.text),
                })
                .collect();
            let ms = started.elapsed().as_millis() as u64;
            if sources.is_empty() {
                self.save_simple(
                    key,
                    id,
                    UnitState::Failed,
                    Some(
                        "The AI helper's answer had no line it could check against your \
                         records, so it was left out."
                            .into(),
                    ),
                    ms,
                    Vec::new(),
                )?;
            } else {
                answered += 1;
                let safety = checked.safety
                    || case_assistant::safety::danger_cue(&input.question)
                    || crate::assistant::evidence_needs_safety(&evidence, Some(s.id));
                let row = ReviewAnswerRow {
                    starter_id: s.id.to_string(),
                    text: checked.text,
                    sources_json: serde_json::to_string(&sources).unwrap_or_else(|_| "[]".into()),
                    removed_count: checked.removed.len() as u64,
                    items_considered: evidence.case_item_count() as u64,
                    safety,
                    model_id: pick.id.clone(),
                    created_utc: Utc::now(),
                };
                self.save_simple(
                    key,
                    id,
                    UnitState::Done,
                    None,
                    ms,
                    vec![ReviewRow::Answer(row)],
                )?;
            }
            self.end_unit(id);
        }
        // Count what is saved: a unit done earlier may be a question with no checked answer.
        let run = self.run_id.clone();
        let answered = self
            .with_vault(|v| Ok(v.review_answers(&run)?.len() as u64))
            .unwrap_or(answered);
        self.set_stage(
            id,
            StageState::Done,
            Some(format!("{answered} of {n} answered")),
        );
        Ok(())
    }

    // -------------------------------------------------------------- stage 5

    fn months(&mut self, tz: Tz) -> Step<()> {
        let id = OvernightStageId::Months;
        let pick = match self.pick.clone() {
            Ok(p) => p,
            Err(reason) => return self.note_skip(id, &reason),
        };
        // Read again: stages 2 and 3 added text the months should see.
        let (read, copyable) = self.with_vault(|v| {
            let read = CaseRead::load(v, tz)?;
            let copyable = copyable_months(v, read.last_finished())?;
            Ok((read, copyable))
        })?;
        if read.messages.is_empty() {
            return Ok(());
        }
        self.set_stage(id, StageState::Now, None);
        let last = read.last_finished().map(|r| r.id.clone());
        let months = read.months();
        let per_batch = work_seconds(
            &WorkLeft {
                batches: 1.0,
                ..WorkLeft::default()
            },
            &self.speed,
        );
        let mut read_months = 0u64;
        for m in &months {
            if copy_from(&copyable, m)
                && let Some(from) = &last
            {
                let key = format!("month:{}:copy", m.month);
                if !self.done.contains(&key) {
                    self.check()?;
                    let (from, to, month) = (from.clone(), self.run_id.clone(), m.month.clone());
                    let k = key.clone();
                    self.with_vault_mut(|v| {
                        Ok(v.copy_month(&from, &to, &month, &k, id.as_str())?)
                    })?;
                    self.done.insert(key);
                }
                read_months += 1;
                continue;
            }
            for b in &m.batches {
                let key = batch_key(m, b);
                if self.done.contains(&key) {
                    continue;
                }
                self.check()?;
                if !self.attempt(&key, id, "this part of the month")? {
                    continue;
                }
                let est = per_batch
                    + if self.text.is_none() {
                        self.speed.assistant_load_s
                    } else {
                        0.0
                    };
                let label = month_label(&m.month);
                let activity = if b.of > 1 {
                    format!(
                        "Reading messages from {label} (part {} of {})",
                        b.batch, b.of
                    )
                } else {
                    format!("Reading messages from {label}")
                };
                self.begin_unit(id, est, activity);
                match self.read_batch(b, m, &pick, key) {
                    Err(Stop::NoModel(reason)) => {
                        self.end_unit(id);
                        return self.skip_model_steps(id, reason);
                    }
                    other => other?,
                }
                self.end_unit(id);
            }
            read_months += 1;
        }
        self.set_stage(
            id,
            StageState::Done,
            Some(format!("{read_months} of {} months read", months.len())),
        );
        Ok(())
    }

    fn read_batch(
        &mut self,
        b: &Batch,
        m: &MonthPlan,
        pick: &AssistantPick,
        key: String,
    ) -> Step<()> {
        let id = OvernightStageId::Months;
        let started = Instant::now();
        let req = GenerateRequest {
            system: month_system_prompt(&render_items(b)),
            user: MONTH_USER.to_string(),
            max_tokens: MONTH_MAX_TOKENS,
            temperature: MONTH_TEMPERATURE,
            n_ctx: OVERNIGHT_N_CTX,
            keep_prefix: true,
        };
        let mut raw = String::new();
        let ms = |s: &Instant| s.elapsed().as_millis() as u64;
        match self.generate(&req, &mut raw)? {
            Ok(_) => {}
            Err(LlmError::PromptTooLong) => {
                raw.zeroize();
                return self.save_simple(
                    key,
                    id,
                    UnitState::Failed,
                    Some("This part of the month was too long for the AI helper.".into()),
                    ms(&started),
                    Vec::new(),
                );
            }
            Err(e) => {
                raw.zeroize();
                let reason = self.model_unit_failed(&e)?;
                return self.save_simple(
                    key,
                    id,
                    UnitState::Failed,
                    Some(reason),
                    ms(&started),
                    Vec::new(),
                );
            }
        }
        self.failed_in_a_row = 0;
        let result = check_batch(&raw, b);
        raw.zeroize();
        let left_out = result.left_out();
        let mut rows = vec![ReviewRow::Month(ReviewMonthRow {
            month: m.month.clone(),
            batch: b.batch,
            fingerprint: m.fingerprint.clone(),
            notes_json: serde_json::to_string(&result.notes).unwrap_or_else(|_| "[]".into()),
            message_count: m.message_count,
            safety: result.safety,
            model_id: pick.id.clone(),
            created_utc: Utc::now(),
        })];
        for f in &result.flags {
            let is_message = b
                .items
                .iter()
                .any(|i| i.item_id == f.item_id && i.kind != case_review::ItemKind::Document);
            if is_message {
                rows.push(ReviewRow::Candidate {
                    message_guid: f.item_id.clone(),
                    category: f.category.as_str().to_string(),
                    quote: f.quote.clone(),
                    model_id: pick.id.clone(),
                });
            }
        }
        self.save_simple(
            key,
            id,
            UnitState::Done,
            (left_out > 0).then(|| format!("{left_out} lines left out")),
            ms(&started),
            rows,
        )
    }

    // -------------------------------------------------------------- stage 6

    fn assemble_and_finish(&mut self, tz: Tz) -> Step<Vec<String>> {
        let id = OvernightStageId::Assemble;
        self.check()?;
        self.set_stage(id, StageState::Now, None);
        self.begin_unit(
            id,
            ASSEMBLE_S,
            "Putting together your morning review".into(),
        );
        let run_id = self.run_id.clone();
        let started = Instant::now();
        let review = self.with_vault_mut(|v| {
            let mut run = v
                .review_run(&run_id)?
                .ok_or_else(|| ApiError::not_found("The overnight run is gone."))?;
            // Assembled as finished: the stored review is the final one.
            run.state = "Finished".into();
            run.finished_utc = Some(Utc::now());
            let read = CaseRead::load(v, tz)?;
            let review = build_review(v, &read, &run)?;
            let json = serde_json::to_string(&review)
                .map_err(|e| ApiError::internal(format!("review: {e}")))?;
            v.save_review(&run_id, &json)?;
            if !v.unit_done(&run_id, "assemble")? {
                v.save_unit(
                    &run_id,
                    &UnitSave {
                        unit_key: "assemble".into(),
                        stage: id.as_str().into(),
                        state: UnitState::Done,
                        detail: None,
                        ms: started.elapsed().as_millis() as u64,
                        rows: Vec::new(),
                    },
                )?;
            }
            v.set_run_state(&run_id, RunState::Finished.as_str(), None, id.as_str())?;
            Ok(review)
        })?;
        self.end_unit(id);
        self.set_stage(id, StageState::Done, None);
        let mut changes = changes_of(&review);
        let sleep = lock(&self.tracker).sleep_note.is_some();
        if sleep {
            changes.push(
                "The computer went to sleep during the night, so it finished later than planned. \
                 Next time keep the lid open and the charger in."
                    .into(),
            );
        }
        changes.extend(self.record.notes.iter().cloned());
        Ok(changes)
    }

    /// After a pause: the run is `Paused`; once the questions are done, a partial review is
    /// put together so there is something to read in the morning.
    fn finish_paused(&self, reason: Option<&str>) {
        let Ok(tz) = self.core.tz() else { return };
        let stage = lock(&self.tracker).stage;
        let run_id = self.run_id.clone();
        let mut record = self.record.clone();
        record.attempt = None;
        record.attempts = 0;
        let _ = self.core.with_vault_mut(|open| {
            let v = &mut open.vault;
            if let Ok(json) = serde_json::to_string(&record) {
                v.set_run_plan(&run_id, &json)?;
            }
            v.set_run_state(&run_id, RunState::Paused.as_str(), reason, stage.as_str())?;
            if stage >= OvernightStageId::Months
                && let Some(run) = v.review_run(&run_id)?
            {
                let read = CaseRead::load(v, tz)?;
                let review = build_review(v, &read, &run)?;
                let json = serde_json::to_string(&review)
                    .map_err(|e| ApiError::internal(format!("review: {e}")))?;
                v.save_review(&run_id, &json)?;
            }
            Ok(())
        });
    }
}

fn speed_known_in(core: &Core) -> bool {
    lock(&core.config).overnight.speed.is_some()
}

/// The done card's lines, in her words.
fn changes_of(r: &MorningReview) -> Vec<String> {
    let plural = |n: u64, one: &str, many: &str| {
        format!(
            "{} {}",
            case_review::count(n),
            if n == 1 { one } else { many }
        )
    };
    let mut out = Vec::new();
    let messages: u64 = r.months.iter().map(|m| m.messages).sum();
    if messages > 0 {
        out.push(format!("Read {}", plural(messages, "message", "messages")));
    }
    if r.voice_notes.transcribed > 0 {
        out.push(format!(
            "Listened to {}",
            plural(r.voice_notes.transcribed, "voice note", "voice notes")
        ));
    }
    if r.recordings.listened > 0 {
        out.push(format!(
            "Listened to {}",
            plural(r.recordings.listened, "recording", "recordings")
        ));
    }
    if !r.answers.is_empty() {
        out.push(format!(
            "Answered {}",
            plural(r.answers.len() as u64, "question", "questions")
        ));
    }
    if r.patterns.pending > 0 {
        out.push(format!(
            "Found {} worth a look in Patterns",
            plural(r.patterns.pending, "message", "messages")
        ));
    }
    out
}

/// When the newest run finished, for the path detail.
pub(crate) fn finished_words(at: DateTime<Utc>, tz: Tz) -> String {
    format!("Finished {}", at.with_timezone(&tz).format("%A %-I:%M %p"))
}
