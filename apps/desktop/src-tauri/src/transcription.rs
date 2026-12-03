//! Listening to voice notes: turning the case's audio attachments into text on this computer
//! (docs/OVERNIGHT.md section 6.2, docs/CONTRACT.md "transcribe").
//!
//! - The speech files (Parakeet v3, about 670 MB) are opt-in: Settings "Transcribe voice
//!   notes" turns it on, then she downloads them (the only network use besides the assistant's
//!   model) or imports them from a folder. Like the assistant's download, the download is not
//!   tied to the case: it keeps going across a lock and does not hold off the auto-lock.
//! - `transcribe_run` listens to every voice note not yet transcribed, one at a time, and
//!   saves each transcript as soon as it is made, so stopping (or a lock, or a crash) keeps
//!   every one already finished and the next run carries on with the rest.
//! - The overnight review (B) calls the same code: [`Core::voice_notes_pending`],
//!   [`Core::load_speech_engine`], [`Core::transcribe_voice_note`] (one unit, with a save hook
//!   so the transcript and the run's checkpoint row can be written in one transaction) and
//!   [`Core::transcribe_pending`] (all of them, with progress), plus
//!   [`Core::download_speech_model`] for stage 1.
//! - Transcripts are derived data in the vault (`Vault::save_transcript`, audited); every
//!   display carries `Transcript::notice()`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tauri::State;
use transcribe::{AudioInput, ModelSpec, PARAKEET_V3_INT8, TranscribeError, Transcriber};
use vault_core::{AudioAttachment, Sha256Hex, Transcript, Vault};

use crate::assistant::DownloadState;
use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::types::JobStarted;
use crate::util::lock;

// ------------------------------------------------------------------ stored switch

/// What the app remembers about transcription (in `settings.json`; no case data).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscribeConfig {
    /// Settings "Transcribe voice notes" is on.
    pub enabled: bool,
}

// ------------------------------------------------------------------ IPC shapes

/// `transcribe_status()`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeStatus {
    pub enabled: bool,
    pub model_present: bool,
    /// "Parakeet v3 (25 European languages)".
    pub model_name: String,
    /// Bytes of the whole download (670,576,784).
    pub download_bytes: u64,
    /// The licence attribution, shown in Settings.
    pub attribution: String,
    pub download: Option<DownloadState>,
    /// Distinct voice notes the open case holds (0 when no case is open).
    pub voice_notes_total: u64,
    pub voice_notes_transcribed: u64,
    /// The files that tell voices apart are here (`speakers-v1`).
    pub speakers_present: bool,
    /// Bytes of their download (35,590,953).
    pub speakers_download_bytes: u64,
    /// Their licence attribution, shown in Settings.
    pub speakers_attribution: String,
    /// Recordings in the open case, and how many have been listened to.
    pub recordings_total: u64,
    pub recordings_listened: u64,
}

/// Event `transcribe-download-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeDownloadProgress {
    pub job: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
}

/// Event `transcribe-download-done`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeDownloadDone {
    pub job: String,
    pub ok: bool,
    pub error: Option<ApiError>,
}

/// Event `transcribe-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeProgress {
    pub job: String,
    pub done: u64,
    pub total: u64,
    /// "Listening to voice note 12 of 41".
    pub activity: String,
}

/// A voice note that could not be listened to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeFailure {
    pub message_guid: String,
    /// Who sent it ("You" for her own).
    pub sender_name: String,
    pub sent_utc: DateTime<Utc>,
    /// Plain words, no codes.
    pub reason: String,
}

/// Event `transcribe-done`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscribeDone {
    pub job: String,
    /// Voice notes listened to and saved in this run.
    pub transcribed: u64,
    pub failed: Vec<TranscribeFailure>,
    /// Why the run stopped early (stopped by her, the case locked, the speech files would not
    /// open). Every transcript saved before it stays saved.
    pub error: Option<ApiError>,
}

/// One timed piece of a transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegmentView {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// `transcript_get(sha256)`: shown under an audio attachment in the timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptView {
    pub text: String,
    pub language: Option<String>,
    pub segments: Vec<TranscriptSegmentView>,
    pub incomplete: bool,
    /// `Transcript::notice()`: shown beside the text, always.
    pub notice: String,
}

impl From<&Transcript> for TranscriptView {
    fn from(t: &Transcript) -> Self {
        TranscriptView {
            text: t.text.clone(),
            language: t.language.clone(),
            segments: t
                .segments
                .iter()
                .map(|s| TranscriptSegmentView {
                    start_ms: s.start_ms,
                    end_ms: s.end_ms,
                    text: s.text.clone(),
                })
                .collect(),
            incomplete: t.incomplete,
            notice: t.notice(),
        }
    }
}

