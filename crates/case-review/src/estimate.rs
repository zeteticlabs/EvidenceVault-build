//! How long a run takes on HER computer (docs/OVERNIGHT.md sections 2.5 and 8). Never a best
//! case. `.github/scripts/bench.py` uses the same formula for the typical case.
//!
//! ```text
//! documents = document_pages_to_read * s_per_document_page
//! voice     = speech_load_s + (voice_minutes + recording_minutes) * s_per_audio_minute
//!             + separate_minutes * s_per_separate_minute                      (0 when nothing to listen to)
//! questions = 1.15 * s_per_1k_prompt_tokens + n * (2.05 * s_per_1k_prompt_tokens + 350 * s_per_generated_token)
//! months    = 0.65 * s_per_1k_prompt_tokens + batches * (2.05 * s_per_1k_prompt_tokens + 180 * s_per_generated_token)
//! load      = assistant_load_s                                               (0 when stages 4-5 skip)
//! base      = documents + voice + questions + months + load
//! sustain   = 1.25 when the speeds come from her own speed check, else 1.0
//! range     = [base * sustain * 1.1, base * sustain * 1.5], rounded outward to 15 min (5 min under 1 h)
//! ```
//!
//! The shared instructions (Ask's 1,150-token system prompt for the questions, the month
//! prompt's 650 tokens for the read-through) are read once per stage: the worker keeps them
//! cached (`keep_prefix`).

use serde::{Deserialize, Serialize};

use crate::types::{DurationRange, OvernightCounts, SpeedProfile, SpeedSource};

/// Per-unit defaults until her own speed test: the CI benchmark on a 4-thread runner (run
/// 47138566894, section 8) times 1.5 for a 15 W laptop chip. `threads` is the thread count
/// the numbers stand for.
pub const DEFAULT_SPEED: SpeedProfile = SpeedProfile {
    source: SpeedSource::Defaults,
    measured_utc: None,
    s_per_1k_prompt_tokens: 81.5,
    s_per_generated_token: 0.228,
    s_per_audio_minute: 11.25,
    s_per_document_page: 4.5,
    assistant_load_s: 3.9,
    speech_load_s: 3.45,
    threads: 4,
    // CI two-voice run 47197304162: 6.61 s per audio minute on 4 threads, times 1.5.
    s_per_separate_minute: 9.915,
};

/// The speed check takes about two minutes, while a thin laptop's processor still runs at its
/// short boost. Over hours it settles at its sustained power limit (15 W on her 4-core 15 W laptop CPU), so
/// speeds from the speed check are stretched by this much before the range is made.
pub const SUSTAINED_LOAD: f64 = 1.25;

/// Thousands of tokens of Ask's system prompt (read once for the 8 questions).
pub const QUESTION_INSTRUCTIONS_K: f64 = 1.15;
/// Thousands of tokens read per question (2,000 of evidence + 50).
pub const QUESTION_READ_K: f64 = 2.05;
/// Tokens written per question, on average.
pub const QUESTION_WRITE: f64 = 350.0;
/// Thousands of tokens of the month instructions (read once for the read-through).
pub const MONTH_INSTRUCTIONS_K: f64 = 0.65;
/// Thousands of tokens read per batch (2,000 of messages + 50).
pub const MONTH_READ_K: f64 = 2.05;
/// Tokens written per batch, on average (capped at 260): measured 130 to 220 on the fictional
/// end-to-end case with the FLAG-first prompt, so 180 (never a best case).
pub const MONTH_WRITE: f64 = 180.0;

/// Work still to do, in the estimate's units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkLeft {
    pub document_pages: f64,
    /// Voice notes and recordings to transcribe.
    pub voice_minutes: f64,
    /// Recordings whose voices are to be told apart.
    pub separate_minutes: f64,
    /// The speech model still has to be loaded.
    pub speech_load: bool,
    pub questions: f64,
    /// Ask's instructions still have to be read (first question of the stage).
    pub question_instructions: bool,
    pub batches: f64,
    /// The month instructions still have to be read (first batch of the stage).
    pub month_instructions: bool,
    /// The assistant model still has to be loaded.
    pub assistant_load: bool,
}

