//! The optional on-device assistant ("Ask your records", docs/AI-ASSISTANT.md).
//!
//! - Retrieval, the prompt and the answer check live in `case-assistant`; the model runtime and
//!   the download live in `local-llm`. This module only wires them to [`Core`].
//! - The model runs in a child process (this executable with `--assistant-worker`). It is
//!   started on the first question and killed on every lock, which frees the model's memory
//!   and every scrap of case text it was given.
//! - v1 keeps no chats: questions and answers exist only in the window until it locks.
//! - The only network use in the app is the model download she starts herself.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use case_assistant::{
    APP_NAME, AskInput, Evidence, EvidenceKind, Runtime, TierChoice, gather, items_block,
    system_prompt, tier_for, verify,
};
use chrono::{DateTime, Utc};
use local_llm::{GenerateRequest, LlmError, WorkerHandle};
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::types::JobStarted;
use crate::util::{lock, parse_tz};

/// Longest answer, in tokens.
const MAX_ANSWER_TOKENS: u32 = 1200;
/// Sampling temperature (spec section 4: about 0.2).
const TEMPERATURE: f32 = 0.2;
/// Longest question accepted, in characters.
const MAX_QUESTION_CHARS: usize = 2000;

// ------------------------------------------------------------------ stored switches

/// What the app remembers about the assistant (in `settings.json`; no case data).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AssistantConfig {
    /// She turned it on (and has not turned it off).
    pub enabled: bool,
    /// She read the opt-in notice.
    pub notice_acknowledged: bool,
    /// The model answers come from.
    pub active_model: Option<String>,
}

// ------------------------------------------------------------------ IPC shapes

/// One catalog model this computer can use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    pub download_bytes: u64,
    pub memory_note: String,
    pub recommended: bool,
    pub installed: bool,
}

/// A download in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadState {
    pub job: String,
    pub model_id: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// `assistant_status()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssistantStatus {
    pub available: bool,
    pub unavailable_reason: Option<String>,
    /// Plain warning that answers are slow on this computer (processor only), when offered.
    #[serde(default)]
    pub speed_note: Option<String>,
    pub total_memory_gb: f64,
    pub enabled: bool,
    pub notice_acknowledged: bool,
    pub options: Vec<ModelOption>,
    pub active_model: Option<String>,
    pub download: Option<DownloadState>,
}

/// `assistant_ask(request)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AskRequest {
    pub question: String,
    pub chat_guids: Vec<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub tag: Option<String>,
    pub starter: Option<String>,
}

/// What one `[S#]` label points at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerSource {
    pub label: String,
    pub item_id: String,
    /// "message", "document" or "recording".
    pub kind: String,
    pub when_utc: Option<DateTime<Utc>>,
    pub who: String,
    pub excerpt: String,
    /// Recording sources only (RECORDINGS.md 5.1): the recording, where the turn starts, and
    /// whether she confirmed who is speaking. "Play from" opens the recording at that second.
    #[serde(default)]
    pub recording_id: Option<String>,
    #[serde(default)]
    pub offset_ms: Option<u64>,
    #[serde(default)]
    pub speaker_confirmed: Option<bool>,
    /// Recording sources only: the recorded time came from the file's date (or similar) and
    /// she has not checked it, so the answer says "time not checked" beside it.
    #[serde(default)]
    pub time_unchecked: Option<bool>,
}

/// The checked answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantAnswer {
    pub text: String,
    pub sources: Vec<AnswerSource>,
    pub removed: Vec<String>,
    pub items_considered: u32,
    pub model_id: String,
    pub elapsed_ms: u64,
    pub safety: bool,
}

