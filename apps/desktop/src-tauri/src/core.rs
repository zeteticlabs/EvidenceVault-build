//! The app's state and lifecycle, independent of Tauri so tests can drive it directly.
//!
//! - One unlocked [`Vault`] at a time, behind a mutex. Locking (by the person, by the idle
//!   timer, or at quit) drops it, closes every open source (deleting its decrypted work
//!   folder) and cancels running jobs. Locking never waits for the vault mutex: it bumps a
//!   lock generation, and whichever call still holds the vault (a long verify, say) drops it
//!   the moment it finishes, and hands back "no case open" instead of its result.
//! - Work begun under one generation (opening a source, say) is thrown away if a lock
//!   happened meanwhile, so nothing decrypted outlives a lock.
//! - Source sessions keep their private work folder (decrypted backup files) until they are
//!   closed; every work folder lives under one root that is swept clean at start-up, so a
//!   crash never leaves decrypted copies behind for longer than the next launch.
//! - Jobs run on worker threads and report through [`EventSink`].
//! - Settings and recent cases live in the app config folder (paths and names only).

use std::collections::HashMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use serde::Serialize;
use vault_core::{KdfParams, SecretString, Vault};

use crate::config::{AppConfig, validate_settings};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::sources::Session;
use crate::types::{
    AppState, DocsDone, ExportDone, ImportDone, JobStarted, LockReason, Locked, OpenCase, Settings,
};
use crate::util::{create_private_dir, folder_name, lock};

/// Where events go: the Tauri window in the app, a channel in tests.
pub trait EventSink: Send + Sync + 'static {
    /// Sends `payload` as event `event` to the UI.
    fn emit(&self, event: &str, payload: serde_json::Value);
    /// Sets the window title (discreet mode uses "Notes").
    fn set_title(&self, _title: &str) {}
}

/// A sink that drops everything (for tools and tests that do not listen).
#[derive(Debug, Default)]
pub struct NullSink;

impl EventSink for NullSink {
    fn emit(&self, _event: &str, _payload: serde_json::Value) {}
}

/// Window title in normal mode.
pub const APP_TITLE: &str = "Evidence Vault";
/// Window title in discreet mode.
pub const DISCREET_TITLE: &str = "Notes";

/// Where things live and how the app behaves; the app fills this from Tauri's paths, tests
/// from temporary folders.
#[derive(Clone, Debug)]
pub struct CoreOptions {
    /// Folder for `settings.json`.
    pub config_dir: PathBuf,
    /// Root of every private work folder. Swept clean at start-up and at quit; nothing else
    /// may live in it.
    pub work_root: PathBuf,
    /// Argon2id cost for new cases (tests use the cheap one).
    pub kdf: KdfParams,
    /// Where to look for iPhone backups; `None` = this computer's Finder / iTunes folder.
    pub backup_root: Option<PathBuf>,
    /// The Mac Messages folder holding `chat.db`; `None` = `~/Library/Messages`.
    pub mac_messages_dir: Option<PathBuf>,
    /// Read text from pictures and scanned PDFs with the platform OCR.
    pub ocr: bool,
    /// Where the assistant's model files live (outside the vault and outside `work_root`).
    pub models_dir: PathBuf,
    /// The executable started as the model worker; `None` = this app's own executable.
    pub worker_exe: Option<PathBuf>,
    /// Tests only: download from this URL with this size and SHA-256 instead of the catalog's.
    pub download_override: Option<crate::assistant::DownloadOverride>,
}

impl CoreOptions {
    /// Options for the real app.
    pub fn new(config_dir: PathBuf, work_root: PathBuf) -> Self {
        CoreOptions {
            models_dir: config_dir.join("models"),
            config_dir,
            work_root,
            kdf: KdfParams::DEFAULT,
            backup_root: None,
            mac_messages_dir: None,
            ocr: true,
            worker_exe: None,
            download_override: None,
        }
    }
}

/// The unlocked case.
pub(crate) struct OpenVault {
    pub(crate) vault: Vault,
    pub(crate) path: PathBuf,
    /// The lock generation it was unlocked in; once the core's generation moves on, the
    /// vault is dropped by whoever holds it next.
    generation: u64,
}