impl WorkLeft {
    /// All of a run's work, from its counts.
    pub fn all(c: &OvernightCounts) -> WorkLeft {
        WorkLeft {
            document_pages: c.document_pages_to_read as f64,
            voice_minutes: (c.voice_minutes + c.recording_minutes) as f64,
            separate_minutes: c.separate_minutes as f64,
            speech_load: c.voice_minutes + c.recording_minutes + c.separate_minutes > 0,
            questions: c.questions as f64,
            question_instructions: c.questions > 0,
            batches: c.batches as f64,
            month_instructions: c.batches > 0,
            assistant_load: c.questions > 0 || c.batches > 0,
        }
    }
}

/// Seconds of work for `w` at speeds `s` (the `base` of the formula).
pub fn work_seconds(w: &WorkLeft, s: &SpeedProfile) -> f64 {
    let p1k = s.s_per_1k_prompt_tokens;
    let per_token = s.s_per_generated_token;
    let documents = w.document_pages * s.s_per_document_page;
    let voice = if w.voice_minutes > 0.0 || w.separate_minutes > 0.0 {
        w.voice_minutes * s.s_per_audio_minute
            + w.separate_minutes * s.s_per_separate_minute
            + if w.speech_load { s.speech_load_s } else { 0.0 }
    } else {
        0.0
    };
    let questions = if w.questions > 0.0 {
        let first = if w.question_instructions {
            QUESTION_INSTRUCTIONS_K * p1k
        } else {
            0.0
        };
        first + w.questions * (QUESTION_READ_K * p1k + QUESTION_WRITE * per_token)
    } else {
        0.0
    };
    let months = if w.batches > 0.0 {
        let first = if w.month_instructions {
            MONTH_INSTRUCTIONS_K * p1k
        } else {
            0.0
        };
        first + w.batches * (MONTH_READ_K * p1k + MONTH_WRITE * per_token)
    } else {
        0.0
    };
    let load = if w.assistant_load {
        s.assistant_load_s
    } else {
        0.0
    };
    documents + voice + questions + months + load
}

/// The `base` seconds of a whole run.
pub fn estimate_seconds(c: &OvernightCounts, s: &SpeedProfile) -> f64 {
    work_seconds(&WorkLeft::all(c), s)
}

/// The before card's range: `[base * 1.1, base * 1.5]` (base stretched by
/// [`SUSTAINED_LOAD`] when it comes from her speed check), rounded outward.
pub fn estimate(c: &OvernightCounts, s: &SpeedProfile) -> DurationRange {
    let sustain = if s.source == SpeedSource::SpeedTest {
        SUSTAINED_LOAD
    } else {
        1.0
    };
    let base = estimate_seconds(c, s) * sustain;
    round_range(base * 1.1, base * 1.5)
}

/// Rounds `low` down and `high` up to the next 15 minutes (5 minutes under an hour).
pub fn round_range(low: f64, high: f64) -> DurationRange {
    let step = |v: f64| if v >= 3600.0 { 900.0 } else { 300.0 };
    let low = (low / step(low)).floor() * step(low);
    let high = (high / step(high)).ceil() * step(high);
    DurationRange {
        low_s: low.max(0.0),
        high_s: high.max(low).max(0.0),
    }
}

/// Time left while running: `[work * 1.0, work * 1.3]`, never under one minute.
pub fn time_left(work_s: f64) -> DurationRange {
    DurationRange {
        low_s: work_s.max(60.0),
        high_s: (work_s * 1.3).max(60.0),
    }
}

/// True when the range is over the one-night limit (9 hours): the before card then says so.
pub fn longer_than_a_night(r: &DurationRange) -> bool {
    r.high_s > 9.0 * 3600.0
}