/// Event `assistant-download-progress`.
#[derive(Clone, Debug, Serialize)]
pub struct DownloadProgress {
    pub job: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// Event `assistant-download-done`.
#[derive(Clone, Debug, Serialize)]
pub struct DownloadDone {
    pub job: String,
    pub ok: bool,
    pub error: Option<ApiError>,
}

/// Event `assistant-token`.
#[derive(Clone, Debug, Serialize)]
pub struct AskToken {
    pub job: String,
    pub text: String,
}

/// Event `assistant-done`.
#[derive(Clone, Debug, Serialize)]
pub struct AskDone {
    pub job: String,
    pub answer: Option<AssistantAnswer>,
    pub error: Option<ApiError>,
}

/// Tests only: what to download instead of the catalog's file.
#[derive(Clone, Debug)]
pub struct DownloadOverride {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

// ------------------------------------------------------------------ runtime state

struct DownloadJob {
    state: DownloadState,
    cancel: Arc<AtomicBool>,
}

/// The running worker and download. Lives in [`Core`].
#[derive(Default)]
pub struct AssistantState {
    worker: Mutex<Option<(String, Arc<WorkerHandle>)>>,
    download: Mutex<Option<DownloadJob>>,
}

impl AssistantState {
    /// Ends the model worker (lock, quit, model change). Safe to call when none runs.
    pub(crate) fn kill_worker(&self) {
        if let Some((_, worker)) = lock(&self.worker).take() {
            worker.kill();
        }
    }

