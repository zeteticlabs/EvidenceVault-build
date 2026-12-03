//! The morning review (docs/OVERNIGHT.md section 5), put together by code from rows that were
//! already checked. No model: every sentence here is made from counts, and everything the AI
//! wrote passed `verify()` / [`crate::check_batch`] before it was saved.

use chrono::{DateTime, NaiveDate, Utc};

use crate::categories::categories;
use crate::types::{
    CandidateState, LookFirst, MorningReview, PatternCandidate, ReviewAnswer, ReviewCheck,
    ReviewMonth, ReviewNote, ReviewPatterns, ReviewRecordings, ReviewSection, ReviewSummary,
    ReviewVoiceNotes,
};

/// Shown at the top of the review in small print.
pub const AI_NOTICE: &str = "Written by the AI helper on this computer and checked line by line \
     against your records. It can still be wrong. It is not legal advice.";

/// One month of the case, read or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthInput {
    /// `YYYY-MM`.
    pub month: String,
    pub messages: u64,
    pub voice_notes: u64,
    pub notes: Vec<ReviewNote>,
    pub safety: bool,
    /// Every batch of the month was read (or copied) in this run.
    pub read: bool,
}

/// Everything the review is made from.
#[derive(Clone, Debug, PartialEq)]
pub struct AssembleInput {
    pub run_id: String,
    pub finished_utc: DateTime<Utc>,
    pub model_name: String,
    pub speech_model_name: Option<String>,
    pub answers: Vec<ReviewAnswer>,
    /// Every month of the case, oldest first.
    pub months: Vec<MonthInput>,
    /// Every candidate with its state.
    pub candidates: Vec<PatternCandidate>,
    pub voice_notes: ReviewVoiceNotes,
    pub recordings: ReviewRecordings,
    pub checks: Vec<ReviewCheck>,
    /// Lines the app could not check (dropped NOTE / FLAG lines and removed answer lines).
    pub left_out: u64,
    /// The run stopped before every month was read.
    pub stopped_early: bool,
    /// A danger cue is somewhere in the case's own words (messages and transcripts), found by
    /// code over every message, whatever the AI managed to read: the safety block then shows
    /// even when a month could not be read.
    pub case_safety: bool,
    /// The danger cue is only in recorded conversations (not in any message or voice note):
    /// the pointer then goes to the recordings, not to Patterns.
    pub safety_only_in_recordings: bool,
}

/// "March 2024" for "2024-03".
pub fn month_label(month: &str) -> String {
    NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
        .map(|d| d.format("%B %Y").to_string())
        .unwrap_or_else(|_| month.to_string())
}

/// 9812 -> "9,812".
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{} {}", count(n), if n == 1 { one } else { many })
}