// ------------------------------------------------------------------ the engine

/// Something that turns audio into a transcript: the real [`Transcriber`], or a stand-in in
/// tests.
pub trait SpeechEngine: Send + Sync {
    /// The catalog id written into each transcript.
    fn model_id(&self) -> &str;
    /// Decodes and transcribes `input`; `cancel` stops it soon with `Cancelled`.
    fn transcribe(
        &self,
        input: &AudioInput,
        cancel: &AtomicBool,
    ) -> Result<Transcript, TranscribeError>;
    /// Transcribes decoded audio and gives every word with its time (recordings). The default
    /// gives no words, so the speaker split falls back to whole segments.
    fn transcribe_words(
        &self,
        audio: &transcribe::Audio,
        cancel: &AtomicBool,
    ) -> Result<(Transcript, Vec<transcribe::Word>), TranscribeError> {
        let input = AudioInput::Bytes {
            data: transcribe::wav_bytes(&audio.samples),
            extension: Some("wav".into()),
        };
        Ok((self.transcribe(&input, cancel)?, Vec::new()))
    }
}

impl SpeechEngine for Transcriber {
    fn model_id(&self) -> &str {
        self.model().id
    }

    fn transcribe(
        &self,
        input: &AudioInput,
        cancel: &AtomicBool,
    ) -> Result<Transcript, TranscribeError> {
        Transcriber::transcribe(self, input, cancel)
    }

    fn transcribe_words(
        &self,
        audio: &transcribe::Audio,
        cancel: &AtomicBool,
    ) -> Result<(Transcript, Vec<transcribe::Word>), TranscribeError> {
        Transcriber::transcribe_words(self, audio, cancel)
    }
}

// ------------------------------------------------------------------ runtime state

struct SpeechDownload {
    state: DownloadState,
    cancel: Arc<AtomicBool>,
}

/// The speech download and test hooks. Lives in [`Core`].
#[derive(Default)]
pub struct TranscribeState {
    download: Mutex<Option<SpeechDownload>>,
    /// True while `transcribe_run` listens (the speech files must not be removed).
    listening: AtomicBool,
    test_engine: Mutex<Option<Arc<dyn SpeechEngine>>>,
    test_spec: Mutex<Option<&'static ModelSpec>>,
    /// Tests only: tells voices apart instead of the real speaker files.
    pub(crate) test_speakers: Mutex<Option<Arc<dyn crate::recordings::SpeakerEngine>>>,
    /// The playback mode chosen per recording id (`recording_playback`).
    pub(crate) playback: Mutex<std::collections::HashMap<String, crate::recordings::PlaybackMode>>,
}

impl TranscribeState {
    /// Stops the speech download whose job id is `job`, if that is the one running.
    pub(crate) fn cancel_download(&self, job: &str) {
        if let Some(d) = lock(&self.download).as_ref()
            && d.state.job == job
        {
            d.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// True while the speech files are downloading.
    pub(crate) fn downloading(&self) -> bool {
        lock(&self.download).is_some()
    }
}

// ------------------------------------------------------------------ for the overnight run

/// A voice note not yet listened to, with what the screens say about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingVoiceNote {
    /// The recording (one per distinct SHA-256; the first message carrying it).
    pub audio: AudioAttachment,
    /// Who sent it ("You" for her own).
    pub sender_name: String,
    pub from_me: bool,
    pub sent_utc: DateTime<Utc>,
}

impl PendingVoiceNote {
    /// The failure record for this note.
    fn failure(&self, reason: impl Into<String>) -> TranscribeFailure {
        TranscribeFailure {
            message_guid: self.audio.message_guid.clone(),
            sender_name: self.sender_name.clone(),
            sent_utc: self.sent_utc,
            reason: reason.into(),
        }
    }
}

/// What [`Core::transcribe_pending`] reports as it goes.
#[derive(Debug)]
pub enum VoiceNoteEvent<'a> {
    /// About to listen to `note` (`index` counts from 0).
    Started {
        index: usize,
        total: usize,
        note: &'a PendingVoiceNote,
        /// "Listening to voice note 12 of 41".
        activity: String,
    },
    /// Finished `note`: saved (`failure` is `None`) or could not be listened to.
    Finished {
        index: usize,
        total: usize,
        note: &'a PendingVoiceNote,
        failure: Option<&'a TranscribeFailure>,
        /// How long it took (feeds the time-left estimate).
        ms: u64,
    },
}

/// The result of [`Core::transcribe_pending`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscribeSummary {
    /// Notes listened to and saved.
    pub transcribed: u64,
    /// Notes that could not be listened to (each a "Things to check" item).
    pub failed: Vec<TranscribeFailure>,
    /// Set when the run stopped before the end (stopped, locked, speech files unusable).
    pub stopped: Option<ApiError>,
}