    /// Stops the download whose job id is `job`, if that is the one running.
    pub(crate) fn cancel_download(&self, job: &str) {
        if let Some(d) = lock(&self.download).as_ref()
            && d.state.job == job
        {
            d.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// True while the AI helper files are downloading.
    pub(crate) fn downloading(&self) -> bool {
        lock(&self.download).is_some()
    }

    /// True while a worker process is alive.
    fn worker_running(&self) -> bool {
        lock(&self.worker)
            .as_ref()
            .is_some_and(|(_, w)| w.is_running())
    }
}

// ------------------------------------------------------------------ helpers

/// How this build runs the model: Metal on Apple silicon Macs, the processor on Windows.
fn runtime() -> Runtime {
    if !local_llm::RUNTIME_AVAILABLE {
        Runtime::None
    } else if local_llm::GPU_RUNTIME {
        Runtime::Gpu
    } else if !local_llm::processor_supported() {
        Runtime::ProcessorTooOld
    } else {
        Runtime::CpuOnly
    }
}

fn tier() -> TierChoice {
    tier_for(case_assistant::total_memory_gib(), runtime())
}

fn memory_note(id: &str) -> String {
    match case_assistant::spec(id) {
        Some(s) if s.recommended_from_gib >= 30.0 => {
            "Best on computers with 32 GB of memory or more.".to_string()
        }
        _ => "Works on computers with 16 GB of memory or more.".to_string(),
    }
}

/// The UI's starter ids that differ from `case-assistant`'s.
fn starter_id(id: &str) -> &str {
    match id {
        "late_exchanges" => "missed_exchanges",
        other => other,
    }
}

/// True when a question carries a danger cue (the safety box shows whatever the model writes).
fn question_needs_safety(question: &str) -> bool {
    case_assistant::safety::danger_cue(question)
}

/// Word stems in the items that call for the safety box on the children's wellbeing starter.
const CHILD_HARM_STEMS: [&str; 3] = ["hurt", "injur", "hospital"];

/// True when the gathered items call for the safety box: items tagged "Threats /
/// Harassment" were included, or the children's wellbeing starter found hurt, injury or
/// hospital in the items. Showing the box when it is not needed costs little.
pub(crate) fn evidence_needs_safety(evidence: &Evidence, starter: Option<&str>) -> bool {
    let threats = evidence
        .header_facts
        .iter()
        .any(|f| f.to_lowercase().contains("threats"));
    let wellbeing = starter == Some("children_wellbeing")
        && evidence.items.iter().any(|i| {
            let t = i.text.to_lowercase();
            CHILD_HARM_STEMS.iter().any(|s| t.contains(s))
        });
    // A danger cue in any item shown (recording turns and messages alike): recording turns
    // are never tagged before a Patterns tap, so the tag-based route never fires for them.
    let cue = evidence
        .items
        .iter()
        .any(|i| case_assistant::safety::danger_cue(&i.text));
    threats || wellbeing || cue
}

/// Plain words for a `local-llm` error.
pub(crate) fn llm_error(e: LlmError) -> ApiError {
    match e {
        LlmError::Unavailable => ApiError::new(
            ErrorCode::Unsupported,
            "The assistant is not available on this computer yet.",
        ),
        LlmError::Network(m) => ApiError::new(
            ErrorCode::Io,
            format!(
                "The download stopped ({m}). Check the internet connection and press Download \
                 again; it picks up where it left off."
            ),
        ),
        LlmError::Cancelled => ApiError::cancelled("Stopped."),
        LlmError::HashMismatch => ApiError::invalid(
            "That file is not one of the model files this app accepts (its size or fingerprint \
             does not match). Nothing was kept.",
        ),
        LlmError::Io(e) => ApiError::io("use the model file", &e),
        LlmError::WorkerDied(_) => ApiError::internal(
            "The assistant stopped unexpectedly. It may have run out of memory: close other apps \
             and ask again.",
        ),
        LlmError::Worker(m) => ApiError::internal(format!("The assistant had a problem: {m}.")),
        LlmError::ModelLoad(_) => ApiError::internal(
            "The model file could not be opened. Remove it in Settings and download it again.",
        ),
        LlmError::PromptTooLong => ApiError::invalid(
            "That question and its records are too long for this model. Narrow it with \"Look \
             only at part of the case\".",
        ),
    }
}

fn locked_error() -> ApiError {
    ApiError::new(
        ErrorCode::NoCaseOpen,
        "The case was locked, so the answer was thrown away.",
    )
}

impl Core {
    /// True while the model worker process is alive.
    pub fn assistant_worker_running(&self) -> bool {
        self.assistant.worker_running()
    }

    fn model_path(&self, id: &str) -> Option<PathBuf> {
        local_llm::find_model(id).map(|m| self.opts.models_dir.join(m.file_name))
    }

    fn installed(&self, id: &str) -> bool {
        let Some(spec) = local_llm::find_model(id) else {
            return false;
        };
        fs::metadata(self.opts.models_dir.join(spec.file_name))
            .is_ok_and(|m| m.is_file() && m.len() == spec.size)
    }

    fn option_for(
        &self,
        spec: &case_assistant::ModelSpec,
        recommended: Option<&str>,
    ) -> ModelOption {
        ModelOption {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            download_bytes: spec.size,
            memory_note: memory_note(spec.id),
            recommended: recommended == Some(spec.id),
            installed: self.installed(spec.id),
        }
    }

    fn offered(&self, id: &str) -> ApiResult<&'static case_assistant::ModelSpec> {
        let tier = tier();
        if let Some(reason) = tier.unavailable_reason {
            return Err(ApiError::new(ErrorCode::Unsupported, reason));
        }
        tier.offered
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| ApiError::not_found("That model is not offered on this computer."))
    }

    /// `assistant_status()`.
    pub fn assistant_status(&self) -> AssistantStatus {
        let tier = tier();
        let cfg = lock(&self.config).assistant.clone();
        let options = tier
            .offered
            .iter()
            .map(|s| self.option_for(s, tier.recommended))
            .collect();
        AssistantStatus {
            available: tier.unavailable_reason.is_none(),
            unavailable_reason: tier.unavailable_reason,
            speed_note: tier.slow_note,
            total_memory_gb: (case_assistant::total_memory_gib() * 10.0).round() / 10.0,
            enabled: cfg.enabled,
            notice_acknowledged: cfg.notice_acknowledged,
            options,
            active_model: cfg.active_model.filter(|id| self.installed(id)),
            download: lock(&self.assistant.download)
                .as_ref()
                .map(|d| d.state.clone()),
        }
    }

