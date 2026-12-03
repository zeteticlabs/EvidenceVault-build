//! The review's IPC shapes (docs/OVERNIGHT.md sections 4 and 5), field for field as
//! `apps/desktop/ui/src/ipc-types.ts`: snake_case fields, unit-variant enums with default serde,
//! `Option<T>` = `T | null`, times as RFC 3339. The desktop app re-exports them from `types.rs`.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

// ------------------------------------------------------------------ patterns

/// The nine Patterns categories (section 4.1), in table order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PatternCategoryId {
    Threats,
    Insults,
    Controlling,
    Monitoring,
    ChildrenKeptAway,
    ThroughTheChildren,
    DenyingTheRecord,
    BlameShifting,
    AffectionAfterConflict,
}

impl PatternCategoryId {
    /// Every category, in table order.
    pub const ALL: [PatternCategoryId; 9] = [
        PatternCategoryId::Threats,
        PatternCategoryId::Insults,
        PatternCategoryId::Controlling,
        PatternCategoryId::Monitoring,
        PatternCategoryId::ChildrenKeptAway,
        PatternCategoryId::ThroughTheChildren,
        PatternCategoryId::DenyingTheRecord,
        PatternCategoryId::BlameShifting,
        PatternCategoryId::AffectionAfterConflict,
    ];

    /// The id as written in the prompt, the vault and the UI.
    pub fn as_str(self) -> &'static str {
        match self {
            PatternCategoryId::Threats => "Threats",
            PatternCategoryId::Insults => "Insults",
            PatternCategoryId::Controlling => "Controlling",
            PatternCategoryId::Monitoring => "Monitoring",
            PatternCategoryId::ChildrenKeptAway => "ChildrenKeptAway",
            PatternCategoryId::ThroughTheChildren => "ThroughTheChildren",
            PatternCategoryId::DenyingTheRecord => "DenyingTheRecord",
            PatternCategoryId::BlameShifting => "BlameShifting",
            PatternCategoryId::AffectionAfterConflict => "AffectionAfterConflict",
        }
    }

    /// Parses an id, ignoring case, spaces, hyphens and underscores ("Children kept away").
    pub fn parse(s: &str) -> Option<PatternCategoryId> {
        let squash = |t: &str| {
            t.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let want = squash(s);
        Self::ALL.into_iter().find(|c| squash(c.as_str()) == want)
    }

    /// A map with every category set to 0.
    pub fn zero_counts() -> BTreeMap<PatternCategoryId, u64> {
        Self::ALL.into_iter().map(|c| (c, 0)).collect()
    }
}

/// A category as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternCategory {
    pub id: PatternCategoryId,
    pub name: String,
    pub description: String,
    pub tag: String,
}

/// Where a candidate stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CandidateState {
    Pending,
    Kept,
    NotRelevant,
}

/// What she pressed on a candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PatternDecision {
    Keep,
    NotRelevant,
    Undo,
}

/// A checked candidate ("Worth a look").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternCandidate {
    /// `${message_guid}|${category}`: stable across runs.
    pub id: String,
    pub category: PatternCategoryId,
    pub message_guid: String,
    /// Word for word from the message (checked).
    pub quote: String,
    pub sent_utc: DateTime<Utc>,
    /// `YYYY-MM` in the case time zone.
    pub month: String,
    /// Display name of the sender, "You" for her.
    pub sender_name: String,
    pub from_me: bool,
    pub chat_name: Option<String>,
    pub state: CandidateState,
    pub decided_utc: Option<DateTime<Utc>>,
    /// The quote was found in a voice note's machine transcript, not in typed words: words
    /// the app heard, which may be misheard. The review shows the transcript notice with it.
    #[serde(default)]
    pub from_transcript: bool,
}

/// `patterns_metrics(query)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternMetricsQuery {
    pub late_start_hour: u8,
    pub late_end_hour: u8,
    pub burst_min_messages: u32,
    pub burst_window_minutes: u32,
    pub pressure_min_run: u32,
}