/// The unlocked case's name and folder, kept apart from the vault so they can be read (and
/// cleared by a lock) while a long operation holds the vault.
struct CurrentCase {
    case: OpenCase,
    path: PathBuf,
    dir: PathBuf,
}

/// What kind of job is running (one of each kind at a time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobKind {
    Overnight,
    SpeedTest,
    Import,
    Documents,
    Export,
    Ask,
    Transcribe,
    /// `recordings_add`.
    RecordingsAdd,
    /// `recordings_listen`.
    RecordingsListen,
}

struct JobEntry {
    kind: JobKind,
    cancel: Arc<AtomicBool>,
}

/// A running job's handle inside its worker.
pub(crate) struct JobCtx {
    pub(crate) id: String,
    pub(crate) cancel: Arc<AtomicBool>,
}

impl JobCtx {
    /// True once the person pressed Stop (or the case locked).
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// The whole app state.
pub struct Core {
    pub(crate) opts: CoreOptions,
    sink: Arc<dyn EventSink>,
    pub(crate) config: Mutex<AppConfig>,
    /// The live overnight run and the engines it uses (see [`crate::overnight`]).
    pub(crate) overnight: crate::overnight::OvernightState,
    /// The assistant's worker process and download (see [`crate::assistant`]).
    pub(crate) assistant: crate::assistant::AssistantState,
    vault: Mutex<Option<OpenVault>>,
    current: Mutex<Option<CurrentCase>>,
    /// Bumped by every lock (and so by every unlock, which locks first).
    generation: AtomicU64,
    pub(crate) sessions: Mutex<HashMap<String, Arc<Mutex<Session>>>>,
    jobs: Mutex<HashMap<String, JobEntry>>,
    last_activity: Mutex<Instant>,
    /// The speech files' download (see [`crate::transcription`]).
    pub(crate) transcribe: crate::transcription::TranscribeState,
}

impl Core {
    /// Starts the core: sweeps leftover work folders from an earlier run (a crash or a forced
    /// quit), creates the work root with owner-only permissions and loads the settings.
    pub fn new(opts: CoreOptions, sink: Arc<dyn EventSink>) -> ApiResult<Arc<Core>> {
        sweep_work_root(&opts.work_root)
            .map_err(|e| ApiError::io("clear the private work folder", &e))?;
        create_private_dir(&opts.work_root)
            .map_err(|e| ApiError::io("create the private work folder", &e))?;
        let config = AppConfig::load(&opts.config_dir);
        Ok(Arc::new(Core {
            opts,
            sink,
            config: Mutex::new(config),
            overnight: crate::overnight::OvernightState::default(),
            assistant: crate::assistant::AssistantState::default(),
            vault: Mutex::new(None),
            current: Mutex::new(None),
            generation: AtomicU64::new(0),
            sessions: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            last_activity: Mutex::new(Instant::now()),
            transcribe: crate::transcription::TranscribeState::default(),
        }))
    }

    /// Sends an event to the UI.
    pub(crate) fn emit<T: Serialize>(&self, event: &str, payload: &T) {
        if let Ok(value) = serde_json::to_value(payload) {
            self.sink.emit(event, value);
        }
    }

    /// The window title the current settings call for.
    pub fn window_title(&self) -> &'static str {
        if lock(&self.config).settings.discreet_mode {
            DISCREET_TITLE
        } else {
            APP_TITLE
        }
    }

    /// The current settings.
    pub fn settings(&self) -> Settings {
        lock(&self.config).settings.clone()
    }

    pub(crate) fn save_config(&self, config: &AppConfig) -> ApiResult<()> {
        config
            .save(&self.opts.config_dir)
            .map_err(|e| ApiError::io("save the app settings", &e))
    }

    // ------------------------------------------------------------------ app state

    /// `app_state()`.
    pub fn app_state(&self) -> AppState {
        let config = lock(&self.config).clone();
        AppState {
            first_run: !config.disclaimer_acknowledged,
            recent_vaults: config.recent_vaults,
            settings: config.settings,
            unlocked: self.open_case(),
        }
    }

    /// The unlocked case, if any.
    pub fn open_case(&self) -> Option<OpenCase> {
        lock(&self.current).as_ref().map(|c| c.case.clone())
    }