    fn update_assistant(&self, f: impl FnOnce(&mut AssistantConfig)) -> ApiResult<()> {
        let mut config = lock(&self.config);
        f(&mut config.assistant);
        self.save_config(&config)
    }

    /// `assistant_acknowledge_notice()`: she read the opt-in screen.
    pub fn assistant_acknowledge_notice(&self) -> ApiResult<()> {
        self.update_assistant(|a| a.notice_acknowledged = true)
    }

    /// `assistant_disable()`: turns it off (the model file stays until she removes it).
    pub fn assistant_disable(&self) -> ApiResult<()> {
        self.assistant.kill_worker();
        self.update_assistant(|a| a.enabled = false)
    }

    /// `assistant_set_active(model_id)`: answers come from this installed model; turns it on.
    pub fn assistant_set_active(&self, model_id: &str) -> ApiResult<()> {
        self.offered(model_id)?;
        if !self.installed(model_id) {
            return Err(ApiError::not_found(
                "That model is not on this computer yet. Download it first.",
            ));
        }
        let changed = lock(&self.config).assistant.active_model.as_deref() != Some(model_id);
        if changed {
            self.assistant.kill_worker();
        }
        self.update_assistant(|a| {
            a.active_model = Some(model_id.to_string());
            a.enabled = true;
            a.notice_acknowledged = true;
        })
    }