/// How a finished transcript is stored. The default is `Vault::save_transcript`; the overnight
/// run passes one that writes the transcript and its checkpoint row in one transaction.
pub type SaveTranscript<'a> =
    dyn FnMut(&mut Vault, &PendingVoiceNote, &Transcript) -> ApiResult<()> + 'a;

/// `Vault::save_transcript`, as a [`SaveTranscript`].
pub fn save_in_vault(vault: &mut Vault, note: &PendingVoiceNote, t: &Transcript) -> ApiResult<()> {
    vault.save_transcript(&note.audio.sha256, t)?;
    Ok(())
}

/// "Listening to voice note 12 of 41".
pub fn listening_words(index: usize, total: usize) -> String {
    format!("Listening to voice note {} of {total}", index + 1)
}

// ------------------------------------------------------------------ helpers

impl From<TranscribeError> for ApiError {
    fn from(e: TranscribeError) -> Self {
        match e {
            TranscribeError::Cancelled => ApiError::cancelled("Stopped."),
            TranscribeError::Network(m) => ApiError::new(
                ErrorCode::Io,
                format!(
                    "The download stopped ({m}). Check the internet connection and press \
                     Download again; it picks up where it left off."
                ),
            ),
            TranscribeError::HashMismatch => ApiError::invalid(
                "Those are not the speech files this app accepts (their size or fingerprint does \
                 not match). Nothing was kept.",
            ),
            TranscribeError::ModelMissing => ApiError::not_found(
                "The speech files are not on this computer yet. Download them in Settings.",
            ),
            TranscribeError::ModelLoad(_) => ApiError::internal(
                "The speech files could not be opened. Remove them in Settings and download \
                 them again.",
            ),
            TranscribeError::Io(e) => ApiError::io("use the speech files", &e),
            TranscribeError::Unsupported(_) | TranscribeError::Decode(_) => {
                ApiError::new(ErrorCode::Unsupported, failure_words(&e))
            }
            TranscribeError::TooLong(_) => ApiError::invalid(failure_words(&e)),
        }
    }
}

/// Plain words for a voice note that could not be listened to.
fn failure_words(e: &TranscribeError) -> String {
    match e {
        TranscribeError::Unsupported(_) => {
            "The app can't play this kind of recording, so it could not be listened to.".into()
        }
        TranscribeError::Decode(_) => {
            "The recording is damaged, so it could not be listened to.".into()
        }
        TranscribeError::TooLong(_) => {
            "The recording is longer than 3 hours, so it was not listened to.".into()
        }
        _ => "This voice note could not be listened to.".into(),
    }
}

/// True for errors about one recording (the run carries on with the next one).
fn is_per_note(e: &TranscribeError) -> bool {
    matches!(
        e,
        TranscribeError::Unsupported(_) | TranscribeError::Decode(_) | TranscribeError::TooLong(_)
    )
}

/// The file extension a decoder hint wants: from the file name, else from the type.
fn audio_extension(a: &AudioAttachment) -> Option<String> {
    let from_name = a
        .file_name
        .as_deref()
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 5);
    from_name.or_else(|| {
        let uti = a.uti.as_deref().unwrap_or_default();
        let mime = a
            .mime_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let ext = if uti == "com.apple.coreaudio-format" || mime.contains("x-caf") {
            "caf"
        } else if uti == "public.mpeg-4-audio"
            || uti == "com.apple.m4a-audio"
            || mime == "audio/mp4"
        {
            "m4a"
        } else if uti == "public.mp3" || mime == "audio/mpeg" {
            "mp3"
        } else if uti == "org.xiph.opus" || mime == "audio/opus" {
            "opus"
        } else if uti == "org.xiph.ogg-audio" || mime == "audio/ogg" {
            "ogg"
        } else if mime == "audio/wav" || mime == "audio/x-wav" {
            "wav"
        } else {
            return None;
        };
        Some(ext.to_string())
    })
}

/// Sets a flag for as long as it lives (cleared even if the job panics).
struct Flag<'a>(&'a AtomicBool);

impl<'a> Flag<'a> {
    fn raise(flag: &'a AtomicBool) -> Flag<'a> {
        flag.store(true, Ordering::SeqCst);
        Flag(flag)
    }
}

impl Drop for Flag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn locked_error() -> ApiError {
    ApiError::new(
        ErrorCode::NoCaseOpen,
        "The case was locked, so listening stopped. The voice notes finished before that are \
         saved.",
    )
}

impl Core {
    fn speech_spec(&self) -> &'static ModelSpec {
        (*lock(&self.transcribe.test_spec)).unwrap_or(&PARAKEET_V3_INT8)
    }

