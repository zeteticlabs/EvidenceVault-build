//! Picks the case items sent to the model with each question.
//!
//! Order of preference while the budget lasts: code-computed facts, items carrying a tag the
//! question names, search hits (most recent first), the messages just around each hit, and
//! when the search finds little, the most recent items in scope. What is kept is then put in
//! time order and labelled `S1`, `S2`, ... (facts `F1`, `F2`, ... come first).
//!
//! A message carrying a voice note that has a machine transcript includes the transcript's
//! words in its item, after [`VOICE_NOTE_LABEL`] (within the same budget, an excerpt around
//! the first search word, like a document). The timeline search already matches words spoken
//! only in a voice note, so such a message is found like any other hit.

use std::collections::{HashMap, HashSet};
use std::fmt::Display;

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use vault_core::{
    Chat, Document, Message, PageDirection, TAG_PRESETS, TimelineItem, TimelineQuery, Transcript,
    Vault, VaultResult,
};

use crate::facts;
use crate::prompt::{Starter, starter};

/// Characters per token used to turn the token budget into characters.
pub const CHARS_PER_TOKEN: usize = 4;
/// Longest text kept from one message.
const MESSAGE_MAX_CHARS: usize = 1200;
/// Longest excerpt kept from one document.
const DOC_EXCERPT_CHARS: usize = 800;
/// Longest excerpt kept from one voice note's machine transcript.
const TRANSCRIPT_EXCERPT_CHARS: usize = 800;
/// Marks the words of a voice note's machine transcript inside an item's text, so the model
/// (and anyone reading the sources) can tell spoken words from typed ones.
pub const VOICE_NOTE_LABEL: &str = "(voice note transcript)";
/// Most search hits fetched.
const HIT_LIMIT: usize = 300;
/// Most tagged items fetched per tag.
const TAG_LIMIT: usize = 200;
/// Hits widened with the messages around them.
const WIDEN_HITS: usize = 40;
/// Messages taken on each side of a hit.
const WIDEN_N: usize = 2;
/// Fewer tagged items and hits than this and the most recent items are added too.
const FALLBACK_BELOW: usize = 15;
/// Most recent items added as a fallback.
const FALLBACK_LIMIT: usize = 150;
/// Most question words searched for.
const MAX_WORDS: usize = 10;

/// What she asked, and the filters she set. The model never picks the filters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AskInput {
    pub question: String,
    /// Only these conversations (empty: all). Documents are left out when set.
    pub chat_guids: Vec<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    /// Only items carrying this tag.
    pub tag: Option<String>,
    /// Id of the starter button pressed, if any (see [`crate::starters`]).
    pub starter: Option<String>,
}

/// What an evidence item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Message,
    Document,
    /// A count the app computed (label `F#`, item id `fact:...`).
    Fact,
    /// A run of one voice's turns in a recorded conversation (item id
    /// `<recording id>@<start_ms>-<end_ms>`).
    Recording,
}

impl EvidenceKind {
    pub fn label(self) -> &'static str {
        match self {
            EvidenceKind::Message => "message",
            EvidenceKind::Document => "document",
            EvidenceKind::Fact => "fact",
            EvidenceKind::Recording => "recorded conversation",
        }
    }
}

/// Marks the words of a recorded conversation's machine transcript in an item's text.
pub const RECORDING_LABEL: &str = "(recorded conversation)";
/// Longest excerpt kept from one turn.
const TURN_EXCERPT_CHARS: usize = 800;
/// Most turns taken from one recording.
const TURNS_PER_RECORDING: usize = 12;
/// Turns taken from a recording none of whose turns hold a question word.
const TURNS_WITHOUT_MATCH: usize = 3;