    /// The current lock generation (see [`Core::lock_case`]).
    pub(crate) fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// True while a case is unlocked. Never waits for a long vault operation.
    pub(crate) fn is_unlocked(&self) -> bool {
        lock(&self.current).is_some()
    }

    /// `acknowledge_disclaimer()`.
    pub fn acknowledge_disclaimer(&self) -> ApiResult<()> {
        let mut config = lock(&self.config);
        config.disclaimer_acknowledged = true;
        self.save_config(&config)
    }

    /// `settings_set(settings)`: checks, stores, and applies the window title.
    pub fn settings_set(&self, settings: Settings) -> ApiResult<Settings> {
        validate_settings(&settings)?;
        {
            let mut config = lock(&self.config);
            config.settings = settings.clone();
            self.save_config(&config)?;
        }
        self.sink.set_title(self.window_title());
        Ok(settings)
    }

    // ------------------------------------------------------------------ activity

    /// `activity()`: the person did something; pushes the auto-lock back.
    pub fn activity(&self) {
        *lock(&self.last_activity) = Instant::now();
    }

    /// Locks the case when it has been idle longer than the auto-lock time and no job is
    /// running. Returns true when it locked. The app calls this every few seconds.
    pub fn check_idle(&self, now: Instant) -> bool {
        let minutes = lock(&self.config).settings.auto_lock_minutes;
        if minutes == 0 || !self.is_unlocked() || !lock(&self.jobs).is_empty() {
            return false;
        }
        let idle = now.saturating_duration_since(*lock(&self.last_activity));
        if idle < Duration::from_secs(u64::from(minutes) * 60) {
            return false;
        }
        self.lock_case(LockReason::Idle);
        true
    }

    // ------------------------------------------------------------------ vault lifecycle

    /// `vault_create(dir, case_name, passphrase)`: makes a new case folder named after the
    /// case inside `parent` and unlocks it.
    pub fn vault_create(
        &self,
        parent: &Path,
        case_name: &str,
        passphrase: &SecretString,
    ) -> ApiResult<OpenCase> {
        use vault_core::ExposeSecret;
        let name = case_name.trim();
        if name.is_empty() {
            return Err(ApiError::invalid("Give the case a name."));
        }
        if name.chars().count() > 200 {
            return Err(ApiError::invalid(
                "That case name is too long (200 characters at most).",
            ));
        }
        if passphrase.expose_secret().chars().count() < 8 {
            return Err(ApiError::invalid(
                "The passphrase needs at least 8 characters.",
            ));
        }
        if !parent.is_dir() {
            return Err(ApiError::not_found(
                "That folder does not exist any more. Choose another folder for the case.",
            ));
        }
        let dir = parent.join(folder_name(name));
        if dir.exists() {
            return Err(ApiError::new(
                ErrorCode::AlreadyExists,
                "A folder with that name is already there. Choose another name or folder.",
            ));
        }
        let vault = Vault::create_with_params(&dir, name, passphrase, self.opts.kdf)?;
        Ok(self.install_vault(vault))
    }

    /// `vault_open(dir, passphrase)`.
    pub fn vault_open(&self, dir: &Path, passphrase: &SecretString) -> ApiResult<OpenCase> {
        if !dir.join(vault_core::VAULT_JSON).is_file() {
            return Err(ApiError::not_found(
                "There is no case in that folder. Choose the folder that holds vault.json.",
            ));
        }
        let vault = Vault::open(dir, passphrase)?;
        Ok(self.install_vault(vault))
    }

    fn install_vault(&self, vault: Vault) -> OpenCase {
        // A different case was open: close it the same way a lock would.
        self.lock_case(LockReason::User);
        let path = std::path::absolute(vault.dir()).unwrap_or_else(|_| vault.dir().to_path_buf());
        let case_name = vault.case_name().to_string();
        let dir = vault.dir().to_path_buf();
        let generation = self.generation();
        *lock(&self.vault) = Some(OpenVault {
            vault,
            path: path.clone(),
            generation,
        });
        *lock(&self.current) = Some(CurrentCase {
            case: OpenCase {
                path: path.display().to_string(),
                case_name: case_name.clone(),
            },
            path: path.clone(),
            dir,
        });
        {
            let mut config = lock(&self.config);
            config.touch_recent(&path, &case_name);
            // Recents are a convenience; failing to save them must not block the case.
            let _ = config.save(&self.opts.config_dir);
        }
        self.activity();
        OpenCase {
            path: path.display().to_string(),
            case_name,
        }
    }