    /// The id of the speech model transcripts are made with.
    pub(crate) fn speech_model_id(&self) -> String {
        match self.test_engine() {
            // A stand-in engine's transcripts carry its own id.
            Some(e) => e.model_id().to_string(),
            None => self.speech_spec().id.to_string(),
        }
    }

    fn test_engine(&self) -> Option<Arc<dyn SpeechEngine>> {
        lock(&self.transcribe.test_engine).clone()
    }

    /// True when the speech files are on this computer (or a test engine stands in).
    pub fn speech_model_present(&self) -> bool {
        self.test_engine().is_some()
            || transcribe::model_present(&self.opts.models_dir, self.speech_spec())
    }

    /// Tests only: listen with `engine` instead of the real model, and/or download and import
    /// `spec` instead of the pinned catalog model.
    #[doc(hidden)]
    pub fn set_speech_test_hooks(
        &self,
        engine: Option<Arc<dyn SpeechEngine>>,
        spec: Option<&'static ModelSpec>,
    ) {
        *lock(&self.transcribe.test_engine) = engine;
        *lock(&self.transcribe.test_spec) = spec;
    }

    fn update_transcribe(&self, f: impl FnOnce(&mut TranscribeConfig)) -> ApiResult<()> {
        let mut config = lock(&self.config);
        f(&mut config.transcribe);
        self.save_config(&config)
    }

    /// `transcribe_status()`.
    pub fn transcribe_status(&self) -> TranscribeStatus {
        let spec = self.speech_spec();
        let (total, transcribed, rec_total, rec_listened) = if self.is_unlocked() {
            self.with_vault(|open| {
                let all = open.vault.audio_attachments()?.len() as u64;
                let left = open.vault.attachments_needing_transcripts()?.len() as u64;
                let recs = open.vault.recordings()?;
                let mut listened = 0u64;
                for r in &recs {
                    if open.vault.transcript_for(&r.sha256)?.is_some() {
                        listened += 1;
                    }
                }
                Ok((all, all.saturating_sub(left), recs.len() as u64, listened))
            })
            .unwrap_or((0, 0, 0, 0))
        } else {
            (0, 0, 0, 0)
        };
        TranscribeStatus {
            enabled: lock(&self.config).transcribe.enabled,
            model_present: self.speech_model_present(),
            model_name: spec.name.to_string(),
            download_bytes: spec.total_size(),
            attribution: spec.attribution.to_string(),
            download: lock(&self.transcribe.download)
                .as_ref()
                .map(|d| d.state.clone()),
            voice_notes_total: total,
            voice_notes_transcribed: transcribed,
            speakers_present: self.speakers_present(),
            speakers_download_bytes: transcribe::SPEAKER_MODELS.total_size(),
            speakers_attribution: transcribe::SPEAKER_MODELS.attribution.to_string(),
            recordings_total: rec_total,
            recordings_listened: rec_listened,
        }
    }

    /// `transcribe_enable(enabled)`: the Settings switch. The speech files stay until she
    /// removes them.
    pub fn transcribe_enable(&self, enabled: bool) -> ApiResult<TranscribeStatus> {
        self.update_transcribe(|t| t.enabled = enabled)?;
        Ok(self.transcribe_status())
    }

