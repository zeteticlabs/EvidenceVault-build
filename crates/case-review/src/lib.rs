//! Pure logic for the overnight case review (docs/OVERNIGHT.md). Nothing here runs a model,
//! touches the network or opens the vault; the desktop app feeds it the case and the model's
//! output and stores what it returns.
//!
//! - [`categories`]: the nine Patterns categories (our own plain wording) and their tags.
//! - [`prompt`]: the month prompt, the words the AI may never use about a person, and the
//!   fixed fictional speed-test prompt.
//! - [`batch`]: the month-by-month batches (newest month first), their item lines and
//!   fingerprints.
//! - [`check`]: [`check_batch`] keeps only NOTE lines whose labels exist and FLAG lines whose
//!   quote, sender and date match the cited message word for word.
//! - [`metrics`]: code-computed counts per person and month (bursts, late night, reply
//!   pressure, kept and candidate flags). No AI.
//! - [`estimate`]: the time a run takes on HER computer, from per-unit speeds.
//! - [`assemble`]: the morning review, made by code from the checked rows.
//! - [`docx`]: the "Save a copy" Word file.
//! - [`types`]: the shapes the UI reads (`ipc-types.ts`).

pub mod assemble;
pub mod batch;
pub mod categories;
pub mod check;
pub mod docx;
pub mod estimate;
pub mod metrics;
pub mod prompt;
pub mod types;

pub use assemble::{AI_NOTICE, AssembleInput, MonthInput, assemble, count, month_label};
pub use batch::{
    Batch, BatchItem, CaseText, DocItem, ItemKind, MonthPlan, RecordingText, RecordingTurnText,
    batch_count, clock, plan_months, render_items,
};
pub use categories::{
    OWN_KEEP_TAG, PATTERN_CATEGORIES, PATTERN_TAGS, PatternCategoryInfo, categories,
};
pub use check::{BatchResult, CheckedFlag, check_batch, source_for};
pub use estimate::{
    DEFAULT_SPEED, WorkLeft, estimate, estimate_seconds, longer_than_a_night, round_range,
    time_left, work_seconds,
};
pub use metrics::{CandidateFact, metrics};
pub use prompt::{LABEL_WORDS, MONTH_PROMPT, SPEED_PROMPT, month_system_prompt, speed_prompt};
pub use types::*;

#[cfg(test)]
mod tests;