    /// Locks the case: cancels jobs, closes every source (deleting its work folder) and drops
    /// the vault. Emits `locked` when the idle timer or the finished overnight review did it
    /// (the UI already knows otherwise).
    ///
    /// Never waits for a long operation: when one holds the vault (a verify, the check before
    /// an export), the lock generation moves on and that operation drops the vault as soon as
    /// it finishes; its result is replaced by "no case open".
    pub fn lock_case(&self, reason: LockReason) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let was_open = lock(&self.current).take().is_some();
        for job in lock(&self.jobs).values() {
            job.cancel.store(true, Ordering::Relaxed);
        }
        // The model worker holds case text in memory: end it, which frees all of it.
        self.assistant.kill_worker();
        self.close_all_sessions();
        self.drop_stale_vault();
        // The UI already knows when she locked it herself.
        if was_open && reason != LockReason::User {
            self.emit("locked", &Locked { reason });
        }
    }

    /// Drops the vault if it belongs to an earlier lock generation and nobody holds it now.
    /// (Whoever holds it does the same on the way out.)
    fn drop_stale_vault(&self) {
        let mut guard = match self.vault.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return,
        };
        let now = self.generation();
        if guard.as_ref().is_some_and(|v| v.generation != now) {
            guard.take();
        }
    }

    /// Closes every source session; their work folders are deleted once no job uses them.
    pub(crate) fn close_all_sessions(&self) {
        let sessions: Vec<_> = lock(&self.sessions).drain().collect();
        drop(sessions);
    }

    /// At quit: lock, then remove every work folder.
    pub fn shutdown(&self) {
        self.lock_case(LockReason::User);
        let _ = sweep_work_root(&self.opts.work_root);
    }

    /// Runs `f` with the unlocked vault.
    pub(crate) fn with_vault<T>(&self, f: impl FnOnce(&OpenVault) -> ApiResult<T>) -> ApiResult<T> {
        self.with_vault_mut(|open| f(open))
    }

    /// Runs `f` with the unlocked vault, mutably. If the case is locked while `f` runs, the
    /// vault is dropped as soon as `f` returns and the caller gets "no case open" instead of
    /// `f`'s result, so nothing from the case reaches the screen after a lock.
    pub(crate) fn with_vault_mut<T>(
        &self,
        f: impl FnOnce(&mut OpenVault) -> ApiResult<T>,
    ) -> ApiResult<T> {
        let mut guard = lock(&self.vault);
        let now = self.generation();
        if guard.as_ref().is_some_and(|v| v.generation != now) {
            guard.take();
        }
        let open = guard.as_mut().ok_or_else(ApiError::no_case)?;
        let opened_in = open.generation;
        let out = f(open);
        if self.generation() != opened_in {
            guard.take();
            return Err(ApiError::new(
                ErrorCode::NoCaseOpen,
                "The case was locked, so this was not finished. Unlock it to carry on.",
            ));
        }
        drop(guard);
        // A lock that came in just as `f` finished could not take the vault; drop it now.
        if self.generation() != opened_in {
            self.drop_stale_vault();
        }
        out
    }

    /// True when the case in `dir` is the unlocked one.
    pub(crate) fn is_open_case(&self, dir: &Path) -> bool {
        lock(&self.current)
            .as_ref()
            .is_some_and(|c| same_path(&c.path, dir) || same_path(&c.dir, dir))
    }

    /// Forgets a deleted case in the recent list.
    pub(crate) fn forget_case(&self, dir: &Path) {
        let mut config = lock(&self.config);
        config.forget(dir);
        if let Ok(abs) = std::path::absolute(dir) {
            config.forget(&abs);
        }
        let _ = config.save(&self.opts.config_dir);
    }

    /// Exhibits made from the case in `path`.
    pub(crate) fn exhibits_made(&self, path: &Path) -> u64 {
        lock(&self.config)
            .exhibits_made
            .get(&path.display().to_string())
            .copied()
            .unwrap_or(0)
    }

    /// Counts one more exhibit for the case in `path`.
    pub(crate) fn count_exhibit(&self, path: &Path) {
        let mut config = lock(&self.config);
        *config
            .exhibits_made
            .entry(path.display().to_string())
            .or_insert(0) += 1;
        let _ = config.save(&self.opts.config_dir);
    }

    // ------------------------------------------------------------------ jobs

    /// Starts a job of `kind` on a worker thread. `work` must emit its own `*-done` event;
    /// if it panics, a done event with an `Internal` error is sent for it.
    pub(crate) fn start_job(
        self: &Arc<Self>,
        kind: JobKind,
        work: impl FnOnce(&Arc<Core>, &JobCtx) + Send + 'static,
    ) -> ApiResult<JobStarted> {
        let id = format!("job-{}", uuid::Uuid::new_v4().simple());
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut jobs = lock(&self.jobs);
            if let Some(err) = busy_for(&jobs, kind) {
                return Err(err);
            }
            jobs.insert(
                id.clone(),
                JobEntry {
                    kind,
                    cancel: cancel.clone(),
                },
            );
        }
        let core = Arc::clone(self);
        let ctx = JobCtx {
            id: id.clone(),
            cancel,
        };
        let spawned = std::thread::Builder::new()
            .name(format!("evault-{kind:?}").to_lowercase())
            .spawn(move || {
                let outcome = catch_unwind(AssertUnwindSafe(|| work(&core, &ctx)));
                lock(&core.jobs).remove(&ctx.id);
                if outcome.is_err() {
                    let err = ApiError::internal(
                        "Something went wrong inside the app and this job stopped. Nothing was \
                         half-saved; please try again.",
                    );
                    core.emit_failed(kind, &ctx.id, err);
                }
                core.activity();
            });
        if let Err(e) = spawned {
            lock(&self.jobs).remove(&id);
            return Err(ApiError::io("start a worker", &e));
        }
        Ok(JobStarted { job: id })
    }

    /// Sends the `*-done` event of `kind` carrying `err`.
    pub(crate) fn emit_failed(&self, kind: JobKind, job: &str, err: ApiError) {
        let job = job.to_string();
        match kind {
            JobKind::Overnight => crate::overnight::emit_failed(self, job, err),
            JobKind::SpeedTest => self.emit(
                "speed-test-done",
                &crate::types::SpeedTestDone {
                    job,
                    profile: None,
                    error: Some(err),
                },
            ),
            JobKind::Import => self.emit(
                "import-done",
                &ImportDone {
                    job,
                    summary: None,
                    recordings: None,
                    error: Some(err),
                },
            ),
            JobKind::Documents => self.emit(
                "docs-done",
                &DocsDone {
                    job,
                    summary: None,
                    documents: Vec::new(),
                    skipped: Vec::new(),
                    error: Some(err),
                },
            ),
            JobKind::Export => self.emit(
                "export-done",
                &ExportDone {
                    job,
                    result: None,
                    error: Some(err),
                },
            ),
            JobKind::Ask => self.emit(
                "assistant-done",
                &crate::assistant::AskDone {
                    job,
                    answer: None,
                    error: Some(err),
                },
            ),
            JobKind::Transcribe => self.emit(
                "transcribe-done",
                &crate::transcription::TranscribeDone {
                    job,
                    transcribed: 0,
                    failed: Vec::new(),
                    error: Some(err),
                },
            ),
            JobKind::RecordingsAdd => self.emit(
                "recordings-add-done",
                &crate::recordings::RecordingsAddDone {
                    job,
                    added: Vec::new(),
                    already_present: 0,
                    skipped: Vec::new(),
                    needs_time_check: 0,
                    error: Some(err),
                },
            ),
            JobKind::RecordingsListen => self.emit(
                "recordings-listen-done",
                &crate::recordings::RecordingsListenDone {
                    job,
                    listened: 0,
                    separated: 0,
                    awaiting_names: 0,
                    failed: Vec::new(),
                    error: Some(err),
                },
            ),
        }
    }

    /// `Busy` when a job of `kind` could not start now (see [`one_heavy_job`]). Commands that
    /// check their input before starting the job call this first, so she hears about the
    /// running job before anything else.
    pub(crate) fn check_not_busy(&self, kind: JobKind) -> ApiResult<()> {
        match busy_for(&lock(&self.jobs), kind) {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Forgets `job` before its thread ends (used just before its done event).
    pub(crate) fn end_job(&self, job: &str) {
        lock(&self.jobs).remove(job);
    }

    /// `job_cancel(job)`: asks a running job to stop. Unknown or finished jobs are ignored.
    pub fn job_cancel(&self, job: &str) {
        if let Some(entry) = lock(&self.jobs).get(job) {
            entry.cancel.store(true, Ordering::Relaxed);
        }
        self.assistant.cancel_download(job);
        self.transcribe.cancel_download(job);
    }

    /// True while any job runs.
    pub fn jobs_running(&self) -> bool {
        !lock(&self.jobs).is_empty()
    }

    /// What closing the window now would stop, in her words, or `None` when nothing would be
    /// lost (the close guard in `lib.rs` asks before closing then).
    pub fn close_warning(&self) -> Option<&'static str> {
        let kinds: Vec<JobKind> = lock(&self.jobs).values().map(|j| j.kind).collect();
        if kinds.contains(&JobKind::Overnight) {
            return Some(
                "Your overnight review is still working. If you close the app it stops, and it \
                 picks up again next time. Keep it running?",
            );
        }
        let words = |k: JobKind| match k {
            JobKind::Import => Some(
                "The app is still bringing in your messages. If you close it now, that stops \
                 and you will need to start it again. Keep it running?",
            ),
            JobKind::Documents => Some(
                "The app is still adding your documents. If you close it now, that stops. Keep \
                 it running?",
            ),
            JobKind::Export => Some(
                "The app is still making your exhibit. If you close it now, that stops and you \
                 will need to start it again. Keep it running?",
            ),
            JobKind::Transcribe => Some(
                "The app is still listening to voice notes. If you close it now, that stops; \
                 the ones it finished are kept. Keep it running?",
            ),
            JobKind::RecordingsAdd => Some(
                "The app is still copying your recordings. If you close it now, that stops and \
                 none of this batch is kept. Keep it running?",
            ),
            JobKind::RecordingsListen => Some(
                "The app is still listening to your recordings. If you close it now, that \
                 stops; the ones it finished are kept. Keep it running?",
            ),
            JobKind::Overnight | JobKind::SpeedTest | JobKind::Ask => None,
        };
        if let Some(w) = kinds.into_iter().find_map(words) {
            return Some(w);
        }
        if self.assistant.downloading() || self.transcribe.downloading() {
            return Some(
                "The app is still downloading the AI helper files. If you close it now, the \
                 download stops; it picks up where it stopped next time. Keep it running?",
            );
        }
        None
    }
}