    /// Downloads the speech files (resumable, every file checked by SHA-256) and reports
    /// progress as `progress(done_bytes, total_bytes)`. Only one download runs at a time
    /// (Busy otherwise); `cancel` stops it between reads and keeps what has arrived. Used by
    /// `transcribe_download` and by the overnight run's first stage.
    pub fn download_speech_model(
        &self,
        job: &str,
        cancel: Arc<AtomicBool>,
        progress: &dyn Fn(u64, u64),
    ) -> ApiResult<PathBuf> {
        let spec = self.speech_spec();
        let root = self.opts.models_dir.clone();
        let speech_needed = !transcribe::model_present(&root, spec);
        // The speaker files come with the speech files (same opt-in); tests that stand in a
        // fake speech catalog never reach the network for them.
        let speakers_needed = lock(&self.transcribe.test_spec).is_none()
            && lock(&self.transcribe.test_speakers).is_none()
            && !transcribe::speaker_models_present(&root);
        let speech_total = if speech_needed || !speakers_needed {
            spec.total_size()
        } else {
            0
        };
        let total = speech_total
            + if speakers_needed {
                transcribe::SPEAKER_MODELS.total_size()
            } else {
                0
            };
        {
            let mut slot = lock(&self.transcribe.download);
            if slot.is_some() {
                return Err(ApiError::new(
                    ErrorCode::Busy,
                    "The speech files are still downloading.",
                ));
            }
            *slot = Some(SpeechDownload {
                state: DownloadState {
                    job: job.to_string(),
                    model_id: spec.id.to_string(),
                    done_bytes: 0,
                    total_bytes: total,
                },
                cancel: Arc::clone(&cancel),
            });
        }
        let report = |done: u64, total: u64| {
            if let Some(d) = lock(&self.transcribe.download).as_mut() {
                d.state.done_bytes = done;
                d.state.total_bytes = total;
            }
            progress(done, total);
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let dir = if speech_total > 0 {
                transcribe::download_model(spec, &root, &|d, _| report(d, total), &cancel)?
            } else {
                transcribe::model_dir(&root, spec)
            };
            if speakers_needed {
                transcribe::download_speaker_models(
                    &root,
                    &|d, _| report(speech_total + d, total),
                    &cancel,
                )?;
            }
            Ok(dir)
        }));
        lock(&self.transcribe.download).take();
        match result {
            Ok(Ok(dir)) => Ok(dir),
            Ok(Err(TranscribeError::HashMismatch)) => Err(ApiError::invalid(
                "A downloaded speech file did not match its fingerprint, so it was deleted. \
                 Press Download to try again.",
            )),
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Err(ApiError::internal(
                "Something went wrong inside the app and the download stopped.",
            )),
        }
    }

    /// `transcribe_download()`: fetches the speech files on a worker thread; events
    /// `transcribe-download-progress` and `transcribe-download-done`.
    pub fn transcribe_download(self: &Arc<Self>) -> ApiResult<JobStarted> {
        if self.transcribe.downloading() {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "The speech files are still downloading.",
            ));
        }
        let job = format!("job-{}", uuid::Uuid::new_v4().simple());
        let core = Arc::clone(self);
        let id = job.clone();
        std::thread::Builder::new()
            .name("evault-speech-download".into())
            .spawn(move || {
                let cancel = Arc::new(AtomicBool::new(false));
                let progress = |done: u64, total: u64| {
                    core.emit(
                        "transcribe-download-progress",
                        &TranscribeDownloadProgress {
                            job: id.clone(),
                            done_bytes: done,
                            total_bytes: total,
                        },
                    );
                };
                let error = core.download_speech_model(&id, cancel, &progress).err();
                core.emit(
                    "transcribe-download-done",
                    &TranscribeDownloadDone {
                        job: id,
                        ok: error.is_none(),
                        error,
                    },
                );
            })
            .map_err(|e| ApiError::io("start the download", &e))?;
        Ok(JobStarted { job })
    }

    /// `transcribe_import_model(dir)`: the four speech files from a folder she already has
    /// (checked by size and fingerprint before anything is copied).
    pub fn transcribe_import_model(&self, dir: &Path) -> ApiResult<TranscribeStatus> {
        if self.transcribe.downloading() {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "The speech files are still downloading. Cancel the download first.",
            ));
        }
        if !dir.is_dir() {
            return Err(ApiError::not_found(
                "That folder does not exist any more. Choose the folder that holds the speech \
                 files.",
            ));
        }
        let spec = self.speech_spec();
        let missing: Vec<&str> = spec
            .files()
            .iter()
            .map(|f| f.file_name)
            .filter(|name| !dir.join(name).is_file())
            .collect();
        let has_speakers = transcribe::folder_has_speaker_models(dir);
        if has_speakers {
            transcribe::import_speaker_models(dir, &self.opts.models_dir, &AtomicBool::new(false))?;
            if !missing.is_empty() {
                return Ok(self.transcribe_status());
            }
        }
        if !missing.is_empty() {
            return Err(ApiError::not_found(format!(
                "That folder does not hold the speech files. It needs these four: {}.",
                spec.files()
                    .iter()
                    .map(|f| f.file_name)
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        transcribe::import_model(spec, dir, &self.opts.models_dir, &AtomicBool::new(false))?;
        Ok(self.transcribe_status())
    }

    /// `transcribe_remove_model()`: deletes the speech files (and any half download).
    /// Transcripts already made stay in the case.
    pub fn transcribe_remove_model(&self) -> ApiResult<()> {
        if self.transcribe.downloading() {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "The speech files are still downloading. Cancel the download first.",
            ));
        }
        self.check_not_busy(JobKind::RecordingsListen)?;
        if self.transcribe.listening.load(Ordering::SeqCst) {
            return Err(ApiError::new(
                ErrorCode::Busy,
                "Voice notes are still being listened to.",
            ));
        }
        // The overnight review listens with these files too.
        self.check_not_busy(JobKind::Transcribe)?;
        let spec = self.speech_spec();
        let dir = transcribe::model_dir(&self.opts.models_dir, spec);
        for f in spec.files() {
            for name in [f.file_name.to_string(), format!("{}.part", f.file_name)] {
                match fs::remove_file(dir.join(name)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(ApiError::io("remove the speech files", &e)),
                }
            }
        }
        // The folder only held these files; leave it if anything else is in it.
        let _ = fs::remove_dir(&dir);
        let speakers = transcribe::speaker_models_dir(&self.opts.models_dir);
        for f in transcribe::SPEAKER_MODELS.files() {
            for name in [f.file_name.to_string(), format!("{}.part", f.file_name)] {
                match fs::remove_file(speakers.join(name)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(ApiError::io("remove the speaker files", &e)),
                }
            }
        }
        let _ = fs::remove_dir(&speakers);
        Ok(())
    }

    /// `transcript_get(sha256)`: the newest transcript of the audio with these bytes.
    pub fn transcript_get(&self, sha256: &Sha256Hex) -> ApiResult<Option<TranscriptView>> {
        let ok = sha256.0.len() == 64 && sha256.0.bytes().all(|b| b.is_ascii_hexdigit());
        if !ok {
            return Err(ApiError::invalid("That is not a file fingerprint."));
        }
        let key = Sha256Hex(sha256.0.to_ascii_lowercase());
        self.with_vault(|open| {
            Ok(open
                .vault
                .transcript_for(&key)?
                .as_ref()
                .map(TranscriptView::from))
        })
    }

    /// Voice notes in the open case not yet listened to, oldest first, one per recording.
    pub fn voice_notes_pending(&self) -> ApiResult<Vec<PendingVoiceNote>> {
        self.with_vault(|open| {
            let vault = &open.vault;
            let names: std::collections::HashMap<String, String> = vault
                .handles()?
                .into_iter()
                .map(|h| {
                    let name = h
                        .display_name
                        .filter(|n| !n.trim().is_empty())
                        .unwrap_or(h.raw);
                    (h.key, name)
                })
                .collect();
            let mut out = Vec::new();
            for audio in vault.attachments_needing_transcripts()? {
                let Some(m) = vault.message(&audio.message_guid)? else {
                    continue;
                };
                let sender_name = match (&m.sender, m.is_from_me) {
                    (_, true) | (None, _) => "You".to_string(),
                    (Some(k), false) => names.get(k).cloned().unwrap_or_else(|| k.clone()),
                };
                out.push(PendingVoiceNote {
                    sender_name,
                    from_me: m.is_from_me,
                    sent_utc: m.sent_utc,
                    audio,
                });
            }
            Ok(out)
        })
    }

    /// Loads the speech model (a few seconds, about 1 GB of memory). Keep it for a whole run
    /// and drop it afterwards to free the memory.
    pub fn load_speech_engine(&self) -> ApiResult<Arc<dyn SpeechEngine>> {
        if let Some(engine) = self.test_engine() {
            return Ok(engine);
        }
        let spec = self.speech_spec();
        let dir = transcribe::model_dir(&self.opts.models_dir, spec);
        let transcriber = Transcriber::load(spec, &dir)?;
        Ok(Arc::new(transcriber))
    }

    /// Listens to one voice note and saves its transcript with `save` (one unit of work).
    ///
    /// - `Ok(Ok(transcript))`: saved.
    /// - `Ok(Err(failure))`: this recording could not be listened to (damaged, unknown kind,
    ///   unreadable stored copy); nothing was saved, carry on with the next one.
    /// - `Err(error)`: stop the whole run: cancelled, the case locked, or the speech files
    ///   would not work.
    ///
    /// The vault is held only to read the audio and to save; listening runs without it.
    pub fn transcribe_voice_note(
        &self,
        engine: &dyn SpeechEngine,
        note: &PendingVoiceNote,
        cancel: &AtomicBool,
        save: &mut SaveTranscript<'_>,
    ) -> ApiResult<Result<Transcript, TranscribeFailure>> {
        let generation = self.generation();
        let read = self
            .with_vault(|open| Ok(open.vault.read_blob(&note.audio.sha256)))
            .map_err(|e| {
                if e.code == ErrorCode::NoCaseOpen {
                    locked_error()
                } else {
                    e
                }
            })?;
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(_) => {
                return Ok(Err(note.failure(
                    "The stored copy of this voice note could not be read. Use \"Check this \
                     case\" in Settings.",
                )));
            }
        };
        // A lock sets `cancel` too; say which it was.
        let stop = |e: ApiError| {
            if self.generation() != generation {
                locked_error()
            } else {
                e
            }
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(stop(ApiError::cancelled("Stopped.")));
        }
        let input = AudioInput::Bytes {
            data: bytes,
            extension: audio_extension(&note.audio),
        };
        let transcript = match engine.transcribe(&input, cancel) {
            Ok(t) => t,
            Err(e) if is_per_note(&e) => return Ok(Err(note.failure(failure_words(&e)))),
            Err(e) => return Err(stop(e.into())),
        };
        if self.generation() != generation {
            return Err(locked_error());
        }
        self.with_vault_mut(|open| {
            if self.generation() != generation {
                return Err(locked_error());
            }
            save(&mut open.vault, note, &transcript)
        })
        .map_err(|e| {
            if e.code == ErrorCode::NoCaseOpen {
                locked_error()
            } else {
                e
            }
        })?;
        Ok(Ok(transcript))
    }

    /// Listens to `notes` one at a time with [`Core::transcribe_voice_note`], reporting each
    /// start and end through `on_event`. Stops at the first run-wide error (kept in
    /// [`TranscribeSummary::stopped`]); every transcript saved before it stays saved.
    pub fn transcribe_pending(
        &self,
        engine: &dyn SpeechEngine,
        notes: &[PendingVoiceNote],
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(VoiceNoteEvent<'_>),
        save: &mut SaveTranscript<'_>,
    ) -> TranscribeSummary {
        let mut summary = TranscribeSummary::default();
        let total = notes.len();
        for (index, note) in notes.iter().enumerate() {
            if cancel.load(Ordering::SeqCst) {
                summary.stopped = Some(if self.is_unlocked() {
                    ApiError::cancelled("Stopped.")
                } else {
                    locked_error()
                });
                break;
            }
            on_event(VoiceNoteEvent::Started {
                index,
                total,
                note,
                activity: listening_words(index, total),
            });
            let started = Instant::now();
            let failure = match self.transcribe_voice_note(engine, note, cancel, save) {
                Ok(Ok(_)) => {
                    summary.transcribed += 1;
                    None
                }
                Ok(Err(f)) => Some(f),
                Err(e) => {
                    summary.stopped = Some(e);
                    break;
                }
            };
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            on_event(VoiceNoteEvent::Finished {
                index,
                total,
                note,
                failure: failure.as_ref(),
                ms,
            });
            if let Some(f) = failure {
                summary.failed.push(f);
            }
        }
        summary
    }

    /// `transcribe_run()`: listens to every voice note not yet listened to, now, on a worker
    /// thread; events `transcribe-progress` and `transcribe-done`.
    pub fn transcribe_run(self: &Arc<Self>) -> ApiResult<JobStarted> {
        if !self.is_unlocked() {
            return Err(ApiError::no_case());
        }
        if !lock(&self.config).transcribe.enabled {
            return Err(ApiError::invalid(
                "Turn on \"Listen to voice notes and recordings\" in Settings first.",
            ));
        }
        if !self.speech_model_present() {
            return Err(ApiError::not_found(
                "The speech files are not on this computer yet. Download them in Settings.",
            ));
        }
        self.start_job(JobKind::Transcribe, |core, ctx| {
            let done = {
                let _listening = Flag::raise(&core.transcribe.listening);
                core.run_transcribe_job(ctx)
            };
            core.emit("transcribe-done", &done);
        })
    }

    fn run_transcribe_job(&self, ctx: &JobCtx) -> TranscribeDone {
        let progress = |done: usize, total: usize, activity: String| {
            self.emit(
                "transcribe-progress",
                &TranscribeProgress {
                    job: ctx.id.clone(),
                    done: done as u64,
                    total: total as u64,
                    activity,
                },
            );
        };
        let fail = |error: ApiError| TranscribeDone {
            job: ctx.id.clone(),
            transcribed: 0,
            failed: Vec::new(),
            error: Some(error),
        };
        let notes = match self.voice_notes_pending() {
            Ok(notes) => notes,
            Err(e) => return fail(e),
        };
        if notes.is_empty() {
            progress(0, 0, "Every voice note has been listened to already".into());
            return TranscribeDone {
                job: ctx.id.clone(),
                transcribed: 0,
                failed: Vec::new(),
                error: None,
            };
        }
        progress(0, notes.len(), "Getting the speech files ready".into());
        let engine = match self.load_speech_engine() {
            Ok(engine) => engine,
            Err(e) => return fail(e),
        };
        let mut on_event = |event: VoiceNoteEvent<'_>| match event {
            VoiceNoteEvent::Started {
                index,
                total,
                activity,
                ..
            } => progress(index, total, activity),
            VoiceNoteEvent::Finished { index, total, .. } => {
                let activity = if index + 1 == total {
                    let notes = if total == 1 {
                        "voice note"
                    } else {
                        "voice notes"
                    };
                    format!("Listened to {total} {notes}")
                } else {
                    listening_words(index + 1, total)
                };
                progress(index + 1, total, activity);
            }
        };
        let summary = self.transcribe_pending(
            engine.as_ref(),
            &notes,
            &ctx.cancel,
            &mut on_event,
            &mut save_in_vault,
        );
        // Frees the model's memory before the done event.
        drop(engine);
        TranscribeDone {
            job: ctx.id.clone(),
            transcribed: summary.transcribed,
            failed: summary.failed,
            error: summary.stopped.map(|e| {
                if e.code == ErrorCode::Cancelled {
                    ApiError::cancelled(
                        "Stopped. The voice notes listened to so far are saved; the rest will \
                         be listened to next time.",
                    )
                } else {
                    e
                }
            }),
        }
    }
}