impl Default for PatternMetricsQuery {
    fn default() -> Self {
        PatternMetricsQuery {
            late_start_hour: 23,
            late_end_hour: 5,
            burst_min_messages: 5,
            burst_window_minutes: 10,
            pressure_min_run: 3,
        }
    }
}

/// One person in the counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonRef {
    /// "me" for her, else the handle key.
    pub key: String,
    pub name: String,
    pub is_me: bool,
}

/// One person's counts in one month (or `all`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonMonth {
    pub person: String,
    /// `YYYY-MM`, or `all` in totals.
    pub month: String,
    pub messages: u64,
    pub bursts: u64,
    pub late_night: u64,
    pub pressure_runs: u64,
    pub longest_run: u64,
    pub kept: BTreeMap<PatternCategoryId, u64>,
    pub candidates: BTreeMap<PatternCategoryId, u64>,
}

/// `patterns_metrics` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatternMetrics {
    pub query: PatternMetricsQuery,
    pub timezone: String,
    /// Her first, then the other people by message count (at most 4).
    pub people: Vec<PersonRef>,
    /// Every month from the first to the last message, oldest first, gaps included.
    pub months: Vec<String>,
    pub rows: Vec<PersonMonth>,
    pub totals: Vec<PersonMonth>,
}

// ------------------------------------------------------------------ morning review

/// What one `[S#]` label points at (same shape as Ask's `AnswerSource`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerSource {
    pub label: String,
    pub item_id: String,
    /// "message" or "document".
    pub kind: String,
    pub when_utc: Option<DateTime<Utc>>,
    pub who: String,
    pub excerpt: String,
}

/// The five folding sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewSection {
    Answers,
    Months,
    Patterns,
    VoiceNotes,
    /// Recorded conversations ("Who is speaking?" cards first).
    Recordings,
    Checks,
}

/// A "look at this first" button.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookFirst {
    pub label: String,
    pub section: ReviewSection,
}

/// The summary at the top.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSummary {
    pub headline: String,
    /// At most 4.
    pub found: Vec<String>,
    /// At most 3: safety, patterns pending, things to check, answers.
    pub look_first: Vec<LookFirst>,
}

/// A checked answer to one starter question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewAnswer {
    pub starter_id: String,
    pub label: String,
    pub question: String,
    pub text: String,
    pub sources: Vec<AnswerSource>,
    pub items_considered: u64,
    pub safety: bool,
}

/// One checked sentence about a month.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewNote {
    pub text: String,
    pub sources: Vec<AnswerSource>,
}

/// One month in "Month by month".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewMonth {
    pub month: String,
    pub label: String,
    pub messages: u64,
    pub voice_notes: u64,
    pub notes: Vec<ReviewNote>,
    /// Pending + Kept for this month.
    pub candidates: u64,
    pub safety: bool,
}

/// "Patterns in the messages".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPatterns {
    pub categories: Vec<PatternCategory>,
    /// Pending first (oldest first), then Kept, then NotRelevant.
    pub candidates: Vec<PatternCandidate>,
    pub pending: u64,
    pub kept: u64,
    pub not_relevant: u64,
}

/// One transcribed voice note.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceNoteItem {
    pub message_guid: String,
    pub attachment_sha256: String,
    pub sent_utc: DateTime<Utc>,
    pub sender_name: String,
    pub from_me: bool,
    pub duration_ms: u64,
    /// First 200 characters of the transcript.
    pub excerpt: String,
    pub incomplete: bool,
}

/// "Voice notes listened to".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewVoiceNotes {
    pub transcribed: u64,
    pub minutes: u64,
    /// Newest first.
    pub items: Vec<VoiceNoteItem>,
    pub notice: String,
}

/// A recording named in the morning review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingRef {
    pub id: String,
    pub title: String,
    pub shown_utc: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
}