/// One item sent to the model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceItem {
    /// `S1`, `S2`, ... or `F1`, `F2`, ... for facts.
    pub label: String,
    /// Message GUID, document id, or `fact:<name>`.
    pub item_id: String,
    pub kind: EvidenceKind,
    /// For messages: the service it was sent over ("iMessage", "SMS", "WhatsApp", ...).
    #[serde(default)]
    pub service: Option<String>,
    /// `None` for facts and undated documents.
    pub when_utc: Option<DateTime<Utc>>,
    /// Sender name ("You" for her own messages), document title, or "Evidence Vault count".
    pub who: String,
    /// Recipient(s), when known.
    pub to: Option<String>,
    /// The text exactly as sent to the model (one line; square brackets turned into round
    /// ones so case text can never look like a label).
    pub text: String,
    /// The whole line as sent:
    /// `[S12] | 2025-03-14 18:02 | message (iMessage) | Alex Example -> You | text`.
    pub line: String,
    /// For a message carrying a transcribed voice note: the machine transcript's words exactly
    /// as they appear in `text`, after [`VOICE_NOTE_LABEL`]. A quotation found only here is
    /// transcript-sourced ([`crate::Verified::transcript_quotes`]): the words were heard by
    /// the app, not typed, so they are shown with the transcript notice.
    #[serde(default)]
    pub transcript: Option<String>,
    /// For a recorded-conversation turn: the recording it is in.
    #[serde(default)]
    pub recording_id: Option<String>,
    /// For a recorded-conversation turn: where it starts in the recording.
    #[serde(default)]
    pub offset_ms: Option<u64>,
    /// For a recorded-conversation turn: true when she named the voice (`who` is that name).
    #[serde(default)]
    pub speaker_confirmed: Option<bool>,
}

impl EvidenceItem {
    /// For a recorded-conversation turn: the turn's words without [`RECORDING_LABEL`].
    pub fn turn_text(&self) -> Option<&str> {
        if self.kind != EvidenceKind::Recording {
            return None;
        }
        Some(
            self.text
                .strip_prefix(RECORDING_LABEL)
                .unwrap_or(&self.text)
                .trim(),
        )
    }

    /// The item's text without the voice-note transcript part (what was typed or written).
    pub fn typed_text(&self) -> String {
        if self.kind == EvidenceKind::Recording {
            // Every word of a recording turn was heard by the app.
            return String::new();
        }
        match &self.transcript {
            Some(t) => self
                .text
                .replacen(&format!("{VOICE_NOTE_LABEL} {t}"), " ", 1)
                .trim()
                .to_string(),
            None => self.text.clone(),
        }
    }
}

/// The items for one question.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// Facts first, then items oldest first (undated documents last).
    pub items: Vec<EvidenceItem>,
    /// Plain sentences about what was searched and how much was kept, for the screen.
    pub header_facts: Vec<String>,
}

impl Evidence {
    /// The item with this label (`S3`, `F1`).
    pub fn get(&self, label: &str) -> Option<&EvidenceItem> {
        self.items.iter().find(|i| i.label == label)
    }

    /// Case items sent (facts not counted).
    pub fn case_item_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.kind != EvidenceKind::Fact)
            .count()
    }
}

/// Names for people and conversations.
pub(crate) struct Names {
    handles: HashMap<String, String>,
    chats: HashMap<String, Chat>,
}

impl Names {
    pub(crate) fn load(vault: &Vault) -> VaultResult<Names> {
        let handles = vault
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
        let chats = vault
            .chats()?
            .into_iter()
            .map(|c| (c.guid.clone(), c))
            .collect();
        Ok(Names { handles, chats })
    }

    pub(crate) fn person(&self, key: &str) -> String {
        self.handles
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_string())
    }

    /// "You" for her own messages, else the sender's name.
    pub(crate) fn sender(&self, m: &Message) -> String {
        match (&m.sender, m.is_from_me) {
            (_, true) | (None, _) => "You".to_string(),
            (Some(k), false) => self.person(k),
        }
    }

    fn recipients(&self, m: &Message) -> Option<String> {
        let chat = m.chat_guid.as_ref().and_then(|g| self.chats.get(g));
        if !m.is_from_me {
            return Some(match chat {
                Some(c) if c.is_group => match &c.display_name {
                    Some(n) if !n.trim().is_empty() => format!("You and the group \"{n}\""),
                    _ => "You and the group".to_string(),
                },
                _ => "You".to_string(),
            });
        }
        let chat = chat?;
        if chat.is_group
            && let Some(n) = chat.display_name.as_ref().filter(|n| !n.trim().is_empty())
        {
            return Some(format!("the group \"{n}\""));
        }
        let people: Vec<String> = chat.participants.iter().map(|k| self.person(k)).collect();
        (!people.is_empty()).then(|| people.join(", "))
    }
}