/// Puts the review together.
pub fn assemble(input: AssembleInput) -> MorningReview {
    let read: Vec<&MonthInput> = input.months.iter().filter(|m| m.read).collect();
    let months: Vec<ReviewMonth> = read
        .iter()
        .map(|m| ReviewMonth {
            month: m.month.clone(),
            label: month_label(&m.month),
            messages: m.messages,
            voice_notes: m.voice_notes,
            notes: m.notes.clone(),
            candidates: input
                .candidates
                .iter()
                .filter(|c| c.month == m.month && c.state != CandidateState::NotRelevant)
                .count() as u64,
            safety: m.safety,
        })
        .collect();

    // Pending first (oldest first), then Kept, then NotRelevant.
    let mut candidates = input.candidates.clone();
    let rank = |s: CandidateState| match s {
        CandidateState::Pending => 0,
        CandidateState::Kept => 1,
        CandidateState::NotRelevant => 2,
    };
    candidates.sort_by(|a, b| {
        rank(a.state)
            .cmp(&rank(b.state))
            .then(a.sent_utc.cmp(&b.sent_utc))
            .then(a.category.cmp(&b.category))
    });
    let n_state = |s: CandidateState| candidates.iter().filter(|c| c.state == s).count() as u64;
    let patterns = ReviewPatterns {
        categories: categories(),
        pending: n_state(CandidateState::Pending),
        kept: n_state(CandidateState::Kept),
        not_relevant: n_state(CandidateState::NotRelevant),
        candidates,
    };

    let safety = input.case_safety
        || input.answers.iter().any(|a| a.safety)
        || months.iter().any(|m| m.safety);

    // Headline.
    let messages_read: u64 = months.iter().map(|m| m.messages).sum();
    let mut parts = Vec::new();
    if !months.is_empty() {
        parts.push(format!(
            "read {} from {}",
            plural(messages_read, "message", "messages"),
            plural(months.len() as u64, "month", "months")
        ));
    }
    if input.voice_notes.transcribed > 0 {
        parts.push(format!(
            "listened to {}",
            plural(input.voice_notes.transcribed, "voice note", "voice notes")
        ));
    }
    if input.recordings.listened > 0 {
        parts.push(format!(
            "listened to {}",
            plural(input.recordings.listened, "recording", "recordings")
        ));
    }
    if !input.answers.is_empty() {
        parts.push(format!(
            "answered {}",
            plural(input.answers.len() as u64, "question", "questions")
        ));
    }
    let headline = match parts.len() {
        0 => "Overnight the app looked through your case.".to_string(),
        1 => format!("Overnight the app {}.", parts[0]),
        _ => {
            let last = parts.pop().unwrap_or_default();
            format!("Overnight the app {} and {last}.", parts.join(", "))
        }
    };

    let mut found = Vec::new();
    if patterns.pending > 0 {
        found.push(format!(
            "{} worth a look in Patterns.",
            plural(patterns.pending, "message is", "messages are")
        ));
    }
    let noted = months.iter().filter(|m| !m.notes.is_empty()).count() as u64;
    if noted > 0 {
        found.push(format!(
            "Notes on what happened in {}.",
            plural(noted, "month", "months")
        ));
    }
    if input.voice_notes.transcribed > 0 {
        found.push(format!(
            "{} turned into text ({}).",
            plural(input.voice_notes.transcribed, "voice note", "voice notes"),
            plural(input.voice_notes.minutes.max(1), "minute", "minutes")
        ));
    }
    if input.recordings.listened > 0 {
        found.push(format!(
            "{} turned into text, with the voices told apart.",
            plural(input.recordings.listened, "recording", "recordings")
        ));
    }
    if !input.answers.is_empty() {
        found.push(format!(
            "{} answered, with sources.",
            plural(input.answers.len() as u64, "question", "questions")
        ));
    }
    found.truncate(4);

    let mut look_first = Vec::new();
    if safety {
        look_first.push(LookFirst {
            label: "Some of your records mention harm or danger. Help is listed at the top.".into(),
            section: if input.safety_only_in_recordings {
                ReviewSection::Recordings
            } else {
                ReviewSection::Patterns
            },
        });
    }
    // Naming the voices is what lets Patterns use a recording: ahead of everything but safety.
    if !input.recordings.awaiting_names.is_empty() {
        look_first.push(LookFirst {
            label: format!(
                "Who is speaking? {}",
                plural(
                    input.recordings.awaiting_names.len() as u64,
                    "recording needs you",
                    "recordings need you"
                )
            ),
            section: ReviewSection::Recordings,
        });
    }
    if patterns.pending > 0 {
        look_first.push(LookFirst {
            label: format!(
                "{} worth a look in Patterns",
                plural(patterns.pending, "message is", "messages are")
            ),
            section: ReviewSection::Patterns,
        });
    }
    if !input.checks.is_empty() {
        look_first.push(LookFirst {
            label: plural(
                input.checks.len() as u64,
                "thing to check",
                "things to check",
            ),
            section: ReviewSection::Checks,
        });
    }
    if !input.answers.is_empty() {
        look_first.push(LookFirst {
            label: format!(
                "Answers to your {}",
                plural(input.answers.len() as u64, "question", "questions")
            ),
            section: ReviewSection::Answers,
        });
    }
    look_first.truncate(3);

    let partial = if input.stopped_early && !months.is_empty() {
        let newest = months.last().map(|m| m.label.clone()).unwrap_or_default();
        let oldest = months.first().map(|m| m.label.clone()).unwrap_or_default();
        Some(if newest == oldest {
            format!("Read so far: {newest}. Press Continue tonight to read the older months.")
        } else {
            format!(
                "Read so far: {newest} back to {oldest}. Press Continue tonight to read the \
                 older months."
            )
        })
    } else if input.stopped_early {
        Some("The months were not read yet. Press Continue tonight to read them.".to_string())
    } else {
        None
    };

    MorningReview {
        run_id: input.run_id,
        finished_utc: input.finished_utc,
        model_name: input.model_name,
        speech_model_name: input.speech_model_name,
        safety,
        safety_block: case_assistant::SAFETY_BLOCK.to_string(),
        summary: ReviewSummary {
            headline,
            found,
            look_first,
        },
        answers: input.answers,
        months,
        patterns,
        voice_notes: input.voice_notes,
        recordings: input.recordings,
        checks: input.checks,
        ai_notice: AI_NOTICE.to_string(),
        left_out_note: (input.left_out > 0).then(|| {
            format!(
                "Lines the app could not check were left out: {}.",
                count(input.left_out)
            )
        }),
        partial,
    }
}