// ------------------------------------------------------------------ commands

type CoreState<'a> = State<'a, Arc<Core>>;

/// Runs `f` off the async runtime (each counts as activity for the auto-lock).
async fn blocking<T: Send + 'static>(
    core: &CoreState<'_>,
    f: impl FnOnce(&Arc<Core>) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let core = Arc::clone(core.inner());
    tauri::async_runtime::spawn_blocking(move || {
        core.activity();
        f(&core)
    })
    .await
    .map_err(|_| ApiError::internal("Something went wrong inside the app. Please try again."))?
}

/// `transcribe_status()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcribe_status(core: CoreState<'_>) -> ApiResult<TranscribeStatus> {
    blocking(&core, |c| Ok(c.transcribe_status())).await
}

/// `transcribe_enable(enabled)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcribe_enable(core: CoreState<'_>, enabled: bool) -> ApiResult<TranscribeStatus> {
    blocking(&core, move |c| c.transcribe_enable(enabled)).await
}

/// `transcribe_download()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcribe_download(core: CoreState<'_>) -> ApiResult<JobStarted> {
    blocking(&core, |c| c.transcribe_download()).await
}

/// `transcribe_import_model(dir)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcribe_import_model(
    core: CoreState<'_>,
    dir: String,
) -> ApiResult<TranscribeStatus> {
    blocking(&core, move |c| {
        c.transcribe_import_model(&PathBuf::from(dir))
    })
    .await
}