/// The filters she set, as a timeline query (no text, no paging).
pub(crate) struct Scope {
    pub chat_guids: Vec<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub tag: Option<String>,
}

impl Scope {
    pub(crate) fn query(&self) -> TimelineQuery {
        TimelineQuery {
            chat_guids: self.chat_guids.clone(),
            since: self.since,
            until: self.until,
            tag: self.tag.clone(),
            ..TimelineQuery::default()
        }
    }

    /// The last `limit` items matching `q`, most recent first.
    fn latest(vault: &Vault, mut q: TimelineQuery, limit: usize) -> VaultResult<Vec<TimelineItem>> {
        q.direction = PageDirection::Backward;
        q.limit = limit;
        let mut items = vault.timeline(&q)?.items;
        items.reverse();
        Ok(items)
    }
}

/// Gathers the items for one question, within about `budget_tokens` tokens. Times in the
/// item lines are shown in `tz`.
pub fn gather<Tz>(
    vault: &Vault,
    req: &AskInput,
    budget_tokens: usize,
    tz: &Tz,
) -> VaultResult<Evidence>
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let starter = req.starter.as_deref().and_then(starter);
    let names = Names::load(vault)?;
    let all_tags = vault.tag_names()?;
    let mut scope = Scope {
        chat_guids: req.chat_guids.clone(),
        since: req.since,
        until: req.until,
        tag: req
            .tag
            .as_ref()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty()),
    };
    let mut header = Vec::new();

    // "The last 3 months" means the last 3 months of her records, not of the calendar.
    if starter.is_some_and(|s| s.id == "gaps_3_months")
        && scope.since.is_none()
        && let Some(last) = Scope::latest(
            vault,
            TimelineQuery {
                // Undated documents sort last: start just before them.
                cursor: Some(vault_core::timeline_cursor_undated()),
                ..scope.query()
            },
            1,
        )?
        .first()
        .and_then(TimelineItem::at_utc)
    {
        scope.since = Some(last - Duration::days(91));
        header.push(format!(
            "Looking at the 3 months before your latest dated item ({}).",
            last.with_timezone(tz).format("%Y-%m-%d")
        ));
    }

    let mut cands = Candidates::default();

    // 1. Facts computed by code.
    let mut fact_texts = Vec::new();
    if let Some(s) = starter.filter(|s| s.uses_facts) {
        fact_texts = facts::compute(vault, &scope, s.id, &names, &all_tags, tz)?;
    }

    // 2. Items carrying a tag the question (or starter) names.
    let tags = if let Some(t) = &scope.tag {
        vec![t.clone()]
    } else {
        tags_named(&req.question, starter, &all_tags)
    };
    if scope.tag.is_none() {
        // Only tags that have items in scope are named (the safety check reads this line).
        let mut found_tags: Vec<&str> = Vec::new();
        for tag in &tags {
            let mut q = scope.query();
            q.tag = Some(tag.clone());
            let items = Scope::latest(vault, q, TAG_LIMIT)?;
            if !items.is_empty() {
                found_tags.push(tag);
            }
            for item in items {
                cands.push(item);
            }
        }
        if !found_tags.is_empty() {
            header.push(format!(
                "Included items you tagged: {}.",
                found_tags.join(", ")
            ));
        }
    }

    // 3. Search hits.
    let words = search_words(&req.question, starter);
    let mut hits = Vec::new();
    if !words.is_empty() {
        let mut q = scope.query();
        q.text = Some(
            words
                .iter()
                .map(|w| format!("{w}*"))
                .collect::<Vec<_>>()
                .join(" OR "),
        );
        hits = Scope::latest(vault, q, HIT_LIMIT)?;
        header.push(format!(
            "Searched for: {} ({} found).",
            words.join(", "),
            hits.len()
        ));
    }
    let tagged_and_hits = cands.items.len() + hits.len();
    let widen: Vec<String> = cands
        .items
        .iter()
        .chain(hits.iter())
        .filter_map(|i| match i {
            TimelineItem::Message(m) => Some(m.guid.clone()),
            TimelineItem::Document(_) | TimelineItem::Recording(_) => None,
        })
        .take(WIDEN_HITS)
        .collect();
    for item in hits {
        cands.push(item);
    }

    // 4. The messages just around each hit.
    for guid in widen {
        let window = vault.context_around(&guid, WIDEN_N)?;
        for m in window.messages {
            if in_scope(&m, &scope) {
                cands.push(TimelineItem::Message(m));
            }
        }
    }

    // 5. Little found: the most recent items in scope.
    if tagged_and_hits < FALLBACK_BELOW {
        let before = cands.items.len();
        for item in Scope::latest(vault, scope.query(), FALLBACK_LIMIT)? {
            cands.push(item);
        }
        if cands.items.len() > before {
            header.push("Added your most recent items, since the search found little.".into());
        }
    }

    // Fit the budget, in order of preference.
    let budget_chars = budget_tokens.saturating_mul(CHARS_PER_TOKEN);
    let mut used = 0usize;
    let mut items = Vec::new();
    for (n, text) in fact_texts.into_iter().enumerate() {
        let label = format!("F{}", n + 1);
        let item = EvidenceItem {
            line: String::new(),
            label,
            item_id: format!("fact:{}:{}", starter.map_or("starter", |s| s.id), n + 1),
            kind: EvidenceKind::Fact,
            service: None,
            when_utc: None,
            who: "Evidence Vault count".into(),
            to: None,
            text: clean(&text, usize::MAX),
            transcript: None,
            recording_id: None,
            offset_ms: None,
            speaker_confirmed: None,
        };
        let item = with_line(item, tz);
        used += item.line.chars().count() + 1;
        items.push(item);
    }
    let found = cands.items.len();
    let mut kept = Vec::new();
    for (order, cand) in cands.items.into_iter().enumerate() {
        if used + 40 > budget_chars {
            break;
        }
        for item in to_evidence(vault, &cand, &names, &words)? {
            let item = with_line(item, tz);
            let cost = item.line.chars().count() + 1;
            if used + cost > budget_chars {
                continue;
            }
            used += cost;
            kept.push((order, item));
        }
    }
    kept.sort_by(|(oa, a), (ob, b)| {
        (a.when_utc.is_none(), a.when_utc, *oa).cmp(&(b.when_utc.is_none(), b.when_utc, *ob))
    });
    for (n, (_, mut item)) in kept.into_iter().enumerate() {
        item.label = format!("S{}", n + 1);
        items.push(with_line(item, tz));
    }

    let shown = items
        .iter()
        .filter(|i| i.kind != EvidenceKind::Fact)
        .count();
    header.push(if shown < found {
        format!(
            "Showing the assistant {shown} of {found} items found (the most relevant that fit)."
        )
    } else {
        format!("Showing the assistant {shown} items.")
    });
    Ok(Evidence {
        items,
        header_facts: header,
    })
}

