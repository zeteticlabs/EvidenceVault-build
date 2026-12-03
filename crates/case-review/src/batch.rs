//! The month-by-month batches of the overnight read-through (docs/OVERNIGHT.md section 2.2).
//!
//! Built by code: each month's messages in time order in the case's time zone, voice-note
//! transcripts as their own lines "(voice note transcript)", dated documents as `document:`
//! lines, minus messages with no words (empty, emoji only, stickers). Lines are compact and
//! grouped by day, and a month is split at about 2,000 tokens (`ceil(chars / 3) + 4` per line;
//! Gemma counts digits one by one). Months come NEWEST FIRST, so a run that has to stop has
//! read the most recent months, which matter most.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vault_core::ReviewMessage;

/// Tokens of messages per batch.
pub const BATCH_TOKENS: u64 = 2_000;
/// Longest item text sent, in characters (a longer message is cut with "…").
pub const MAX_ITEM_CHARS: usize = 1_200;
/// Longest document text sent in a month batch, in characters.
pub const MAX_DOCUMENT_CHARS: usize = 400;

/// What a batch line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Message,
    VoiceNote,
    /// A run of one voice's turns in a recorded conversation (item id: its turn id).
    Recording,
    Document,
}

/// A dated document for the month pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocItem {
    pub id: String,
    pub title: String,
    pub date_utc: Option<DateTime<Utc>>,
    /// Its text, or the text read from its picture (then `from_picture`).
    pub text: String,
    pub from_picture: bool,
}

/// A recorded conversation for the month pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingText {
    pub id: String,
    /// Her time when she set one, else as read. Recordings without one are left out of
    /// months (the review lists them as "no date").
    pub shown_utc: Option<DateTime<Utc>>,
    pub title: String,
    /// `content_sha256` of the current separation (part of the month fingerprint).
    pub separation_sha256: Option<String>,
    /// Joined turns, in order.
    pub turns: Vec<RecordingTurnText>,
}

/// One joined turn of a recording.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingTurnText {
    /// 0 = voices not separated.
    pub voice: u32,
    /// The confirmed name: "You", the person's name, or "Someone else: ..."; `None` when
    /// she has not named the voice.
    pub who: Option<String>,
    /// True when she named the voice as herself or a person in the case: the only turns a
    /// FLAG may cite.
    pub may_flag: bool,
    pub offset_ms: u64,
    /// End of the turn's last word (with `offset_ms`, the turn id).
    pub end_ms: u64,
    pub text: String,
}

impl RecordingTurnText {
    /// How the turn's speaker is written on its line.
    pub fn speaker(&self) -> String {
        match &self.who {
            Some(w) => w.clone(),
            None if self.voice == 0 => "Voice (not separated)".into(),
            None => format!("Voice {} (not confirmed)", self.voice),
        }
    }
}

/// Everything the batches are made from.
#[derive(Clone, Copy, Debug)]
pub struct CaseText<'a> {
    pub messages: &'a [ReviewMessage],
    /// Handle key -> display name.
    pub names: &'a HashMap<String, String>,
    pub documents: &'a [DocItem],
    pub recordings: &'a [RecordingText],
    pub tz: Tz,
}

/// `12:04` or `1:02:03` from milliseconds.
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// One line of a batch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchItem {
    /// `S1`, `S2`, ... (restarting in every batch).
    pub label: String,
    /// Message GUID or document id.
    pub item_id: String,
    pub kind: ItemKind,
    pub from_me: bool,
    /// Full sender name ("You" for her), or the document's title.
    pub who: String,
    /// What the line shows as the sender: first name or "You".
    pub short: String,
    pub when_utc: Option<DateTime<Utc>>,
    /// The local date the line sits under.
    pub date: Option<NaiveDate>,
    /// The text exactly as sent (one line, square brackets turned into round ones).
    pub text: String,
    /// The whole line as sent.
    pub line: String,
}