    /// `assistant_remove_model(model_id)`: deletes the file (and any half download).
    pub fn assistant_remove_model(&self, model_id: &str) -> ApiResult<()> {
        let spec = local_llm::find_model(model_id)
            .ok_or_else(|| ApiError::not_found("There is no model with that name."))?;
        if lock(&self.assistant.download)
            .as_ref()
            .is_some_and(|d| d.state.model_id == model_id)
        {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "That model is still downloading. Cancel the download first.",
            ));
        }
        self.assistant.kill_worker();
        for name in [
            spec.file_name.to_string(),
            format!("{}.part", spec.file_name),
        ] {
            let path = self.opts.models_dir.join(name);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(ApiError::io("remove the model file", &e)),
            }
        }
        self.update_assistant(|a| {
            if a.active_model.as_deref() == Some(model_id) {
                a.active_model = None;
                a.enabled = false;
            }
        })
    }

    /// `assistant_import_model(path)`: a model file she already has; checked by fingerprint.
    pub fn assistant_import_model(&self, path: &std::path::Path) -> ApiResult<ModelOption> {
        let tier = tier();
        if let Some(reason) = tier.unavailable_reason.clone() {
            return Err(ApiError::new(ErrorCode::Unsupported, reason));
        }
        let (spec, _) = local_llm::import(path, &self.opts.models_dir, local_llm::CATALOG)
            .map_err(llm_error)?;
        let ca = tier
            .offered
            .iter()
            .find(|s| s.id == spec.id)
            .ok_or_else(|| {
                ApiError::invalid(
                    "That model file is right, but it is too large for this computer's memory.",
                )
            })?;
        Ok(self.option_for(ca, tier.recommended))
    }

    /// `assistant_download(model_id)`: fetches the pinned file on a worker thread. Not tied to
    /// the case: it keeps going across a lock and does not hold off the auto-lock.
    pub fn assistant_download(self: &Arc<Self>, model_id: &str) -> ApiResult<JobStarted> {
        self.offered(model_id)?;
        let spec = local_llm::find_model(model_id)
            .ok_or_else(|| ApiError::not_found("There is no model with that name."))?;
        let (url, size, sha) = match &self.opts.download_override {
            Some(o) => (o.url.clone(), o.size, o.sha256.clone()),
            None => (spec.url.to_string(), spec.size, spec.sha256.to_string()),
        };
        let job = format!("job-{}", uuid::Uuid::new_v4().simple());
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut slot = lock(&self.assistant.download);
            if slot.is_some() {
                return Err(ApiError::new(
                    ErrorCode::Busy,
                    "A model is already downloading.",
                ));
            }
            *slot = Some(DownloadJob {
                state: DownloadState {
                    job: job.clone(),
                    model_id: model_id.to_string(),
                    done_bytes: 0,
                    total_bytes: size,
                },
                cancel: cancel.clone(),
            });
        }
        let core = Arc::clone(self);
        let id = job.clone();
        let file_name = spec.file_name;
        let spawned = std::thread::Builder::new()
            .name("evault-download".into())
            .spawn(move || {
                let progress = |done: u64, total: u64| {
                    if let Some(d) = lock(&core.assistant.download).as_mut() {
                        d.state.done_bytes = done;
                        d.state.total_bytes = total;
                    }
                    core.emit(
                        "assistant-download-progress",
                        &DownloadProgress {
                            job: id.clone(),
                            done_bytes: done,
                            total_bytes: total,
                        },
                    );
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    local_llm::download(
                        &url,
                        &core.opts.models_dir,
                        file_name,
                        size,
                        &sha,
                        &progress,
                        &cancel,
                    )
                }));
                lock(&core.assistant.download).take();
                let error = match result {
                    Ok(Ok(_)) => None,
                    Ok(Err(LlmError::HashMismatch)) => Some(ApiError::invalid(
                        "The downloaded file did not match its fingerprint, so it was deleted. \
                         Press Download to try again.",
                    )),
                    Ok(Err(e)) => Some(llm_error(e)),
                    Err(_) => Some(ApiError::internal(
                        "Something went wrong inside the app and the download stopped.",
                    )),
                };
                core.emit(
                    "assistant-download-done",
                    &DownloadDone {
                        job: id,
                        ok: error.is_none(),
                        error,
                    },
                );
            });
        if let Err(e) = spawned {
            lock(&self.assistant.download).take();
            return Err(ApiError::io("start the download", &e));
        }
        Ok(JobStarted { job })
    }

    /// `assistant_ask(request)`: answers on a worker thread; tokens stream as
    /// `assistant-token`, the checked answer arrives in `assistant-done`.
    pub fn assistant_ask(self: &Arc<Self>, request: AskRequest) -> ApiResult<JobStarted> {
        if !self.is_unlocked() {
            return Err(ApiError::no_case());
        }
        // While the overnight review runs, say so first (one heavy job at a time).
        self.check_not_busy(JobKind::Ask)?;
        let cfg = lock(&self.config).assistant.clone();
        let model_id = match (cfg.enabled, cfg.active_model) {
            (true, Some(id)) => id,
            _ => return Err(ApiError::invalid("Turn on the assistant first.")),
        };
        if !local_llm::RUNTIME_AVAILABLE {
            return Err(llm_error(LlmError::Unavailable));
        }
        let (Some(ca), Some(ll), Some(path)) = (
            case_assistant::spec(&model_id),
            local_llm::find_model(&model_id),
            self.model_path(&model_id),
        ) else {
            return Err(ApiError::not_found("There is no model with that name."));
        };
        if !self.installed(&model_id) {
            return Err(ApiError::not_found(
                "The model file is not on this computer any more. Choose a model again in \
                 Settings.",
            ));
        }
        let starter = request
            .starter
            .as_deref()
            .map(starter_id)
            .and_then(case_assistant::starter);
        let mut question = request.question.trim().to_string();
        if question.is_empty()
            && let Some(s) = starter
        {
            question = s.question.to_string();
        }
        if question.is_empty() {
            return Err(ApiError::invalid("Type a question first."));
        }
        if question.chars().count() > MAX_QUESTION_CHARS {
            return Err(ApiError::invalid(
                "That question is too long (2,000 characters at most).",
            ));
        }
        let input = AskInput {
            question,
            chat_guids: request.chat_guids,
            since: request.since,
            until: request.until,
            tag: request.tag.filter(|t| !t.trim().is_empty()),
            starter: starter.map(|s| s.id.to_string()),
        };
        let generation = self.generation();
        let plan = AskPlan {
            input,
            model_id,
            model_path: path,
            budget: tier().evidence_tokens(ca),
            n_ctx: ll.n_ctx,
            generation,
        };
        self.start_job(JobKind::Ask, move |core, ctx| {
            let started = Instant::now();
            let result = core.answer(ctx, &plan, started);
            let (answer, error) = if core.generation() != plan.generation {
                (None, Some(locked_error()))
            } else {
                match result {
                    Ok(a) => (Some(a), None),
                    Err(e) => (None, Some(e)),
                }
            };
            core.emit(
                "assistant-done",
                &AskDone {
                    job: ctx.id.clone(),
                    answer,
                    error,
                },
            );
        })
    }

    fn worker_for(&self, plan: &AskPlan) -> ApiResult<Arc<WorkerHandle>> {
        self.shared_worker(&plan.model_id, &plan.model_path, plan.generation)
    }

    /// The one model worker (Ask, the speed check and the overnight review share it, so a lock
    /// ends it wherever it was started). Starts it for `model_id` when none runs.
    pub(crate) fn shared_worker(
        &self,
        model_id: &str,
        model_path: &std::path::Path,
        generation: u64,
    ) -> ApiResult<Arc<WorkerHandle>> {
        let mut slot = lock(&self.assistant.worker);
        if let Some((id, w)) = slot.as_ref()
            && id == model_id
            && w.is_running()
        {
            return Ok(Arc::clone(w));
        }
        if let Some((_, old)) = slot.take() {
            old.kill();
        }
        let exe = match &self.opts.worker_exe {
            Some(exe) => exe.clone(),
            None => std::env::current_exe()
                .map_err(|e| ApiError::io("find the app to start the assistant", &e))?,
        };
        let worker = Arc::new(WorkerHandle::spawn(&exe, model_path).map_err(llm_error)?);
        if self.generation() != generation {
            worker.kill();
            return Err(locked_error());
        }
        *slot = Some((model_id.to_string(), Arc::clone(&worker)));
        Ok(worker)
    }

    /// The assistant model the overnight review and the speed check use: the one she chose
    /// when it is on this computer, else the one recommended for this computer. `Err` holds
    /// the plain reason when this computer cannot run the assistant.
    pub(crate) fn overnight_assistant(&self) -> Result<crate::overnight::AssistantPick, String> {
        let tier = tier();
        if let Some(reason) = tier.unavailable_reason {
            return Err(reason);
        }
        let active = lock(&self.config).assistant.active_model.clone();
        let chosen = active
            .as_deref()
            .filter(|id| self.installed(id))
            .and_then(|id| tier.offered.iter().find(|s| s.id == id))
            .or_else(|| {
                tier.recommended
                    .and_then(|r| tier.offered.iter().find(|s| s.id == r))
            })
            .or_else(|| tier.offered.first())
            .ok_or_else(|| "No AI helper model fits this computer.".to_string())?;
        let ll = local_llm::find_model(chosen.id)
            .ok_or_else(|| "No AI helper model fits this computer.".to_string())?;
        let size = match &self.opts.download_override {
            Some(o) => o.size,
            None => ll.size,
        };
        Ok(crate::overnight::AssistantPick {
            id: chosen.id.to_string(),
            name: chosen.name.to_string(),
            bytes: size,
            present: self.installed(chosen.id),
            path: self.opts.models_dir.join(ll.file_name),
        })
    }

    /// Downloads the assistant model `model_id` on this thread (the overnight review's first
    /// stage). Refuses while the Settings download runs, which writes the same file.
    pub(crate) fn download_assistant_now(
        &self,
        model_id: &str,
        progress: &dyn Fn(u64, u64),
        cancel: &AtomicBool,
    ) -> ApiResult<()> {
        if lock(&self.assistant.download).is_some() {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "The AI helper file is already downloading in Settings. Wait for it to finish, \
                 then press Continue.",
            ));
        }
        let spec = local_llm::find_model(model_id)
            .ok_or_else(|| ApiError::not_found("There is no model with that name."))?;
        let (url, size, sha) = match &self.opts.download_override {
            Some(o) => (o.url.clone(), o.size, o.sha256.clone()),
            None => (spec.url.to_string(), spec.size, spec.sha256.to_string()),
        };
        local_llm::download(
            &url,
            &self.opts.models_dir,
            spec.file_name,
            size,
            &sha,
            progress,
            cancel,
        )
        .map(|_| ())
        .map_err(llm_error)
    }

    fn answer(&self, ctx: &JobCtx, plan: &AskPlan, started: Instant) -> ApiResult<AssistantAnswer> {
        let tz = parse_tz(&self.settings().default_timezone)?;
        let worker = self.worker_for(plan)?;
        // Gemma reads digits one by one, so dates and times cost more tokens than the
        // 4-characters-per-token estimate. When the prompt does not fit, gather fewer items.
        let mut evidence: Evidence;
        let mut raw = String::new();
        let mut budget = plan.budget;
        loop {
            // Under the vault lock only while gathering; the model then runs without it.
            evidence =
                self.with_vault(|open| Ok(gather(&open.vault, &plan.input, budget, &tz)?))?;
            if self.generation() != plan.generation {
                return Err(locked_error());
            }
            if ctx.cancelled() {
                return Err(ApiError::cancelled("Stopped."));
            }
            let req = GenerateRequest {
                system: system_prompt(APP_NAME, &items_block(&evidence)),
                user: plan.input.question.clone(),
                max_tokens: MAX_ANSWER_TOKENS,
                temperature: TEMPERATURE,
                n_ctx: plan.n_ctx,
                keep_prefix: false,
            };
            let generated = {
                let mut on_token = |t: &str| {
                    raw.push_str(t);
                    if self.generation() == plan.generation && !ctx.cancelled() {
                        self.emit(
                            "assistant-token",
                            &AskToken {
                                job: ctx.id.clone(),
                                text: t.to_string(),
                            },
                        );
                    }
                };
                worker.generate(&req, &mut on_token, &ctx.cancel)
            };
            if self.generation() != plan.generation {
                raw.zeroize();
                return Err(locked_error());
            }
            match generated {
                Ok(_) => break,
                Err(LlmError::PromptTooLong) if budget > 800 && raw.is_empty() => {
                    budget = budget * 3 / 5;
                }
                Err(e) => {
                    raw.zeroize();
                    return Err(llm_error(e));
                }
            }
        }
        let checked = verify(&raw, &evidence);
        raw.zeroize();
        // Recordings whose recorded time she has not checked.
        let unchecked: std::collections::HashSet<String> = if evidence
            .items
            .iter()
            .any(|i| i.kind == EvidenceKind::Recording)
        {
            self.with_vault(|open| {
                Ok(open
                    .vault
                    .recordings()?
                    .into_iter()
                    .filter(vault_core::Recording::time_unchecked)
                    .map(|r| r.id)
                    .collect())
            })
            .unwrap_or_default()
        } else {
            std::collections::HashSet::new()
        };
        let sources = checked
            .used_labels
            .iter()
            .filter_map(|label| evidence.get(label))
            .filter(|item| item.kind != EvidenceKind::Fact)
            .map(|item| {
                let recording = item.kind == EvidenceKind::Recording;
                AnswerSource {
                    label: item.label.clone(),
                    item_id: item.item_id.clone(),
                    kind: if recording {
                        "recording".to_string()
                    } else {
                        item.kind.label().to_string()
                    },
                    when_utc: item.when_utc,
                    who: match &item.to {
                        Some(to) => format!("{} -> {to}", item.who),
                        None => item.who.clone(),
                    },
                    excerpt: excerpt(item.turn_text().unwrap_or(&item.text)),
                    recording_id: item.recording_id.clone(),
                    offset_ms: item.offset_ms,
                    speaker_confirmed: item.speaker_confirmed,
                    time_unchecked: item.recording_id.as_ref().map(|id| unchecked.contains(id)),
                }
            })
            .collect();
        Ok(AssistantAnswer {
            text: checked.text,
            sources,
            removed: checked.removed,
            items_considered: u32::try_from(evidence.items.len()).unwrap_or(u32::MAX),
            model_id: plan.model_id.clone(),
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            safety: checked.safety
                || question_needs_safety(&plan.input.question)
                || evidence_needs_safety(&evidence, plan.input.starter.as_deref()),
        })
    }
}