/// The "Recorded conversations" section of the morning review.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRecordings {
    /// Recordings with a transcript.
    pub listened: u64,
    /// Listened to, with a voice she has not answered "Who is speaking?" for (cards first).
    pub awaiting_names: Vec<RecordingRef>,
    /// Could not be listened to in this run.
    pub failed: Vec<RecordingRef>,
    /// No recorded time: left out of the months.
    #[serde(default)]
    pub no_date: Vec<RecordingRef>,
}

/// What a "Things to check" item is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckKind {
    VoiceNoteUnreadable,
    DocumentUnreadable,
    AnswerNotChecked,
    MonthNotRead,
    StageSkipped,
    LinesLeftOut,
}

/// One "Things to check" item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewCheck {
    pub kind: CheckKind,
    pub label: String,
    pub detail: Option<String>,
    pub message_guid: Option<String>,
    pub document_id: Option<String>,
}

/// The morning review (screen `review`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorningReview {
    pub run_id: String,
    pub finished_utc: DateTime<Utc>,
    pub model_name: String,
    pub speech_model_name: Option<String>,
    pub safety: bool,
    pub safety_block: String,
    pub summary: ReviewSummary,
    pub answers: Vec<ReviewAnswer>,
    /// Oldest first.
    pub months: Vec<ReviewMonth>,
    pub patterns: ReviewPatterns,
    pub voice_notes: ReviewVoiceNotes,
    /// Reviews saved before recordings read as empty.
    #[serde(default)]
    pub recordings: ReviewRecordings,
    pub checks: Vec<ReviewCheck>,
    pub ai_notice: String,
    pub left_out_note: Option<String>,
    pub partial: Option<String>,
}

// ------------------------------------------------------------------ estimate

/// A time range for HER computer, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DurationRange {
    pub low_s: f64,
    pub high_s: f64,
}

/// Where the per-unit speeds came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeedSource {
    SpeedTest,
    Defaults,
}

/// Per-unit timings on her computer (section 2.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeedProfile {
    pub source: SpeedSource,
    pub measured_utc: Option<DateTime<Utc>>,
    pub s_per_1k_prompt_tokens: f64,
    pub s_per_generated_token: f64,
    pub s_per_audio_minute: f64,
    pub s_per_document_page: f64,
    pub assistant_load_s: f64,
    pub speech_load_s: f64,
    pub threads: u32,
    /// Telling the voices apart, per minute of recording (profiles saved before recordings
    /// read the default).
    #[serde(default = "default_s_per_separate_minute")]
    pub s_per_separate_minute: f64,
}

fn default_s_per_separate_minute() -> f64 {
    crate::estimate::DEFAULT_SPEED.s_per_separate_minute
}

/// What a run has to do (section 6.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OvernightCounts {
    pub messages: u64,
    pub months: u64,
    pub batches: u64,
    /// All audio attachments.
    pub voice_notes: u64,
    pub voice_notes_to_transcribe: u64,
    /// Of those to transcribe, rounded up.
    pub voice_minutes: u64,
    pub documents_to_read: u64,
    pub document_pages_to_read: u64,
    /// 8, or 0 when the AI helper is unavailable.
    pub questions: u64,
    /// All recordings in the case.
    #[serde(default)]
    pub recordings: u64,
    /// Recordings to listen to (no transcript, or voices still to tell apart).
    #[serde(default)]
    pub recordings_to_listen: u64,
    /// Minutes of recordings to transcribe, rounded up.
    #[serde(default)]
    pub recording_minutes: u64,
    /// Minutes of recordings whose voices are to be told apart, rounded up (equals
    /// `recording_minutes` when the speaker files are present).
    #[serde(default)]
    pub separate_minutes: u64,
    /// Of the recordings to listen to, those that already hold her "Who is speaking?"
    /// choices (listening again clears them; the before state says so).
    #[serde(default)]
    pub recordings_relisten_named: u64,
}