#[derive(Default)]
struct Candidates {
    seen: HashSet<String>,
    items: Vec<TimelineItem>,
}

impl Candidates {
    fn push(&mut self, item: TimelineItem) {
        if self.seen.insert(item.id().to_string()) {
            self.items.push(item);
        }
    }
}

fn in_scope(m: &Message, scope: &Scope) -> bool {
    scope.since.is_none_or(|s| m.sent_utc >= s) && scope.until.is_none_or(|u| m.sent_utc < u)
}

/// Builds `line` from the other fields.
fn with_line<Tz>(mut item: EvidenceItem, tz: &Tz) -> EvidenceItem
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let when = match (item.kind, item.when_utc) {
        (EvidenceKind::Fact, _) => "-".to_string(),
        (_, Some(t)) => t.with_timezone(tz).format("%Y-%m-%d %H:%M").to_string(),
        (_, None) => "no date".to_string(),
    };
    let people = match &item.to {
        Some(to) => format!("{} -> {}", item.who, to),
        None => item.who.clone(),
    };
    let label = if item.label.is_empty() {
        "S?"
    } else {
        &item.label
    };
    let kind = match &item.service {
        Some(service) => format!("{} ({service})", item.kind.label()),
        None => item.kind.label().to_string(),
    };
    item.line = format!("[{label}] | {when} | {kind} | {people} | {}", item.text);
    item
}