/// One model call's worth of a month.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    /// `YYYY-MM`.
    pub month: String,
    /// 1-based.
    pub batch: u32,
    /// Batches in this month.
    pub of: u32,
    pub items: Vec<BatchItem>,
    /// Estimated tokens of the item lines.
    pub tokens: u64,
}

impl Batch {
    /// The item with this label.
    pub fn get(&self, label: &str) -> Option<&BatchItem> {
        self.items.iter().find(|i| i.label == label)
    }

    /// The unit key in `review_units`: `month:2024-03:2`.
    pub fn unit_key(&self) -> String {
        format!("month:{}:{}", self.month, self.batch)
    }
}

/// One month of the read-through.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthPlan {
    /// `YYYY-MM` in the case time zone.
    pub month: String,
    /// SHA-256 of the month's sorted message GUIDs, transcript ids and document ids: a month
    /// with the same fingerprint as one of the last finished run is copied, not read again.
    pub fingerprint: String,
    pub batches: Vec<Batch>,
    /// Every message of the month (with or without words).
    pub message_count: u64,
    /// Voice-note transcripts read in this month.
    pub voice_notes: u64,
}

/// Estimated tokens of one line: `ceil(chars / 3) + 4`.
pub fn line_tokens(line: &str) -> u64 {
    (line.chars().count() as u64).div_ceil(3) + 4
}

/// True when the text has at least one letter or digit.
pub fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// One line, square brackets made round (so case text never looks like a label), cut at
/// `max` characters.
pub fn clean_text(text: &str, max: usize) -> String {
    let flat: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('[', "(")
        .replace(']', ")");
    if flat.chars().count() > max {
        let mut cut: String = flat.chars().take(max).collect();
        cut.push('…');
        cut
    } else {
        flat
    }
}

/// The first name of a display name (or the whole handle when there is no name).
pub fn first_name(name: &str) -> String {
    name.split_whitespace()
        .next()
        .unwrap_or(name)
        .trim_end_matches(',')
        .to_string()
}

/// `YYYY-MM` of an instant in `tz`.
pub fn month_of(t: DateTime<Utc>, tz: Tz) -> String {
    let local = t.with_timezone(&tz);
    format!("{:04}-{:02}", local.year(), local.month())
}

/// Sender names of a message: (full, short).
fn sender_names(m: &ReviewMessage, names: &HashMap<String, String>) -> (String, String) {
    if m.from_me {
        return ("You".into(), "You".into());
    }
    let key = m.sender.clone().unwrap_or_else(|| "Unknown".into());
    let full = names.get(&key).cloned().unwrap_or(key);
    let short = first_name(&full);
    (full, short)
}

/// A line before labels are given (labels restart per batch).
struct Pending {
    item_id: String,
    kind: ItemKind,
    from_me: bool,
    who: String,
    short: String,
    when_utc: Option<DateTime<Utc>>,
    date: Option<NaiveDate>,
    text: String,
    /// Local `HH:MM` shown on the line.
    hhmm: String,
    /// For a recording: "(recorded conversation, Kitchen talk 12:04)".
    prefix: String,
    sort: (Option<DateTime<Utc>>, usize),
}

impl Pending {
    fn body(&self, label: &str) -> String {
        match self.kind {
            ItemKind::Document => format!("[{label}] document: {}: {}", self.who, self.text),
            ItemKind::Recording => format!(
                "[{label}] {} {} {}: {}",
                self.hhmm, self.prefix, self.who, self.text
            ),
            _ => format!("[{label}] {} {}: {}", self.hhmm, self.short, self.text),
        }
    }
}

/// Sender keys of notices the messaging app wrote itself ("Messages and calls are end-to-end
/// encrypted"): not a person, so they are neither read nor counted.
pub const SYSTEM_SENDERS: [&str; 1] = ["whatsapp:system"];

/// True for a notice the messaging app wrote itself.
pub fn is_system_notice(m: &ReviewMessage) -> bool {
    !m.from_me
        && m.sender
            .as_deref()
            .is_some_and(|s| SYSTEM_SENDERS.contains(&s))
}