/// The first 300 characters of an item, for the sources list.
pub(crate) fn excerpt(text: &str) -> String {
    let mut out: String = text.chars().take(300).collect();
    if text.chars().count() > 300 {
        out.push('…');
    }
    out
}

struct AskPlan {
    input: AskInput,
    model_id: String,
    model_path: PathBuf,
    budget: usize,
    n_ctx: u32,
    generation: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_words_match_whole_words_only() {
        assert!(question_needs_safety(
            "My son said his dad hit him last night"
        ));
        assert!(question_needs_safety("I'm scared of him"));
        assert!(question_needs_safety("He has a gun in the house"));
        assert!(question_needs_safety("he shoved me"));
        assert!(!question_needs_safety("Which white shirt did he bring?"));
        assert!(!question_needs_safety("List the schedule changes"));
    }

    #[test]
    fn tagged_threats_or_hurt_children_turn_the_safety_box_on() {
        let mut ev = Evidence::default();
        assert!(!evidence_needs_safety(&ev, None));
        ev.header_facts
            .push("Included items you tagged: Threats / Harassment.".into());
        assert!(evidence_needs_safety(&ev, None));
    }

    /// docs/RECORDINGS.md section 5.1: a recording turn saying "I will hurt you" shows the
    /// safety box even when the model's answer does not.
    #[test]
    fn a_danger_cue_in_a_recording_turn_turns_the_safety_box_on() {
        let turn = |text: &str| case_assistant::EvidenceItem {
            label: "S1".into(),
            item_id: "rec-1@1000-4000".into(),
            kind: case_assistant::EvidenceKind::Recording,
            service: None,
            when_utc: None,
            who: "Voice 2 (not confirmed)".into(),
            to: None,
            text: format!("{} {text}", case_assistant::RECORDING_LABEL),
            line: String::new(),
            transcript: Some(text.into()),
            recording_id: Some("rec-1".into()),
            offset_ms: Some(1000),
            speaker_confirmed: Some(false),
        };
        let mut ev = Evidence::default();
        ev.items.push(turn("See you at six on Sunday."));
        assert!(!evidence_needs_safety(&ev, None));
        ev.items.push(turn("I will hurt you if you take them."));
        assert!(evidence_needs_safety(&ev, None));
    }

    #[test]
    fn old_settings_files_load_with_the_assistant_off() {
        let c: crate::config::AppConfig =
            serde_json::from_str(r#"{"version":1,"disclaimer_acknowledged":true}"#)
                .expect("old file");
        assert_eq!(c.assistant, AssistantConfig::default());
        assert!(!c.assistant.enabled);
    }

    #[test]
    fn ui_starter_ids_map_to_case_assistant() {
        for id in [
            "late_exchanges",
            "school_medical",
            "schedule_changes",
            "communication",
            "other_side",
            "gaps_3_months",
            "attorney_questions",
            "children_wellbeing",
        ] {
            assert!(case_assistant::starter(starter_id(id)).is_some(), "{id}");
        }
    }
}