/// `transcribe_remove_model()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcribe_remove_model(core: CoreState<'_>) -> ApiResult<()> {
    blocking(&core, |c| c.transcribe_remove_model()).await
}

/// `transcribe_run()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcribe_run(core: CoreState<'_>) -> ApiResult<JobStarted> {
    blocking(&core, |c| c.transcribe_run()).await
}

/// `transcript_get(sha256)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn transcript_get(
    core: CoreState<'_>,
    sha256: Sha256Hex,
) -> ApiResult<Option<TranscriptView>> {
    blocking(&core, move |c| c.transcript_get(&sha256)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(name: Option<&str>, uti: Option<&str>, mime: Option<&str>) -> AudioAttachment {
        AudioAttachment {
            sha256: Sha256Hex("0".repeat(64)),
            attachment_guid: "ATT-1".into(),
            message_guid: "MSG-1".into(),
            mime_type: mime.map(str::to_string),
            uti: uti.map(str::to_string),
            file_name: name.map(str::to_string),
            size_bytes: None,
        }
    }

    #[test]
    fn extensions_come_from_the_name_then_the_type() {
        assert_eq!(
            audio_extension(&audio(Some("PTT-1.OPUS"), None, None)).as_deref(),
            Some("opus")
        );
        assert_eq!(
            audio_extension(&audio(None, Some("com.apple.coreaudio-format"), None)).as_deref(),
            Some("caf")
        );
        assert_eq!(
            audio_extension(&audio(Some("Audio Message"), None, Some("audio/mpeg"))).as_deref(),
            Some("mp3")
        );
        assert_eq!(audio_extension(&audio(None, None, None)), None);
    }

    #[test]
    fn per_note_errors_are_told_apart_from_run_errors() {
        assert!(is_per_note(&TranscribeError::Decode("bad".into())));
        assert!(is_per_note(&TranscribeError::TooLong(180)));
        assert!(!is_per_note(&TranscribeError::Cancelled));
        assert!(!is_per_note(&TranscribeError::ModelLoad("x".into())));
        assert_eq!(listening_words(11, 41), "Listening to voice note 12 of 41");
    }

    #[test]
    fn old_settings_files_load_with_transcription_off() {
        let c: crate::config::AppConfig =
            serde_json::from_str(r#"{"version":1,"disclaimer_acknowledged":true}"#)
                .expect("old file");
        assert!(!c.transcribe.enabled);
    }
}