/// Builds every month's batches, NEWEST month first.
pub fn plan_months(case: CaseText<'_>) -> Vec<MonthPlan> {
    let tz = case.tz;
    let mut per_month: BTreeMap<String, Vec<Pending>> = BTreeMap::new();
    let mut guids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut transcript_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut voice: BTreeMap<String, u64> = BTreeMap::new();
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();

    for (i, m) in case.messages.iter().enumerate() {
        if is_system_notice(m) {
            continue;
        }
        let month = month_of(m.sent_utc, tz);
        *counts.entry(month.clone()).or_default() += 1;
        guids.entry(month.clone()).or_default().push(m.guid.clone());
        let local = m.sent_utc.with_timezone(&tz);
        let (who, short) = sender_names(m, case.names);
        let mk = |kind: ItemKind, text: String| Pending {
            item_id: m.guid.clone(),
            kind,
            from_me: m.from_me,
            who: who.clone(),
            short: short.clone(),
            when_utc: Some(m.sent_utc),
            date: Some(local.date_naive()),
            text,
            hhmm: local.format("%H:%M").to_string(),
            prefix: String::new(),
            sort: (Some(m.sent_utc), i),
        };
        let lines = per_month.entry(month.clone()).or_default();
        if let Some(text) = m.text.as_deref().filter(|t| has_words(t)) {
            lines.push(mk(ItemKind::Message, clean_text(text, MAX_ITEM_CHARS)));
        }
        for (sha, text) in &m.transcripts {
            transcript_ids
                .entry(month.clone())
                .or_default()
                .push(sha.clone());
            if has_words(text) {
                *voice.entry(month.clone()).or_default() += 1;
                let body = format!(
                    "{} (voice note transcript)",
                    clean_text(text, MAX_ITEM_CHARS)
                );
                lines.push(mk(ItemKind::VoiceNote, body));
            }
        }
    }
    for (i, d) in case.documents.iter().enumerate() {
        let Some(at) = d.date_utc else { continue };
        if !has_words(&d.text) {
            continue;
        }
        let month = month_of(at, tz);
        let mut text = clean_text(&d.text, MAX_DOCUMENT_CHARS);
        if d.from_picture {
            text.push_str(" (text read from the picture)");
        }
        guids
            .entry(month.clone())
            .or_default()
            .push(format!("doc:{}", d.id));
        per_month.entry(month).or_default().push(Pending {
            item_id: d.id.clone(),
            kind: ItemKind::Document,
            from_me: false,
            who: clean_text(&d.title, 120),
            short: clean_text(&d.title, 120),
            when_utc: Some(at),
            date: Some(at.with_timezone(&tz).date_naive()),
            text,
            hhmm: String::new(),
            prefix: String::new(),
            sort: (Some(at), usize::MAX - i),
        });
    }

    for (ri, r) in case.recordings.iter().enumerate() {
        let Some(shown) = r.shown_utc else { continue };
        let title = clean_text(&r.title, 80);
        for (ti, t) in r.turns.iter().enumerate() {
            if !has_words(&t.text) {
                continue;
            }
            let at = shown + chrono::Duration::milliseconds(t.offset_ms as i64);
            let month = month_of(at, tz);
            let local = at.with_timezone(&tz);
            let speaker = clean_text(&t.speaker(), 120);
            let turn_id = format!("{}@{}-{}", r.id, t.offset_ms, t.end_ms);
            // The fingerprint follows the separation and her decisions: a changed name re-reads
            // the month.
            let g = guids.entry(month.clone()).or_default();
            g.push(format!(
                "rec:{turn_id}:{}:{}",
                t.voice,
                t.who.as_deref().unwrap_or("-")
            ));
            if let Some(sha) = &r.separation_sha256 {
                g.push(format!("recsep:{}:{sha}", r.id));
            }
            per_month.entry(month).or_default().push(Pending {
                item_id: turn_id,
                kind: ItemKind::Recording,
                from_me: t.who.as_deref() == Some("You"),
                short: if t.who.is_some() {
                    first_name(&speaker)
                } else {
                    speaker.clone()
                },
                who: speaker,
                when_utc: Some(at),
                date: Some(local.date_naive()),
                text: clean_text(&t.text, MAX_ITEM_CHARS),
                hhmm: local.format("%H:%M").to_string(),
                prefix: format!("(recorded conversation, {title} {})", clock(t.offset_ms)),
                sort: (Some(at), usize::MAX / 2 + ri * 100_000 + ti),
            });
        }
    }

    let mut out = Vec::new();
    for (month, mut lines) in per_month.into_iter().rev() {
        if let Some(g) = guids.get_mut(&month) {
            g.dedup();
        }
        lines.sort_by_key(|a| a.sort);
        let mut g = guids.remove(&month).unwrap_or_default();
        g.sort();
        let mut t = transcript_ids.remove(&month).unwrap_or_default();
        t.sort();
        t.dedup();
        let mut h = Sha256::new();
        h.update(b"evault-month-v1\n");
        for id in &g {
            h.update(id.as_bytes());
            h.update(b"\n");
        }
        h.update(b"transcripts\n");
        for id in &t {
            h.update(id.as_bytes());
            h.update(b"\n");
        }
        let fingerprint = hex::encode(h.finalize());
        let batches = split(&month, &lines);
        out.push(MonthPlan {
            fingerprint,
            message_count: counts.get(&month).copied().unwrap_or(0),
            voice_notes: voice.get(&month).copied().unwrap_or(0),
            month,
            batches,
        });
    }
    out
}