/// The service in the words people use.
fn service_name(s: &vault_core::Service) -> String {
    use vault_core::Service;
    match s {
        Service::IMessage => "iMessage".into(),
        Service::Sms => "SMS".into(),
        Service::Rcs => "RCS".into(),
        Service::WhatsApp => "WhatsApp".into(),
        Service::Other(o) => o.clone(),
    }
}

fn to_evidence(
    vault: &Vault,
    item: &TimelineItem,
    names: &Names,
    words: &[String],
) -> VaultResult<Vec<EvidenceItem>> {
    Ok(vec![match item {
        TimelineItem::Recording(r) => return recording_evidence(vault, r, names, words),
        TimelineItem::Message(m) => {
            let voice = voice_note_transcripts(vault, m)?;
            let spoken = voice
                .iter()
                .map(|t| t.text.trim())
                .filter(|t| !t.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let typed = clean(&message_text(m, voice.len()), MESSAGE_MAX_CHARS);
            let transcript = (!spoken.is_empty()).then(|| {
                clean(
                    &excerpt_near(&spoken, words, TRANSCRIPT_EXCERPT_CHARS),
                    TRANSCRIPT_EXCERPT_CHARS + 200,
                )
            });
            let text = match &transcript {
                Some(t) if typed.is_empty() => format!("{VOICE_NOTE_LABEL} {t}"),
                Some(t) => format!("{typed} {VOICE_NOTE_LABEL} {t}"),
                None if typed.is_empty() => "(no text)".to_string(),
                None => typed,
            };
            EvidenceItem {
                label: String::new(),
                item_id: m.guid.clone(),
                kind: EvidenceKind::Message,
                service: Some(service_name(&m.service)),
                when_utc: Some(m.sent_utc),
                who: clean(&names.sender(m), 120),
                to: names.recipients(m).map(|t| clean(&t, 200)),
                text,
                line: String::new(),
                transcript,
                recording_id: None,
                offset_ms: None,
                speaker_confirmed: None,
            }
        }
        TimelineItem::Document(d) => {
            // Timeline items carry only a preview; take the excerpt from the whole text.
            let full = vault.document(&d.id)?;
            let doc = full.as_ref().unwrap_or(d);
            // A picture or scan with no text of its own: the text the overnight review read
            // from it (docs/OVERNIGHT.md section 2.2, stage 2).
            let read_text = if doc.text.as_deref().unwrap_or("").trim().is_empty() {
                vault.document_text(&doc.id)?.map(|r| r.text)
            } else {
                None
            };
            let (who, to) = match &doc.email {
                Some(e) => (
                    e.from.clone().unwrap_or_else(|| doc.title.clone()),
                    (!e.to.is_empty()).then(|| e.to.join(", ")),
                ),
                None => (format!("{} ({})", doc.title, doc_kind(doc)), None),
            };
            EvidenceItem {
                label: String::new(),
                item_id: doc.id.clone(),
                kind: EvidenceKind::Document,
                service: None,
                when_utc: doc.document_date_utc,
                who: clean(&who, 200),
                to: to.map(|t| clean(&t, 200)),
                text: clean(
                    &document_text(doc, read_text.as_deref(), words),
                    DOC_EXCERPT_CHARS + 240,
                ),
                line: String::new(),
                transcript: None,
                recording_id: None,
                offset_ms: None,
                speaker_confirmed: None,
            }
        }
    }])
}

/// Who a recorded voice is, as Ask shows it: "You", the person's name, "Someone else: Coach
/// Taylor", or "Voice 2 (not confirmed)". Returns `(who, confirmed)`.
pub fn voice_name(
    turn: &vault_core::LabelledTurn,
    person: impl Fn(&str) -> String,
) -> (String, bool) {
    use vault_core::SpeakerChoice;
    let unconfirmed = || {
        if turn.voice == 0 {
            "Voice (not separated)".to_string()
        } else {
            format!("Voice {} (not confirmed)", turn.voice)
        }
    };
    match turn.decision.as_ref().map(|d| &d.choice) {
        Some(SpeakerChoice::Me) => ("You".into(), true),
        Some(SpeakerChoice::Person { handle_key }) => (person(handle_key), true),
        Some(SpeakerChoice::SomeoneElse { name: Some(n) }) if !n.trim().is_empty() => {
            (format!("Someone else: {}", n.trim()), true)
        }
        Some(SpeakerChoice::SomeoneElse { .. }) => ("Someone else".into(), true),
        Some(SpeakerChoice::NotSure) | None => (unconfirmed(), false),
    }
}

/// The turns of one recording as items: one per run of one voice's turns, the runs holding a
/// question word first (at most [`TURNS_PER_RECORDING`]); with no such run, the first few.
fn recording_evidence(
    vault: &Vault,
    r: &vault_core::Recording,
    names: &Names,
    words: &[String],
) -> VaultResult<Vec<EvidenceItem>> {
    let Some(rt) = vault.recording_turns(&r.id)? else {
        return Ok(Vec::new());
    };
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let hits = |t: &str| {
        let t = t.to_lowercase();
        lower.iter().any(|w| t.contains(w.as_str()))
    };
    let mut chosen: Vec<&vault_core::LabelledTurn> =
        rt.turns.iter().filter(|t| hits(&t.text)).collect();
    if chosen.is_empty() {
        chosen = rt.turns.iter().take(TURNS_WITHOUT_MATCH).collect();
    }
    chosen.truncate(TURNS_PER_RECORDING);
    let shown = r.shown_utc();
    Ok(chosen
        .into_iter()
        .map(|t| {
            let (who, confirmed) = voice_name(t, |k| names.person(k));
            let words_of_turn = clean(
                &excerpt_near(&t.text, words, TURN_EXCERPT_CHARS),
                TURN_EXCERPT_CHARS + 200,
            );
            EvidenceItem {
                label: String::new(),
                item_id: t.turn_id(&r.id),
                kind: EvidenceKind::Recording,
                service: Some(format!(
                    "{} into \"{}\"",
                    clock(t.start_ms),
                    clean(&r.title, 80).replace('"', "'")
                )),
                when_utc: shown.map(|s| s + Duration::milliseconds(t.start_ms as i64)),
                who: clean(&who, 120),
                to: None,
                text: format!("{RECORDING_LABEL} {words_of_turn}"),
                line: String::new(),
                transcript: Some(words_of_turn),
                recording_id: Some(r.id.clone()),
                offset_ms: Some(t.start_ms),
                speaker_confirmed: Some(confirmed),
            }
        })
        .collect())
}

/// `12:04` or `1:02:03` from milliseconds.
pub(crate) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn doc_kind(d: &Document) -> &'static str {
    vault_core::ItemKind::of_document(&d.kind).label()
}