/// The Busy error for starting a job of `kind` while `jobs` run, if any.
fn busy_for(jobs: &HashMap<String, JobEntry>, kind: JobKind) -> Option<ApiError> {
    let running = jobs
        .values()
        .map(|j| j.kind)
        .find(|&r| r == kind || one_heavy_job(kind, r))?;
    // The words of the job that is running (she has to wait for that one).
    Some(ApiError::new(
        ErrorCode::Busy,
        match running {
            JobKind::Overnight => crate::overnight::BUSY_OVERNIGHT,
            JobKind::SpeedTest => crate::speed::BUSY_SPEED,
            JobKind::Import => "Another import is still running. Wait for it to finish.",
            JobKind::Documents => "Documents are still being added. Wait for that to finish.",
            JobKind::Export => "An exhibit is still being made. Wait for it to finish.",
            JobKind::Ask => "The assistant is still answering. Wait for it, or press Stop.",
            JobKind::Transcribe => "Voice notes are still being listened to.",
            JobKind::RecordingsAdd => "Recordings are still being copied.",
            JobKind::RecordingsListen => "Recordings are still being listened to.",
        },
    ))
}

/// One heavy job at a time on her laptop: while the overnight review runs, nothing else that
/// reads the case or runs a model may start, and it may not start while one of those runs. The
/// speed check and Ask share the model worker.
fn one_heavy_job(new: JobKind, running: JobKind) -> bool {
    let heavy_pair = |a: JobKind, b: JobKind| match a {
        JobKind::Overnight => matches!(
            b,
            JobKind::Import
                | JobKind::Documents
                | JobKind::Export
                | JobKind::Ask
                | JobKind::SpeedTest
                | JobKind::Transcribe
                | JobKind::RecordingsAdd
                | JobKind::RecordingsListen
        ),
        JobKind::SpeedTest => matches!(b, JobKind::Ask),
        // Two speech runs at once would load the speech files twice.
        JobKind::Transcribe => matches!(b, JobKind::RecordingsListen),
        _ => false,
    };
    heavy_pair(new, running) || heavy_pair(running, new)
}