/// Splits a month's lines into batches of about [`BATCH_TOKENS`], each starting with its day.
fn split(month: &str, lines: &[Pending]) -> Vec<Batch> {
    let mut batches: Vec<Vec<&Pending>> = Vec::new();
    let mut current: Vec<&Pending> = Vec::new();
    let mut tokens = 0u64;
    let mut day: Option<NaiveDate> = None;
    for p in lines {
        // Labels are at most `[S99]`; estimate with a 3-digit label to stay on the safe side.
        let cost = line_tokens(&p.body("S100"));
        let day_cost = if day != p.date || current.is_empty() {
            line_tokens("2024-03-14")
        } else {
            0
        };
        if !current.is_empty() && tokens + cost + day_cost > BATCH_TOKENS {
            batches.push(std::mem::take(&mut current));
            tokens = line_tokens("2024-03-14");
        } else {
            tokens += day_cost;
        }
        day = p.date;
        tokens += cost;
        current.push(p);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    let of = batches.len() as u32;
    batches
        .into_iter()
        .enumerate()
        .map(|(i, lines)| {
            let items: Vec<BatchItem> = lines
                .iter()
                .enumerate()
                .map(|(j, p)| {
                    let label = format!("S{}", j + 1);
                    BatchItem {
                        line: p.body(&label),
                        label,
                        item_id: p.item_id.clone(),
                        kind: p.kind,
                        from_me: p.from_me,
                        who: p.who.clone(),
                        short: p.short.clone(),
                        when_utc: p.when_utc,
                        date: p.date,
                        text: p.text.clone(),
                    }
                })
                .collect();
            let mut batch = Batch {
                month: month.to_string(),
                batch: i as u32 + 1,
                of,
                items,
                tokens: 0,
            };
            batch.tokens = render_items(&batch).lines().map(line_tokens).sum();
            batch
        })
        .collect()
}

/// The batch's item lines, grouped under day lines (`2024-03-14`).
pub fn render_items(batch: &Batch) -> String {
    let mut out = Vec::with_capacity(batch.items.len() + 8);
    let mut day: Option<NaiveDate> = None;
    for item in &batch.items {
        if item.date != day || out.is_empty() {
            if let Some(d) = item.date {
                out.push(d.format("%Y-%m-%d").to_string());
            }
            day = item.date;
        }
        out.push(item.line.clone());
    }
    out.join("\n")
}

/// Total batches over every month (the estimate's `batches`).
pub fn batch_count(months: &[MonthPlan]) -> u64 {
    months.iter().map(|m| m.batches.len() as u64).sum()
}