/// The message's own words. `voice_notes` attachments are left out of the attachment count
/// because their transcript follows the text.
fn message_text(m: &Message, voice_notes: usize) -> String {
    let mut out = String::new();
    if let Some(s) = m.subject.as_ref().filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!("Subject: {s}. "));
    }
    match m.text.as_ref().filter(|t| !t.trim().is_empty()) {
        Some(t) => out.push_str(t),
        None if m.unsent => out.push_str("(message unsent by the sender)"),
        None if m.attachment_guids.is_empty() => out.push_str("(no text)"),
        None => {}
    }
    let others = m.attachment_guids.len().saturating_sub(voice_notes);
    if others > 0 {
        out.push_str(&format!(
            " (with {others} attachment{})",
            if others == 1 { "" } else { "s" }
        ));
    }
    if m.edited_utc.is_some() {
        out.push_str(" (edited)");
    }
    out.trim().to_string()
}

/// The machine transcripts of the voice notes (audio attachments) a message carries, one
/// per distinct recording, in attachment order. Empty when none has been transcribed. The
/// overnight month pass uses this too, so both show the same spoken words.
pub fn voice_note_transcripts(vault: &Vault, m: &Message) -> VaultResult<Vec<Transcript>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for guid in &m.attachment_guids {
        let Some(sha) = vault.attachment(guid)?.and_then(|a| a.sha256) else {
            continue;
        };
        if !seen.insert(sha.0.clone()) {
            continue;
        }
        if let Some(t) = vault.transcript_for(&sha)? {
            out.push(t);
        }
    }
    Ok(out)
}