/// Deletes everything inside the work root (it holds only our private work folders).
fn sweep_work_root(root: &Path) -> std::io::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.is_dir() && !path.is_symlink() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    /// A core with a fresh case unlocked, in a temporary folder.
    pub(crate) fn unlocked_core() -> (tempfile::TempDir, Arc<Core>) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut opts = CoreOptions::new(tmp.path().join("config"), tmp.path().join("work"));
        opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
        opts.backup_root = Some(tmp.path().join("Backup"));
        opts.ocr = false;
        let core = Core::new(opts, Arc::new(NullSink)).expect("core");
        let parent = tmp.path().join("Cases");
        fs::create_dir_all(&parent).expect("mkdir");
        core.vault_create(
            &parent,
            "Example case",
            &SecretString::from("fictional passphrase for Alex Example"),
        )
        .expect("create");
        (tmp, core)
    }

    #[test]
    fn lock_does_not_wait_for_a_long_vault_call() {
        let (_tmp, core) = unlocked_core();
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel::<()>();
        let worker = {
            let core = Arc::clone(&core);
            std::thread::spawn(move || {
                core.with_vault(|open| {
                    let name = open.vault.case_name().to_string();
                    let _ = entered_tx.send(());
                    // Stands in for a verify over a large case.
                    let _ = release_rx.recv();
                    Ok(name)
                })
            })
        };
        entered.recv().expect("worker holds the vault");

        let started = Instant::now();
        core.lock_case(LockReason::User);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "lock waited {:?}",
            started.elapsed()
        );
        assert!(core.open_case().is_none(), "locked at once");
        assert!(core.app_state().unlocked.is_none());

        release.send(()).expect("release");
        let after = worker.join().expect("worker");
        assert_eq!(
            after.expect_err("result withheld after the lock").code,
            ErrorCode::NoCaseOpen
        );
        assert!(lock(&core.vault).is_none(), "vault dropped by the holder");
        assert_eq!(
            core.with_vault(|_| Ok(())).expect_err("locked").code,
            ErrorCode::NoCaseOpen
        );
    }

    #[test]
    fn a_stale_vault_is_dropped_by_the_next_caller() {
        let (_tmp, core) = unlocked_core();
        // Simulate a lock that could not take the vault: move the generation on only.
        core.generation.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            core.with_vault(|_| Ok(())).expect_err("stale").code,
            ErrorCode::NoCaseOpen
        );
        assert!(lock(&core.vault).is_none());
    }

    #[test]
    fn one_heavy_job_at_a_time_in_the_running_jobs_words() {
        let jobs = |kinds: &[JobKind]| -> HashMap<String, JobEntry> {
            kinds
                .iter()
                .enumerate()
                .map(|(i, &kind)| {
                    (
                        format!("job-{i}"),
                        JobEntry {
                            kind,
                            cancel: Arc::new(AtomicBool::new(false)),
                        },
                    )
                })
                .collect()
        };
        let words =
            |running: &[JobKind], new: JobKind| busy_for(&jobs(running), new).map(|e| e.message);
        let overnight = Some(crate::overnight::BUSY_OVERNIGHT.to_string());
        for new in [
            JobKind::Import,
            JobKind::Documents,
            JobKind::Export,
            JobKind::Ask,
            JobKind::SpeedTest,
        ] {
            assert_eq!(words(&[JobKind::Overnight], new), overnight, "{new:?}");
        }
        assert_eq!(
            words(&[JobKind::Export], JobKind::Overnight).as_deref(),
            Some("An exhibit is still being made. Wait for it to finish.")
        );
        assert_eq!(
            words(&[JobKind::SpeedTest], JobKind::Ask),
            Some(crate::speed::BUSY_SPEED.to_string())
        );
        assert_eq!(words(&[JobKind::Import], JobKind::Export), None);
        assert_eq!(words(&[], JobKind::Overnight), None);
    }
}
