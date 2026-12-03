//! The speed check (docs/OVERNIGHT.md section 2.6): how fast THIS computer reads and writes with
//! the AI helper, listens to speech and reads a page picture, so the overnight estimate is for
//! her computer and not a best case. Everything it reads is fictional and built in; no case
//! data is touched and the result (numbers only) is stored in `settings.json`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use case_review::prompt::{MONTH_USER, OVERNIGHT_N_CTX, SPEED_ANSWER_TOKENS};
use case_review::{DEFAULT_SPEED, SpeedProfile, SpeedSource, speed_prompt};
use chrono::Utc;
use local_llm::GenerateRequest;

use crate::core::{Core, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::overnight::{AssistantPick, Engines};
use crate::types::{JobStarted, SpeedTestDone, SpeedTestProgress};
use crate::util::lock;

/// Busy words while it runs.
pub const BUSY_SPEED: &str = "The speed check is still running. It takes about 2 minutes.";

/// A fictional 4.6-second voice clip (the transcribe crate's test recording).
const CLIP: &[u8] = include_bytes!("../../../../crates/transcribe/testdata/en.opus");
/// A fictional typed letter from Alex Example, as a page picture.
const PAGE: &[u8] = include_bytes!("../assets/speed-page.png");
/// Times the clip is listened to.
const CLIP_RUNS: u32 = 3;
/// Steps shown while it runs.
const STEPS: u32 = 4;

fn missing() -> ApiError {
    ApiError::new(
        ErrorCode::NotFound,
        "The AI helper files are not on this computer yet.",
    )
}

/// Measures this computer. `progress(activity, done, total)` is called before each step.
pub(crate) fn measure(
    core: &Core,
    engines: &dyn Engines,
    pick: &AssistantPick,
    generation: u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&str, u32, u32),
) -> ApiResult<SpeedProfile> {
    let stopped = || {
        cancel
            .load(std::sync::atomic::Ordering::Relaxed)
            .then(|| ApiError::cancelled("Stopped."))
    };

    progress("Loading the AI helper", 0, STEPS);
    let t = Instant::now();
    let model = engines.load_text(core, pick, generation)?;
    let assistant_load_s = t.elapsed().as_secs_f64();
    if let Some(e) = stopped() {
        return Err(e);
    }

    progress("Timing how fast the AI helper reads and writes", 1, STEPS);
    let req = GenerateRequest {
        system: speed_prompt(),
        user: MONTH_USER.to_string(),
        max_tokens: SPEED_ANSWER_TOKENS,
        temperature: 0.0,
        n_ctx: OVERNIGHT_N_CTX,
        keep_prefix: false,
    };
    let stats = model
        .generate(&req, &mut |_| {}, cancel)
        .map_err(crate::assistant::llm_error)?;
    drop(model);
    // Milliseconds per token is seconds per thousand tokens.
    let s_per_1k_prompt_tokens = stats.prompt_ms as f64 / f64::from(stats.prompt_tokens.max(1));
    let s_per_generated_token = stats.ms as f64 / 1000.0 / f64::from(stats.tokens.max(1));
    if let Some(e) = stopped() {
        return Err(e);
    }

    // Without the speech files (a case with no voice notes never downloads them) the
    // listening speed keeps its default; the AI helper's speed is what matters most.
    let (speech_load_s, s_per_audio_minute) = if engines.speech(core).present {
        progress("Timing how fast the app listens to voice notes", 2, STEPS);
        let t = Instant::now();
        let speech = engines.load_speech(core)?;
        let speech_load_s = t.elapsed().as_secs_f64();
        let t = Instant::now();
        let mut audio_ms = 0u64;
        for _ in 0..CLIP_RUNS {
            let input = transcribe::AudioInput::Bytes {
                data: CLIP.to_vec(),
                extension: Some("opus".into()),
            };
            match speech.transcribe(&input, cancel) {
                Ok(tr) => audio_ms += tr.duration_ms,
                Err(transcribe::TranscribeError::Cancelled) => {
                    return Err(ApiError::cancelled("Stopped."));
                }
                Err(e) => {
                    return Err(ApiError::internal(format!(
                        "The speed check could not listen to its test recording ({e})."
                    )));
                }
            }
        }
        drop(speech);
        let s_per_audio_minute = t.elapsed().as_secs_f64() / (audio_ms.max(1) as f64 / 60_000.0);
        if let Some(e) = stopped() {
            return Err(e);
        }
        (speech_load_s, s_per_audio_minute)
    } else {
        (
            DEFAULT_SPEED.speech_load_s,
            DEFAULT_SPEED.s_per_audio_minute,
        )
    };

    progress("Timing how fast the app reads a page picture", 3, STEPS);
    let s_per_document_page = if engines.ocr_name().is_some() {
        let t = Instant::now();
        match engines.read_picture(PAGE, "image", None, cancel) {
            Ok(_) => t.elapsed().as_secs_f64(),
            Err(_) => DEFAULT_SPEED.s_per_document_page,
        }
    } else {
        DEFAULT_SPEED.s_per_document_page
    };
    progress("Done", STEPS, STEPS);

    Ok(SpeedProfile {
        source: SpeedSource::SpeedTest,
        measured_utc: Some(Utc::now()),
        s_per_1k_prompt_tokens,
        s_per_generated_token,
        s_per_audio_minute,
        s_per_document_page,
        assistant_load_s,
        speech_load_s,
        // Measured on the speed check's clip by the overnight stage once the speaker files are
        // here; until then the CI figure.
        s_per_separate_minute: DEFAULT_SPEED.s_per_separate_minute,
        threads: std::thread::available_parallelism()
            .map(|n| u32::try_from(n.get()).unwrap_or(u32::MAX))
            .unwrap_or(1),
    })
}

impl Core {
    /// Stores a measured speed profile (numbers only).
    pub(crate) fn store_speed(&self, profile: &SpeedProfile) {
        let mut config = lock(&self.config);
        config.overnight.speed = Some(profile.clone());
        let _ = self.save_config(&config);
    }

    /// `speed_test_run()`: events `speed-test-progress` and `speed-test-done`.
    pub fn speed_test_run(self: &Arc<Self>) -> ApiResult<JobStarted> {
        self.check_not_busy(JobKind::SpeedTest)?;
        let engines = self.overnight.engines();
        let pick = engines
            .assistant(self)
            .map_err(|reason| ApiError::new(ErrorCode::Unsupported, reason))?;
        if !pick.present {
            return Err(missing());
        }
        let generation = self.generation();
        self.start_job(JobKind::SpeedTest, move |core, ctx| {
            let mut progress = |activity: &str, done: u32, total: u32| {
                core.emit(
                    "speed-test-progress",
                    &SpeedTestProgress {
                        job: ctx.id.clone(),
                        activity: activity.to_string(),
                        done,
                        total,
                    },
                );
            };
            let result = measure(
                core,
                engines.as_ref(),
                &pick,
                generation,
                &ctx.cancel,
                &mut progress,
            );
            let (profile, error) = match result {
                Ok(p) => {
                    core.store_speed(&p);
                    (Some(p), None)
                }
                Err(e) => (None, Some(e)),
            };
            core.emit(
                "speed-test-done",
                &SpeedTestDone {
                    job: ctx.id.clone(),
                    profile,
                    error,
                },
            );
        })
    }
}