/// Label in front of text the app read from a document picture.
pub const PICTURE_TEXT_LABEL: &str = "(text read from the picture)";

/// The document's text near the first search word, else its start. `read_text` is the text
/// read from the picture, used when the document has no text of its own.
fn document_text(d: &Document, read_text: Option<&str>, words: &[String]) -> String {
    let own = d.text.as_deref().unwrap_or("").trim();
    let mut out = String::new();
    if let Some(e) = &d.email
        && let Some(s) = e.subject.as_ref().filter(|s| !s.trim().is_empty())
    {
        out.push_str(&format!("Subject: {s}. "));
    }
    let text = match read_text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if own.is_empty() => {
            out.push_str(PICTURE_TEXT_LABEL);
            out.push(' ');
            t
        }
        _ => own,
    };
    if text.is_empty() {
        out.push_str("(no text could be read from this document)");
        return out;
    }
    out.push_str(&excerpt_near(text, words, DOC_EXCERPT_CHARS));
    out
}

/// About `max` characters of `text` from 150 characters before the first search word, else
/// from its start, with `…` where it was cut.
fn excerpt_near(text: &str, words: &[String], max: usize) -> String {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let hit = words.iter().filter_map(|w| find_chars(&lower, w)).min();
    let start = hit.map_or(0, |h| h.saturating_sub(150));
    let end = (start + max).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn find_chars(hay: &[char], needle: &str) -> Option<usize> {
    let n: Vec<char> = needle.chars().collect();
    if n.is_empty() || n.len() > hay.len() {
        return None;
    }
    hay.windows(n.len()).position(|w| w == n.as_slice())
}

/// One line of text: whitespace collapsed, square brackets made round, cut to `max` chars.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let one_line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            c => c,
        })
        .collect();
    if one_line.chars().count() <= max {
        return one_line;
    }
    let mut cut: String = one_line.chars().take(max).collect();
    cut.push('…');
    cut
}

#[rustfmt::skip]
const STOPWORDS: &[&str] = &[
    "&str] = &[", "the", "and", "for", "are", "was", "were", "with", "that", "this", "what", "who",
    "whom", "when", "where", "which", "why", "how", "does", "did", "done", "about", "from", "into",
    "make", "list", "show", "tell", "give", "find", "every", "all", "any", "anything", "some",
    "record", "records", "case", "my", "me", "our", "ours", "you", "your", "his", "her", "him",
    "she", "they", "them", "their", "has", "have", "had", "can", "could", "would", "should",
    "will", "not", "but", "out", "there", "here", "than", "then", "also", "just", "only", "over",
    "between", "timeline", "chronology", "time", "times", "please", "items", "item", "might",
    "may", "side", "point", "other", "last", "months", "month", "week", "weeks", "draft",
    "questions", "question", "attorney", "lawyer", "bring", "missing", "unclear", "it's", "its",
    "i'm", "we", "us", "much", "many", "more", "most", "do", "been", "being", "be", "is", "of",
    "to", "in", "on", "at", "or", "an", "a", "i", "it", "as", "by", "so", "if", "no", "yes", "up",
    "get", "got", "see", "look", "know", "want", "need", "like",
];

/// Search stems from the question (and the starter's own words), most useful first.
pub(crate) fn search_words(question: &str, starter: Option<&Starter>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let add = |w: String, out: &mut Vec<String>| {
        if w.chars().count() >= 3 && !out.contains(&w) && out.len() < MAX_WORDS {
            out.push(w);
        }
    };
    for raw in question
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
    {
        let w = raw.trim_matches('\'');
        let w = w.strip_suffix("'s").unwrap_or(w);
        if w.chars().count() < 3 || STOPWORDS.contains(&w) {
            continue;
        }
        add(stem(w), &mut out);
    }
    for w in starter.map_or(&[][..], |s| s.search) {
        add((*w).to_string(), &mut out);
    }
    out
}

/// A light English stem so a prefix search finds the other forms ("exchanges" -> "exchang").
fn stem(w: &str) -> String {
    let n = w.chars().count();
    for (suffix, min) in [("ing", 6), ("ed", 5), ("es", 5), ("s", 4)] {
        if n >= min
            && w.ends_with(suffix)
            && !w.ends_with("ss")
            && let Some(s) = w.strip_suffix(suffix)
        {
            return s.to_string();
        }
    }
    w.to_string()
}

/// Words that point at one of the built-in tag presets (spec 5.3), matched loosely.
const TAG_HINTS: [(&str, &[&str]); 8] = [
    (
        "Custody / Parenting Time",
        &["custody", "parenting time", "visitation", "overnight"],
    ),
    (
        "Missed Exchange",
        &[
            "missed", "late", "exchange", "pickup", "pick up", "drop off", "dropoff", "no-show",
            "no show",
        ],
    ),
    (
        "Disparagement / Alienation",
        &[
            "disparag",
            "alienat",
            "badmouth",
            "bad-mouth",
            "insult",
            "tone",
        ],
    ),
    (
        "Financial / Assets",
        &[
            "money",
            "financ",
            "asset",
            "support payment",
            "child support",
            "expense",
            "paid",
            "pay ",
        ],
    ),
    (
        "Threats / Harassment",
        &[
            "threat", "harass", "danger", "unsafe", "afraid", "scared", "violen", "safety",
        ],
    ),
    (
        "Medical / School",
        &[
            "school", "medical", "doctor", "health", "teacher", "dentist", "therap", "sick",
        ],
    ),
    (
        "Contradiction",
        &[
            "contradict",
            "inconsisten",
            "lied",
            "changed his story",
            "changed her story",
        ],
    ),
    (
        "Agreement / Promise",
        &["agree", "promise", "deal", "agreed"],
    ),
];

/// Tag names (as stored in the vault) that the question or starter points at.
pub(crate) fn tags_named(
    question: &str,
    starter: Option<&Starter>,
    all_tags: &[String],
) -> Vec<String> {
    let q = format!(" {} ", question.to_lowercase());
    let mut wanted: Vec<&str> = starter.map_or(Vec::new(), |s| s.tags.to_vec());
    for (preset, hints) in TAG_HINTS {
        if hints.iter().any(|h| q.contains(h)) {
            wanted.push(preset);
        }
    }
    let mut out: Vec<String> = Vec::new();
    for tag in all_tags {
        let lower = tag.to_lowercase();
        let preset_wanted = wanted.iter().any(|w| w.eq_ignore_ascii_case(tag));
        let named_in_question = lower.trim().chars().count() >= 3 && q.contains(lower.trim());
        if (preset_wanted || named_in_question) && !out.contains(tag) {
            out.push(tag.clone());
        }
    }
    // Keep the preset order stable for the screen.
    out.sort_by_key(|t| {
        TAG_PRESETS
            .iter()
            .position(|p| p.eq_ignore_ascii_case(t))
            .unwrap_or(usize::MAX)
    });
    out
}

/// Vault tag names equal (ignoring case) to `name`.
pub(crate) fn resolve_tag(name: &str, all_tags: &[String]) -> Vec<String> {
    all_tags
        .iter()
        .filter(|t| t.trim().eq_ignore_ascii_case(name))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_stems() {
        let w = search_words("Make a timeline of missed or late exchanges", None);
        assert_eq!(w, ["miss", "late", "exchang"]);
        let w = search_words("Show anything about the children's health", None);
        assert_eq!(w, ["children", "health"]);
        assert!(search_words("what is it?", None).is_empty());
    }

    #[test]
    fn clean_is_one_line() {
        assert_eq!(clean("a\n  [S3]\tb", 100), "a (S3) b");
        assert_eq!(clean("abcdef", 3), "abc…");
        assert_eq!(clean("abc", 3), "abc");
    }

    #[test]
    fn tags_from_question() {
        let all: Vec<String> = ["Missed Exchange", "Medical / School", "Grandma"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            tags_named(
                "who went to the school play and was grandma late?",
                None,
                &all
            ),
            ["Missed Exchange", "Medical / School", "Grandma"]
        );
        assert!(tags_named("hello", None, &all).is_empty());
        assert_eq!(resolve_tag("missed exchange", &all), ["Missed Exchange"]);
    }
}
