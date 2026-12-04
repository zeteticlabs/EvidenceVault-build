//! Recorded conversations in the window (docs/RECORDINGS.md section 6): the list, one
//! recording with its turns, her time decision, and "Who is speaking?".
//!
//! - Every read goes through the unlocked vault; nothing here decodes audio or loads a model.
//! - Voice prints (fingerprints) never leave this module: cards carry only labels, clip
//!   ranges and the suggestion's words.
//! - Suggestions come from `transcribe::speakers::match_voices` over the voice prints of
//!   OTHER recordings (threshold 0.70); she always decides, and every decision is audited by
//!   the vault.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Utc};
use export_engine::RECORDING_EXHIBIT_LINE;
use serde::{Deserialize, Serialize};
use tauri::State;
use transcribe::SPEAKER_MODELS;
use transcribe::speakers::{MATCH_THRESHOLD, group_prints, match_voices};
use vault_core::{
    Recording, RecordingOrigin, SeparatedVoice, SeparationMeta, SpeakerChoice, SpeakerDecision,
    SpeakerSeparation, Vault, time_source_words,
};

use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode};
use crate::transcription::{SpeechEngine, TranscriptView};
use crate::types::{JobStarted, SkippedFile};
use crate::util::{lock, parse_tz};

// ------------------------------------------------------------------ types (section 6.1)

/// Where the shown time came from, in the window's terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeSourceView {
    VoiceMemos,
    FileHeader,
    FileTag,
    FileName,
    FileDate,
    Unknown,
}

impl TimeSourceView {
    /// From the vault's `TimeSource` name.
    pub fn from_stored(s: &str) -> Self {
        match s {
            "VoiceMemosDb" => Self::VoiceMemos,
            "Mp4Header" => Self::FileHeader,
            "Tag" => Self::FileTag,
            "FileName" => Self::FileName,
            "FileModified" => Self::FileDate,
            _ => Self::Unknown,
        }
    }
}

/// Where a recording is in listening and naming.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecordingState {
    NotListened,
    Listening,
    Listened,
    NeedsNames,
    Named,
    Failed,
    TooLong,
}

/// One recording as the list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingSummary {
    pub id: String,
    pub title: String,
    pub origin: RecordingOrigin,
    /// The shown time (hers when set).
    pub recorded_utc: Option<DateTime<Utc>>,
    pub time_source: TimeSourceView,
    pub time_note: Option<String>,
    pub time_set_by_user: bool,
    /// What the file said.
    pub as_read_utc: Option<DateTime<Utc>>,
    /// True until she sets or confirms it.
    pub needs_time_check: bool,
    pub time_confirmed: bool,
    pub time_source_words: String,
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
    pub sha256: String,
    pub file_name: String,
    pub recently_deleted: bool,
    pub state: RecordingState,
    /// Every voice is named and none is her: she is not one of the voices. The window says,
    /// without blocking: "You are not one of the voices in this recording. Ask a lawyer before
    /// you use or share it."
    #[serde(default)]
    pub not_her_voice: bool,
}

/// A stretch of a recording to play.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// Her answer as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeakerChoiceView {
    Me,
    Person { handle_key: String, name: String },
    SomeoneElse { name: Option<String> },
    NotSure,
}

/// Her answer as the window sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeakerChoiceInput {
    Me,
    Person { handle_key: String },
    SomeoneElse { name: Option<String> },
    NotSure,
}

impl From<SpeakerChoiceInput> for SpeakerChoice {
    fn from(c: SpeakerChoiceInput) -> Self {
        match c {
            SpeakerChoiceInput::Me => SpeakerChoice::Me,
            SpeakerChoiceInput::Person { handle_key } => SpeakerChoice::Person { handle_key },
            SpeakerChoiceInput::SomeoneElse { name } => SpeakerChoice::SomeoneElse {
                name: name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()),
            },
            SpeakerChoiceInput::NotSure => SpeakerChoice::NotSure,
        }
    }
}

/// A suggestion from voice matching; she still decides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerSuggestion {
    pub choice: SpeakerChoiceView,
    /// "Looks like you. Right?"
    pub words: String,
}

/// A person she can pick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonChoice {
    /// A message handle's key, or `person-<uuid>` for a person she named herself.
    pub handle_key: String,
    pub name: String,
    pub messages: u64,
    /// True for a person she named herself by typing ("A person in the case..."): her name
    /// can be fixed with `person_rename`. Such people come first in `SpeakerCard.people`.
    #[serde(default)]
    pub typed: bool,
    /// On how many recordings a voice is decided as this person ("Fix the name" says how many
    /// recordings a new name changes).
    #[serde(default)]
    pub recordings: u64,
}

/// `speaker_name_person`: what typing a name on "Who is speaking?" did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedPerson {
    /// The card after the choice (unchanged when `existing` is set).
    pub card: SpeakerCard,
    /// Someone already in the case has this name: nothing was added and the voice was not
    /// decided, so the window offers this person instead of making a twin.
    pub existing: Option<PersonChoice>,
}

/// One voice in "Who is speaking?".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceView {
    pub voice: u32,
    /// "Voice 2" | "You" | "Alex Example" | "Someone else: Coach".
    pub label: String,
    pub speech_ms: u64,
    pub clips: Vec<ClipRange>,
    pub decision: Option<SpeakerChoiceView>,
    pub suggestion: Option<SpeakerSuggestion>,
}

/// "Who is speaking?" for one recording.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerCard {
    pub recording: RecordingSummary,
    /// Most speech first.
    pub voices: Vec<VoiceView>,
    /// Most messages first.
    pub people: Vec<PersonChoice>,
    pub all_decided: bool,
    /// False: speaker files missing, one voice, or a stale separation.
    pub separated: bool,
}

/// One turn of a recording.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnView {
    pub voice: u32,
    pub label: String,
    pub confirmed: bool,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// One recording opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingDetail {
    pub summary: RecordingSummary,
    /// "Voice Memos in an iPhone backup" | "File added: Kitchen talk.m4a".
    pub sources: Vec<String>,
    pub transcript: Option<TranscriptView>,
    /// Empty until listened to.
    pub turns: Vec<TurnView>,
    pub exhibit_line: String,
    pub speakers: Option<SpeakerCard>,
}

// ------------------------------------------------------------------ pure parts

/// What the window shows for a stored recording in `state`.
pub fn summary_of(r: &Recording, state: RecordingState) -> RecordingSummary {
    RecordingSummary {
        id: r.id.clone(),
        title: r.title.clone(),
        origin: r.origin,
        recorded_utc: r.shown_utc(),
        time_source: TimeSourceView::from_stored(&r.time_source),
        time_note: r.time_note.clone(),
        time_set_by_user: r.time_set_by_user.is_some(),
        as_read_utc: r.recorded_utc,
        needs_time_check: r.time_unchecked(),
        time_confirmed: r.time_confirmed,
        time_source_words: time_source_words(&r.time_source).to_string(),
        duration_ms: r.duration_ms,
        size_bytes: r.size_bytes,
        sha256: r.sha256.0.clone(),
        file_name: r.file_name.clone(),
        recently_deleted: r.recently_deleted,
        state,
        not_her_voice: false,
    }
}

/// The state from what the vault holds: a transcript, a current separation with two or more
/// voices, and her decisions.
pub fn state_of(
    has_transcript: bool,
    separation: Option<(&SpeakerSeparation, &SeparationMeta)>,
    decisions: &[SpeakerDecision],
) -> RecordingState {
    if !has_transcript {
        return RecordingState::NotListened;
    }
    match separation {
        Some((sep, meta)) if !meta.stale && sep.voices.len() >= 2 => {
            let all = sep
                .voices
                .iter()
                .all(|v| decisions.iter().any(|d| d.voice == v.voice));
            if all {
                RecordingState::Named
            } else {
                RecordingState::NeedsNames
            }
        }
        _ => RecordingState::Listened,
    }
}

/// Her answer in the window's terms (`names`: handle key to the name she sees).
pub fn choice_view(c: &SpeakerChoice, names: &BTreeMap<String, String>) -> SpeakerChoiceView {
    match c {
        SpeakerChoice::Me => SpeakerChoiceView::Me,
        SpeakerChoice::Person { handle_key } => SpeakerChoiceView::Person {
            handle_key: handle_key.clone(),
            name: names
                .get(handle_key)
                .cloned()
                .unwrap_or_else(|| handle_key.clone()),
        },
        SpeakerChoice::SomeoneElse { name } => {
            SpeakerChoiceView::SomeoneElse { name: name.clone() }
        }
        SpeakerChoice::NotSure => SpeakerChoiceView::NotSure,
    }
}

/// The label of a voice: her answer when it names someone, else "Voice N".
pub fn voice_label(voice: u32, decision: Option<&SpeakerChoiceView>) -> String {
    match decision {
        Some(SpeakerChoiceView::Me) => "You".into(),
        Some(SpeakerChoiceView::Person { name, .. }) => name.clone(),
        Some(SpeakerChoiceView::SomeoneElse { name: Some(n) }) => format!("Someone else: {n}"),
        Some(SpeakerChoiceView::SomeoneElse { name: None }) => "Someone else".into(),
        _ if voice == 0 => "Voice (not separated)".into(),
        _ => format!("Voice {voice}"),
    }
}

/// Suggestions for the voices she has not decided, from other recordings' voice prints.
fn suggestions(
    voices: &[SeparatedVoice],
    decisions: &[SpeakerDecision],
    prints: &[vault_core::VoicePrint],
    names: &BTreeMap<String, String>,
) -> BTreeMap<u32, SpeakerSuggestion> {
    let open: BTreeMap<u32, Vec<f32>> = voices
        .iter()
        .filter(|v| !decisions.iter().any(|d| d.voice == v.voice))
        .map(|v| (v.voice, v.centroid.clone()))
        .collect();
    // A person she already named in this recording is not suggested again.
    let taken: Vec<String> = decisions
        .iter()
        .filter_map(|d| d.choice.who_key())
        .collect();
    let groups: Vec<_> = group_prints(prints)
        .into_iter()
        .filter(|g| !taken.contains(&g.who_key))
        .collect();
    match_voices(&open, &groups, MATCH_THRESHOLD)
        .into_iter()
        .filter_map(|m| {
            let (choice, words) = if m.who_key == "me" {
                (SpeakerChoiceView::Me, "Looks like you. Right?".to_string())
            } else {
                let key = m.who_key.strip_prefix("handle:")?.to_string();
                let name = names.get(&key).cloned().unwrap_or_else(|| key.clone());
                let words = format!("Looks like {name}. Right?");
                (
                    SpeakerChoiceView::Person {
                        handle_key: key,
                        name,
                    },
                    words,
                )
            };
            Some((m.voice, SpeakerSuggestion { choice, words }))
        })
        .collect()
}

/// Builds "Who is speaking?" from what the vault holds.
pub fn build_speaker_card(
    summary: RecordingSummary,
    separation: Option<(&SpeakerSeparation, &SeparationMeta)>,
    decisions: &[SpeakerDecision],
    prints: &[vault_core::VoicePrint],
    people: Vec<PersonChoice>,
) -> SpeakerCard {
    let names: BTreeMap<String, String> = people
        .iter()
        .map(|p| (p.handle_key.clone(), p.name.clone()))
        .collect();
    let current = separation.filter(|(sep, meta)| !meta.stale && sep.voices.len() >= 2);
    let Some((sep, _)) = current else {
        return SpeakerCard {
            recording: summary,
            voices: Vec::new(),
            people,
            all_decided: false,
            separated: false,
        };
    };
    let sugg = suggestions(&sep.voices, decisions, prints, &names);
    let mut voices: Vec<VoiceView> = sep
        .voices
        .iter()
        .map(|v| {
            let decision = decisions
                .iter()
                .find(|d| d.voice == v.voice)
                .map(|d| choice_view(&d.choice, &names));
            VoiceView {
                voice: v.voice,
                label: voice_label(v.voice, decision.as_ref()),
                speech_ms: v.speech_ms,
                clips: v
                    .clips
                    .iter()
                    .map(|&(start_ms, end_ms)| ClipRange { start_ms, end_ms })
                    .collect(),
                suggestion: if decision.is_none() {
                    sugg.get(&v.voice).cloned()
                } else {
                    None
                },
                decision,
            }
        })
        .collect();
    voices.sort_by(|a, b| b.speech_ms.cmp(&a.speech_ms).then(a.voice.cmp(&b.voice)));
    let all_decided = voices.iter().all(|v| v.decision.is_some());
    SpeakerCard {
        recording: summary,
        voices,
        people,
        all_decided,
        separated: true,
    }
}

// ------------------------------------------------------------------ vault reads

/// A name she typed for a person, tidied, or her words for why it cannot be used: the vault's
/// own checks, and no label in place of a name ("Narcissist"), which would print as the speaker
/// in exhibits and make Ask and Patterns drop every line about that person.
fn typed_name(name: &str) -> ApiResult<String> {
    let name = vault_core::check_person_name(name).map_err(|p| ApiError::invalid(p.words()))?;
    if case_assistant::name_labels_a_person(&name) {
        return Err(ApiError::invalid(case_assistant::NAME_IS_A_LABEL));
    }
    Ok(name)
}

/// Everyone a voice can be: the people she named herself first (by name; few, and she made
/// them for these recordings), then the people the case holds messages with (most messages
/// first, then by name).
fn people_of(vault: &Vault) -> ApiResult<Vec<PersonChoice>> {
    let counts = vault.messages_by_sender()?;
    let on_recordings = vault.person_recording_counts()?;
    let mut handles: Vec<PersonChoice> = vault
        .handles()?
        .into_iter()
        .map(|h| PersonChoice {
            name: h
                .display_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| h.raw.clone()),
            messages: counts.get(&h.key).copied().unwrap_or(0),
            recordings: on_recordings.get(&h.key).copied().unwrap_or(0),
            handle_key: h.key,
            typed: false,
        })
        .collect();
    handles.sort_by(|a, b| b.messages.cmp(&a.messages).then(a.name.cmp(&b.name)));
    let mut out: Vec<PersonChoice> = vault
        .case_people()?
        .into_iter()
        .map(|p| PersonChoice {
            recordings: on_recordings.get(&p.key).copied().unwrap_or(0),
            handle_key: p.key,
            name: p.name,
            messages: 0,
            typed: true,
        })
        .collect();
    out.extend(handles);
    Ok(out)
}

fn state_in(vault: &Vault, r: &Recording) -> ApiResult<RecordingState> {
    let has = vault.transcript_for(&r.sha256)?.is_some();
    let sep = vault.separation(&r.id)?;
    let decisions = vault.speaker_decisions(&r.id)?;
    Ok(state_of(has, sep.as_ref().map(|(s, m)| (s, m)), &decisions))
}

pub(crate) fn summary_in(vault: &Vault, r: &Recording) -> ApiResult<RecordingSummary> {
    let state = state_in(vault, r)?;
    let mut s = summary_of(r, state);
    if state == RecordingState::Named {
        let decisions = vault.speaker_decisions(&r.id)?;
        s.not_her_voice = !decisions.is_empty()
            && !decisions
                .iter()
                .any(|d| matches!(d.choice, SpeakerChoice::Me | SpeakerChoice::NotSure));
    }
    Ok(s)
}

fn card_in(vault: &Vault, r: &Recording) -> ApiResult<SpeakerCard> {
    let summary = summary_in(vault, r)?;
    let sep = vault.separation(&r.id)?;
    let decisions = vault.speaker_decisions(&r.id)?;
    let prints = vault.voice_prints(SPEAKER_MODELS.embedding_id, &r.id)?;
    Ok(build_speaker_card(
        summary,
        sep.as_ref().map(|(s, m)| (s, m)),
        &decisions,
        &prints,
        people_of(vault)?,
    ))
}

fn source_words(origin: RecordingOrigin, source_path: &str) -> String {
    if origin == RecordingOrigin::VoiceMemos {
        "Voice Memos in an iPhone backup".into()
    } else {
        let name = std::path::Path::new(source_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| source_path.to_string());
        format!("File added: {name}")
    }
}

impl Core {
    /// `recordings_list()`: every recording, in shown time order (no time last).
    pub fn recordings_list(&self) -> ApiResult<Vec<RecordingSummary>> {
        self.with_vault(|open| {
            let mut all = open.vault.recordings()?;
            all.sort_by(|a, b| match (a.shown_utc(), b.shown_utc()) {
                (Some(x), Some(y)) => x.cmp(&y).then(a.id.cmp(&b.id)),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.title.cmp(&b.title).then(a.id.cmp(&b.id)),
            });
            all.iter().map(|r| summary_in(&open.vault, r)).collect()
        })
    }

    /// `recording_get(id)`.
    pub fn recording_get(&self, id: &str) -> ApiResult<RecordingDetail> {
        self.with_vault(|open| {
            let vault = &open.vault;
            let r = vault.recording(id)?;
            let summary = summary_in(vault, &r)?;
            let transcript = vault.transcript_for(&r.sha256)?;
            let people = people_of(vault)?;
            let names: BTreeMap<String, String> = people
                .iter()
                .map(|p| (p.handle_key.clone(), p.name.clone()))
                .collect();
            let turns = match vault.recording_turns(id)? {
                Some(rt) => rt
                    .turns
                    .iter()
                    .map(|t| {
                        let decision = t.decision.as_ref().map(|d| choice_view(&d.choice, &names));
                        TurnView {
                            voice: t.voice,
                            label: voice_label(t.voice, decision.as_ref()),
                            confirmed: t.confirmed(),
                            start_ms: t.start_ms,
                            end_ms: t.end_ms,
                            text: t.text.clone(),
                        }
                    })
                    .collect(),
                None => Vec::new(),
            };
            let sources = vault
                .recording_sources(id)?
                .into_iter()
                .map(|(_, path)| source_words(r.origin, &path))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let card = card_in(vault, &r)?;
            Ok(RecordingDetail {
                summary,
                sources,
                transcript: transcript.as_ref().map(TranscriptView::from),
                turns,
                exhibit_line: RECORDING_EXHIBIT_LINE.to_string(),
                speakers: card.separated.then_some(card),
            })
        })
    }

    /// `recording_set_time(id, recorded_utc, confirm)`: her time, "This time is right", or
    /// (null, not confirm) back to the time as read. Audited by the vault.
    pub fn recording_set_time(
        &self,
        id: &str,
        recorded_utc: Option<DateTime<Utc>>,
        confirm: bool,
    ) -> ApiResult<RecordingSummary> {
        self.with_vault_mut(|open| {
            let r = match (recorded_utc, confirm) {
                (Some(t), _) => open.vault.set_recording_time(id, t)?,
                (None, true) => open.vault.confirm_recording_time(id)?,
                (None, false) => open.vault.clear_recording_time(id)?,
            };
            summary_in(&open.vault, &r)
        })
    }

    /// `speakers_pending()`: recordings whose voices are not all decided, newest first.
    pub fn speakers_pending(&self) -> ApiResult<Vec<SpeakerCard>> {
        self.with_vault(|open| {
            let mut all = open.vault.recordings()?;
            all.sort_by(|a, b| b.shown_utc().cmp(&a.shown_utc()).then(a.id.cmp(&b.id)));
            let mut out = Vec::new();
            for r in &all {
                let card = card_in(&open.vault, r)?;
                if card.separated && !card.all_decided {
                    out.push(card);
                }
            }
            Ok(out)
        })
    }

    /// `speaker_card(recording_id)`.
    pub fn speaker_card(&self, recording_id: &str) -> ApiResult<SpeakerCard> {
        self.with_vault(|open| {
            let r = open.vault.recording(recording_id)?;
            card_in(&open.vault, &r)
        })
    }

    /// `speaker_decide(recording_id, voice, choice, via_suggestion)`: `None` undoes.
    pub fn speaker_decide(
        &self,
        recording_id: &str,
        voice: u32,
        choice: Option<SpeakerChoiceInput>,
        via_suggestion: bool,
    ) -> ApiResult<SpeakerCard> {
        if let Some(SpeakerChoiceInput::Person { handle_key }) = &choice
            && handle_key.trim().is_empty()
        {
            return Err(ApiError::invalid("Choose a person."));
        }
        self.with_vault_mut(|open| {
            let r = open.vault.recording(recording_id)?;
            open.vault.decide_speaker(
                recording_id,
                voice,
                choice.map(SpeakerChoice::from),
                via_suggestion,
            )?;
            card_in(&open.vault, &r)
        })
    }

    /// `speaker_name_person(recording_id, voice, name)`: "A person in the case..." with a
    /// typed name. Someone already in the case with that name is offered back (`existing`)
    /// instead of making a twin; otherwise the person is added to the case (audited by the
    /// vault) and the voice is decided as them, so they are a one-tap choice on every card
    /// and voice prints and suggestions work for them.
    pub fn speaker_name_person(
        &self,
        recording_id: &str,
        voice: u32,
        name: &str,
    ) -> ApiResult<NamedPerson> {
        let name = typed_name(name)?;
        self.with_vault_mut(|open| {
            let r = open.vault.recording(recording_id)?;
            if let Some(existing) = people_of(&open.vault)?
                .into_iter()
                .find(|p| vault_core::same_person_name(&p.name, &name))
            {
                return Ok(NamedPerson {
                    card: card_in(&open.vault, &r)?,
                    existing: Some(existing),
                });
            }
            // The voice must be one she can decide before anyone is added.
            let open_voice = open
                .vault
                .separation(recording_id)?
                .filter(|(_, meta)| !meta.stale)
                .is_some_and(|(sep, _)| sep.voices.iter().any(|v| v.voice == voice));
            if !open_voice {
                return Err(ApiError::not_found(
                    "That voice is not in this recording any more. Open the recording again.",
                ));
            }
            let person = open.vault.add_case_person(&name)?;
            open.vault.decide_speaker(
                recording_id,
                voice,
                Some(SpeakerChoice::Person {
                    handle_key: person.key,
                }),
                false,
            )?;
            Ok(NamedPerson {
                card: card_in(&open.vault, &r)?,
                existing: None,
            })
        })
    }

    /// `person_rename(handle_key, name)`: fixes a typo in the name of a person she named
    /// herself (audited by the vault). A name from her messages cannot be changed here.
    pub fn person_rename(&self, handle_key: &str, name: &str) -> ApiResult<PersonChoice> {
        let name = typed_name(name)?;
        self.with_vault_mut(|open| {
            // Hers by the vault's table, never by the key's shape.
            if !open.vault.is_case_person(handle_key)? {
                return Err(ApiError::invalid(
                    "This name comes from your messages, so it can't be changed here.",
                ));
            }
            let p = open.vault.rename_case_person(handle_key, &name)?;
            Ok(PersonChoice {
                recordings: open
                    .vault
                    .person_recording_counts()?
                    .get(&p.key)
                    .copied()
                    .unwrap_or(0),
                handle_key: p.key,
                name: p.name,
                messages: 0,
                typed: true,
            })
        })
    }

    /// `person_remove(recording_id, handle_key)`: Undo right after "Add <name>". Takes the
    /// person she just added out of the case again when nothing names them any more (the
    /// window undoes the voice first), so a misspelled name is not left on every card. Refused
    /// for a name from her messages and while any recording names them. Audited by the vault.
    /// Returns the recording's card.
    pub fn person_remove(&self, recording_id: &str, handle_key: &str) -> ApiResult<SpeakerCard> {
        self.with_vault_mut(|open| {
            let r = open.vault.recording(recording_id)?;
            if !open.vault.is_case_person(handle_key)? {
                return Err(ApiError::invalid(
                    "This name comes from your messages, so it stays in your case.",
                ));
            }
            open.vault.remove_case_person(handle_key)?;
            card_in(&open.vault, &r)
        })
    }
}

// ------------------------------------------------------------------ ways in, listening, playback

/// A Voice Memos recording in an open backup, before import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundRecording {
    pub key: String,
    pub title: String,
    pub recorded_utc: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
    pub recently_deleted: bool,
    pub already_in_case: bool,
}

/// `source_recordings(session)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRecordings {
    /// Newest first.
    pub found: Vec<FoundRecording>,
    pub listed_not_in_backup: u64,
    /// The empty state's first line when `found` is empty, else `None`.
    pub empty_note: Option<String>,
    /// True when the Voice Memos list could not be read (`empty_note` is
    /// [`VOICE_MEMOS_UNREADABLE`]): not the same as none on the phone.
    #[serde(default)]
    pub read_error: bool,
}

/// How the window plays a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackMode {
    /// The original file, as stored.
    Original,
    /// 16 kHz WAV windows decoded by the app (any codec, any size).
    Windows,
}

/// `recording_playback(id, force_windows)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackInfo {
    pub mode: PlaybackMode,
    pub mime: String,
    pub duration_ms: Option<u64>,
    /// Windows mode: [`WINDOW_MS`]; Original: 0.
    pub window_ms: u64,
}

/// Event `recordings-add-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingsAddProgress {
    pub job: String,
    pub done: u64,
    pub total: u64,
    pub current: Option<String>,
}

/// Event `recordings-add-done`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingsAddDone {
    pub job: String,
    pub added: Vec<RecordingSummary>,
    pub already_present: u64,
    pub skipped: Vec<SkippedFile>,
    pub needs_time_check: u64,
    pub error: Option<ApiError>,
}

/// What a listening run is doing to one recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListenPhase {
    Listening,
    Separating,
}

/// Event `recordings-listen-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingsListenProgress {
    pub job: String,
    /// Counts from 1.
    pub index: u64,
    pub total: u64,
    pub title: String,
    pub phase: ListenPhase,
    pub minutes_left: Option<(u64, u64)>,
}

/// A recording that could not be listened to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenFailure {
    pub recording_id: String,
    pub title: String,
    pub reason: String,
}

/// Event `recordings-listen-done`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingsListenDone {
    pub job: String,
    pub listened: u64,
    pub separated: u64,
    pub awaiting_names: u64,
    pub failed: Vec<ListenFailure>,
    pub error: Option<ApiError>,
}

/// Length of one playback window in Windows mode.
pub const WINDOW_MS: u64 = 300_000;
/// Largest original file sent to the window whole.
pub const ORIGINAL_PLAYBACK_MAX_BYTES: u64 = 150 * 1024 * 1024;
/// Largest file listened to (longer ones are stored and playable only).
pub const LISTEN_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// "No Voice Memos recordings are in this phone backup." (section 1.3)
pub const NO_VOICE_MEMOS: &str = "No Voice Memos recordings are in this phone backup.";
/// The first line when the Voice Memos list in a backup could not be read (the screen adds
/// that nothing changed and what to do next).
pub const VOICE_MEMOS_UNREADABLE: &str = "The Voice Memos list in this backup could not be read.";

/// Something that tells the voices of a recording apart: the real [`transcribe::Diarizer`],
/// or a stand-in in tests.
pub trait SpeakerEngine: Send + Sync {
    fn diarize(
        &self,
        audio: &transcribe::Audio,
        cancel: &AtomicBool,
    ) -> Result<transcribe::Diarization, transcribe::TranscribeError>;
}

impl SpeakerEngine for transcribe::Diarizer {
    fn diarize(
        &self,
        audio: &transcribe::Audio,
        cancel: &AtomicBool,
    ) -> Result<transcribe::Diarization, transcribe::TranscribeError> {
        transcribe::Diarizer::diarize(self, audio, cancel)
    }
}

/// What listening to one recording did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listened {
    /// Voices were told apart (the speaker files are here and two or more voices spoke).
    pub separated: bool,
}

/// How one listening is saved: `Vault::save_listening` by default; the overnight run also
/// writes its checkpoint row.
pub type SaveListening<'a> = dyn FnMut(
        &mut Vault,
        &Recording,
        &vault_core::Transcript,
        Option<(&SpeakerSeparation, &vault_core::SeparationIds)>,
    ) -> ApiResult<()>
    + 'a;

/// `Vault::save_listening`, as a [`SaveListening`].
pub fn save_listening_in_vault(
    vault: &mut Vault,
    r: &Recording,
    t: &vault_core::Transcript,
    sep: Option<(&SpeakerSeparation, &vault_core::SeparationIds)>,
) -> ApiResult<()> {
    vault.save_listening(&r.id, t, sep)?;
    Ok(())
}

/// "Listening to recording 3 of 6" / "Telling the voices apart in recording 3 of 6".
pub fn listen_words(phase: ListenPhase, index: usize, total: usize) -> String {
    match phase {
        ListenPhase::Listening => format!("Listening to recording {} of {total}", index + 1),
        ListenPhase::Separating => {
            format!(
                "Telling the voices apart in recording {} of {total}",
                index + 1
            )
        }
    }
}

/// The file extension of a stored recording, for the decoder.
fn extension_of(r: &Recording) -> Option<String> {
    r.extension.clone().or_else(|| {
        r.file_name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
    })
}

/// True when a recording is too long (or too large) to listen to on this computer.
pub fn too_long(r: &Recording) -> bool {
    r.size_bytes > LISTEN_MAX_BYTES
        || r.duration_ms
            .is_some_and(|ms| ms > transcribe::MAX_DURATION_SECS * 1000)
}

/// Her words for a recording that could not be listened to.
fn listen_failure_words(e: &transcribe::TranscribeError) -> String {
    use transcribe::TranscribeError as T;
    match e {
        T::TooLong(_) => {
            "This recording is longer than 3 hours, so it cannot be listened to. It is safe in \
             your case; you can play it and put it in an exhibit."
                .into()
        }
        T::Unsupported(_) => {
            "The app can't read this kind of recording, so it could not be listened to. The \
             recording itself is safe in your case."
                .into()
        }
        _ => "Part of the file could not be read, so it could not be listened to. The \
              recording itself is safe in your case and you can still play it."
            .into(),
    }
}

/// The MIME type the window plays an original file as, when it can (section 6.2).
fn original_mime(bytes: &[u8], codec: Option<transcribe::AudioCodec>) -> Option<&'static str> {
    use transcribe::AudioCodec as C;
    let at = |i: usize, m: &[u8]| bytes.get(i..i + m.len()) == Some(m);
    let mp4 = at(4, b"ftyp");
    let ogg = at(0, b"OggS");
    let flac = at(0, b"fLaC");
    let wav = at(0, b"RIFF") && at(8, b"WAVE");
    // An MP3 file: an ID3 tag, or an MPEG audio frame sync at the start.
    let mp3 = at(0, b"ID3") || (bytes.len() > 1 && bytes[0] == 0xFF && bytes[1] & 0xE0 == 0xE0);
    match codec? {
        C::Aac if mp4 => Some("audio/mp4"),
        C::Opus | C::Vorbis if ogg => Some("audio/ogg"),
        C::Flac if flac => Some("audio/flac"),
        C::Pcm if wav => Some("audio/wav"),
        // The window plays MP3 itself: no 5-minute windows decoded from the start each time.
        C::Mp3 if mp3 && !mp4 && !ogg => Some("audio/mpeg"),
        _ => None,
    }
}

impl Core {
    /// True when the files that tell voices apart are here (or a test engine stands in).
    pub fn speakers_present(&self) -> bool {
        lock(&self.transcribe.test_speakers).is_some()
            || transcribe::speaker_models_present(&self.opts.models_dir)
    }

    /// Tests only: tell voices apart with `engine` instead of the speaker files.
    #[doc(hidden)]
    pub fn set_speaker_test_engine(&self, engine: Option<Arc<dyn SpeakerEngine>>) {
        *lock(&self.transcribe.test_speakers) = engine;
    }

    /// Loads the speaker files (a few seconds), or `None` when they are not here.
    pub fn load_speaker_engine(&self) -> ApiResult<Option<Arc<dyn SpeakerEngine>>> {
        if let Some(e) = lock(&self.transcribe.test_speakers).clone() {
            return Ok(Some(e));
        }
        if !transcribe::speaker_models_present(&self.opts.models_dir) {
            return Ok(None);
        }
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(4))
            .unwrap_or(2) as i32;
        let d = transcribe::Diarizer::load(&self.opts.models_dir, threads).map_err(|_| {
            ApiError::new(
                ErrorCode::SpeakersMissing,
                "The files that tell voices apart could not be opened. Remove the speech \
                     files in Settings and download them again.",
            )
        })?;
        Ok(Some(Arc::new(d)))
    }

    /// `source_recordings(session)`: the Voice Memos found in an open backup.
    pub fn source_recordings(&self, session: &str) -> ApiResult<SourceRecordings> {
        let session = self.session(session)?;
        let (found, read_error) = {
            let s = lock(&session);
            (s.voice_memos.clone(), s.voice_memos_error.clone())
        };
        if read_error.is_some() {
            return Ok(SourceRecordings {
                found: Vec::new(),
                listed_not_in_backup: 0,
                empty_note: Some(VOICE_MEMOS_UNREADABLE.into()),
                read_error: true,
            });
        }
        let in_case: std::collections::BTreeSet<String> = self.with_vault(|open| {
            let mut paths = std::collections::BTreeSet::new();
            for r in open.vault.recordings()? {
                for (_, p) in open.vault.recording_sources(&r.id)? {
                    paths.insert(p);
                }
            }
            Ok(paths)
        })?;
        let Some(found) = found else {
            return Ok(SourceRecordings {
                found: Vec::new(),
                listed_not_in_backup: 0,
                empty_note: Some(NO_VOICE_MEMOS.into()),
                read_error: false,
            });
        };
        let list: Vec<FoundRecording> = found
            .recordings
            .iter()
            .map(|m| FoundRecording {
                key: m.key.clone(),
                title: m.title.clone(),
                recorded_utc: m.time.utc,
                duration_ms: m.duration_ms,
                size_bytes: m.size_bytes,
                recently_deleted: m.recently_deleted,
                already_in_case: in_case.contains(&m.key),
            })
            .collect();
        let empty_note = if !list.is_empty() {
            None
        } else if found.listed_not_in_backup > 0 {
            Some(format!(
                "{} listed on the phone, but their sound is not in this backup.",
                crate::util::plural(found.listed_not_in_backup, "recording is", "recordings are")
            ))
        } else {
            Some(NO_VOICE_MEMOS.into())
        };
        Ok(SourceRecordings {
            found: list,
            listed_not_in_backup: found.listed_not_in_backup,
            empty_note,
            read_error: false,
        })
    }

    /// `recordings_add(paths)`: copies recording files and folders into the case on a worker
    /// thread; events `recordings-add-progress` and `recordings-add-done`.
    pub fn recordings_add(self: &Arc<Self>, paths: Vec<String>) -> ApiResult<JobStarted> {
        self.with_vault(|_| Ok(()))?;
        self.check_not_busy(JobKind::RecordingsAdd)?;
        if paths.is_empty() {
            return Err(ApiError::invalid("Choose at least one recording."));
        }
        self.start_job(JobKind::RecordingsAdd, move |core, ctx| {
            let done = core.run_recordings_add(ctx, &paths);
            core.emit("recordings-add-done", &done);
        })
    }

    fn run_recordings_add(&self, ctx: &JobCtx, paths: &[String]) -> RecordingsAddDone {
        let fail = |error: ApiError| RecordingsAddDone {
            job: ctx.id.clone(),
            added: Vec::new(),
            already_present: 0,
            skipped: Vec::new(),
            needs_time_check: 0,
            error: Some(error),
        };
        let progress = |done: usize, total: usize, current: Option<String>| {
            self.emit(
                "recordings-add-progress",
                &RecordingsAddProgress {
                    job: ctx.id.clone(),
                    done: done as u64,
                    total: total as u64,
                    current,
                },
            );
        };
        let tz = parse_tz(&self.settings().default_timezone).unwrap_or(chrono_tz::UTC);
        let chosen: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let (files, skipped_paths) = ingest_recordings::scan_paths(&chosen);
        let mut skipped: Vec<SkippedFile> = skipped_paths
            .into_iter()
            .map(|s| SkippedFile {
                path: s.path.display().to_string(),
                reason: s.reason,
            })
            .collect();
        let total = files.len();
        let mut items = Vec::new();
        let mut hashed = Vec::new();
        for (i, f) in files.iter().enumerate() {
            if ctx.cancelled() {
                return fail(ApiError::cancelled(
                    "Stopped. None of these recordings were added.",
                ));
            }
            let name = f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.path.display().to_string());
            progress(i, total, Some(name.clone()));
            let unreadable = |skipped: &mut Vec<SkippedFile>| {
                skipped.push(SkippedFile {
                    path: f.path.display().to_string(),
                    reason: format!("{name} could not be read as a recording."),
                })
            };
            let Ok(facts) = ingest_recordings::file_facts(&f.path, tz) else {
                unreadable(&mut skipped);
                continue;
            };
            let Ok(h) = vault_core::hash::hash_file(&f.path, f.path.display().to_string()) else {
                unreadable(&mut skipped);
                continue;
            };
            let extension = f
                .path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase());
            let title = f
                .path
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            items.push(vault_core::NewRecording {
                sha256: h.sha256.clone(),
                file_name: name.clone(),
                extension,
                size_bytes: h.size_bytes,
                origin: RecordingOrigin::File,
                title,
                recorded_utc: facts.time.utc,
                time_source: facts.time.source.as_str().to_string(),
                time_note: facts.time.note.clone(),
                needs_time_check: facts.time.needs_check,
                duration_ms: facts.duration_ms,
                recently_deleted: false,
                source_row_json: None,
                bytes_path: f.path.clone(),
                source_path: f.path.display().to_string(),
            });
            hashed.push(h);
        }
        progress(total, total, None);
        if items.is_empty() {
            let error = if skipped.is_empty() {
                Some(ApiError::invalid(
                    "No recordings were found there. Choose audio files such as .m4a, .mp3 or \
                     .wav, or a folder that holds them.",
                ))
            } else {
                None
            };
            return RecordingsAddDone {
                job: ctx.id.clone(),
                added: Vec::new(),
                already_present: 0,
                skipped,
                needs_time_check: 0,
                error,
            };
        }
        let mut record = crate::sources::new_record(
            vault_core::SourceKind::RecordingFiles,
            chosen
                .first()
                .map(PathBuf::as_path)
                .unwrap_or(Path::new("")),
            None,
            hashed,
        );
        record.source_path = paths.join("; ");
        record.selection = Some(crate::util::plural(
            items.len() as u64,
            "recording file",
            "recording files",
        ));
        record.notes = skipped
            .iter()
            .map(|s| format!("Not added: {} ({})", s.path, s.reason))
            .collect();
        let saved = self.with_vault_mut(|open| {
            let s = open.vault.import_recordings(&record, &items)?;
            let mut added = Vec::new();
            for id in &s.added {
                let r = open.vault.recording(id)?;
                added.push(summary_in(&open.vault, &r)?);
            }
            Ok((s, added))
        });
        let (s, added) = match saved {
            Ok(x) => x,
            Err(e) => return fail(e),
        };
        skipped.extend(s.not_stored.into_iter().map(|(name, why)| SkippedFile {
            path: name.clone(),
            reason: format!("{name} was not added: {why}."),
        }));
        RecordingsAddDone {
            job: ctx.id.clone(),
            needs_time_check: added.iter().filter(|a| a.needs_time_check).count() as u64,
            added,
            already_present: s.already_present,
            skipped,
            error: None,
        }
    }

    /// Listens to one recording and saves the transcript and its speaker separation
    /// together (section 4.7).
    ///
    /// - `Ok(Ok(listened))`: saved.
    /// - `Ok(Err(failure))`: this recording could not be listened to; nothing saved.
    /// - `Err(error)`: stop the run (stopped, locked, the speech files would not work).
    pub fn listen_recording(
        &self,
        engine: &dyn SpeechEngine,
        speakers: Option<&dyn SpeakerEngine>,
        r: &Recording,
        cancel: &AtomicBool,
        on_phase: &mut dyn FnMut(ListenPhase),
        save: &mut SaveListening<'_>,
    ) -> ApiResult<Result<Listened, ListenFailure>> {
        let failure = |reason: String| ListenFailure {
            recording_id: r.id.clone(),
            title: r.title.clone(),
            reason,
        };
        let generation = self.generation();
        let locked = || {
            ApiError::new(
                ErrorCode::NoCaseOpen,
                "The case was locked, so listening stopped. The recordings finished before \
                 that are saved.",
            )
        };
        let stop = |e: ApiError| {
            if self.generation() != generation || e.code == ErrorCode::NoCaseOpen {
                locked()
            } else {
                e
            }
        };
        if too_long(r) {
            return Ok(Err(failure(listen_failure_words(
                &transcribe::TranscribeError::TooLong(transcribe::MAX_DURATION_SECS / 60),
            ))));
        }
        on_phase(ListenPhase::Listening);
        let bytes = match self.with_vault(|open| Ok(open.vault.read_blob(&r.sha256))) {
            Ok(Ok(b)) => b,
            Ok(Err(_)) => {
                return Ok(Err(failure(
                    "The stored copy of this recording could not be read. Use \"Check this \
                     case\" in Settings."
                        .into(),
                )));
            }
            Err(e) => return Err(stop(e)),
        };
        let ext = extension_of(r);
        let audio = match transcribe::decode_bytes(bytes, ext.as_deref(), cancel) {
            Ok(a) => a,
            Err(transcribe::TranscribeError::Cancelled) => {
                return Err(stop(ApiError::cancelled("Stopped.")));
            }
            Err(e) => return Ok(Err(failure(listen_failure_words(&e)))),
        };
        if audio.duration_ms() > transcribe::MAX_DURATION_SECS * 1000 {
            return Ok(Err(failure(listen_failure_words(
                &transcribe::TranscribeError::TooLong(transcribe::MAX_DURATION_SECS / 60),
            ))));
        }
        let (transcript, words) = match engine.transcribe_words(&audio, cancel) {
            Ok(x) => x,
            Err(
                e @ (transcribe::TranscribeError::Unsupported(_)
                | transcribe::TranscribeError::Decode(_)
                | transcribe::TranscribeError::TooLong(_)),
            ) => {
                return Ok(Err(failure(listen_failure_words(&e))));
            }
            Err(e) => return Err(stop(e.into())),
        };
        let mut separation = None;
        if let Some(sp) = speakers {
            if cancel.load(Ordering::SeqCst) {
                return Err(stop(ApiError::cancelled("Stopped.")));
            }
            on_phase(ListenPhase::Separating);
            match sp.diarize(&audio, cancel) {
                Ok(d) => {
                    let turns = transcribe::speakers::join_turns(
                        transcribe::speakers::split_turns(&transcript.segments, &words, &d.spans),
                    );
                    let voices = d
                        .voices
                        .iter()
                        .map(|v| (v.voice, v.speech_ms, v.centroid.clone()))
                        .collect();
                    separation = Some(transcribe::speakers::build_separation(
                        audio.duration_ms(),
                        d.spans,
                        voices,
                        turns,
                        transcribe::CLUSTER_THRESHOLD,
                        transcribe::MERGE_COSINE,
                    ));
                }
                Err(transcribe::TranscribeError::Cancelled) => {
                    return Err(stop(ApiError::cancelled("Stopped.")));
                }
                // Voices could not be told apart: the transcript is still saved.
                Err(_) => {}
            }
        }
        drop(audio);
        if self.generation() != generation {
            return Err(locked());
        }
        let ids = vault_core::SeparationIds {
            transcript_model_id: engine.model_id().to_string(),
            segmentation_id: SPEAKER_MODELS.segmentation_id.to_string(),
            embedding_id: SPEAKER_MODELS.embedding_id.to_string(),
            engine: transcribe::engine_name(),
        };
        let separated = separation.as_ref().is_some_and(|s| s.voices.len() >= 2);
        self.with_vault_mut(|open| {
            if self.generation() != generation {
                return Err(locked());
            }
            save(
                &mut open.vault,
                r,
                &transcript,
                separation.as_ref().map(|s| (s, &ids)),
            )
        })
        .map_err(stop)?;
        Ok(Ok(Listened { separated }))
    }

    /// The recordings a listening run takes: those chosen, else every one that needs it.
    pub fn recordings_to_listen(&self, ids: Option<&[String]>) -> ApiResult<Vec<Recording>> {
        let with_speakers = self.speakers_present();
        let model_id = self.speech_model_id();
        self.with_vault(|open| match ids {
            Some(ids) => ids.iter().map(|id| Ok(open.vault.recording(id)?)).collect(),
            None => Ok(open
                .vault
                .recordings_needing_listening(&model_id, with_speakers)?),
        })
    }

    /// `recordings_listen(ids)`: listens to recordings and tells their voices apart, now;
    /// events `recordings-listen-progress` and `recordings-listen-done`.
    pub fn recordings_listen(self: &Arc<Self>, ids: Option<Vec<String>>) -> ApiResult<JobStarted> {
        self.with_vault(|_| Ok(()))?;
        self.check_not_busy(JobKind::RecordingsListen)?;
        if !self.speech_model_present() {
            return Err(ApiError::new(
                ErrorCode::ModelMissing,
                "The speech files are not on this computer yet. Turn on \"Transcribe voice \
                 notes\" in Settings and download them first.",
            ));
        }
        let todo = self.recordings_to_listen(ids.as_deref())?;
        self.start_job(JobKind::RecordingsListen, move |core, ctx| {
            let done = core.run_recordings_listen(ctx, &todo);
            core.emit("recordings-listen-done", &done);
        })
    }

    fn run_recordings_listen(&self, ctx: &JobCtx, todo: &[Recording]) -> RecordingsListenDone {
        let mut done = RecordingsListenDone {
            job: ctx.id.clone(),
            listened: 0,
            separated: 0,
            awaiting_names: 0,
            failed: Vec::new(),
            error: None,
        };
        if todo.is_empty() {
            return done;
        }
        let engine = match self.load_speech_engine() {
            Ok(e) => e,
            Err(e) => {
                done.error = Some(e);
                return done;
            }
        };
        let speakers = match self.load_speaker_engine() {
            Ok(s) => s,
            Err(e) => {
                done.error = Some(e);
                return done;
            }
        };
        let speed = lock(&self.config)
            .overnight
            .speed
            .clone()
            .unwrap_or(case_review::DEFAULT_SPEED);
        let per_minute = speed.s_per_audio_minute
            + if speakers.is_some() {
                speed.s_per_separate_minute
            } else {
                0.0
            };
        let minutes = |r: &Recording| {
            r.duration_ms
                .map_or(1.0, |ms| (ms as f64 / 60_000.0).max(0.1))
        };
        let total = todo.len();
        for (i, r) in todo.iter().enumerate() {
            if ctx.cancelled() {
                done.error = Some(if self.is_unlocked() {
                    ApiError::cancelled(
                        "Stopped. The recordings listened to so far are saved; the rest will be \
                         listened to next time.",
                    )
                } else {
                    ApiError::new(
                        ErrorCode::NoCaseOpen,
                        "The case was locked, so listening stopped. The recordings finished \
                         before that are saved.",
                    )
                });
                break;
            }
            let left_s: f64 =
                todo[i..].iter().map(minutes).sum::<f64>() * per_minute + speed.speech_load_s;
            let low = (left_s / 60.0).ceil().max(1.0) as u64;
            let mut on_phase = |phase: ListenPhase| {
                self.emit(
                    "recordings-listen-progress",
                    &RecordingsListenProgress {
                        job: ctx.id.clone(),
                        index: i as u64 + 1,
                        total: total as u64,
                        title: r.title.clone(),
                        phase,
                        minutes_left: Some((low, (low * 3).div_ceil(2).max(low + 1))),
                    },
                );
            };
            match self.listen_recording(
                engine.as_ref(),
                speakers.as_deref(),
                r,
                &ctx.cancel,
                &mut on_phase,
                &mut save_listening_in_vault,
            ) {
                Ok(Ok(l)) => {
                    done.listened += 1;
                    if l.separated {
                        done.separated += 1;
                    }
                }
                Ok(Err(f)) => done.failed.push(f),
                Err(e) => {
                    done.error = Some(if e.code == ErrorCode::Cancelled {
                        ApiError::cancelled(
                            "Stopped. The recordings listened to so far are saved; the rest \
                             will be listened to next time.",
                        )
                    } else {
                        e
                    });
                    break;
                }
            }
        }
        drop(engine);
        drop(speakers);
        done.awaiting_names = self.speakers_pending().map(|c| c.len() as u64).unwrap_or(0);
        done
    }

    /// `recording_playback(id, force_windows)`: how the window plays this recording.
    pub fn recording_playback(&self, id: &str, force_windows: bool) -> ApiResult<PlaybackInfo> {
        let (r, bytes) = self.with_vault(|open| {
            let r = open.vault.recording(id)?;
            let bytes = if !force_windows && r.size_bytes <= ORIGINAL_PLAYBACK_MAX_BYTES {
                open.vault.read_blob(&r.sha256).ok()
            } else {
                None
            };
            Ok((r, bytes))
        })?;
        let ext = extension_of(&r);
        let mime = bytes.and_then(|b| {
            let head: Vec<u8> = b.iter().take(16).copied().collect();
            let codec = transcribe::probe_codec(b, ext.as_deref());
            original_mime(&head, codec)
        });
        let info = match mime {
            Some(m) => PlaybackInfo {
                mode: PlaybackMode::Original,
                mime: m.to_string(),
                duration_ms: r.duration_ms,
                window_ms: 0,
            },
            None => PlaybackInfo {
                mode: PlaybackMode::Windows,
                mime: "audio/wav".into(),
                duration_ms: r.duration_ms,
                window_ms: WINDOW_MS,
            },
        };
        lock(&self.transcribe.playback).insert(id.to_string(), info.mode);
        Ok(info)
    }

    /// The playback mode last chosen for a recording, if any.
    pub fn playback_mode(&self, id: &str) -> Option<PlaybackMode> {
        lock(&self.transcribe.playback).get(id).copied()
    }

    /// `recording_audio(id, window)`: the original file (when it may be played as is), else
    /// window `window` decoded to a 16 kHz WAV. Nothing is written to disk.
    pub fn recording_audio(&self, id: &str, window: u64, original: bool) -> ApiResult<Vec<u8>> {
        let r = self.with_vault(|open| Ok(open.vault.recording(id)?))?;
        if original {
            if r.size_bytes > ORIGINAL_PLAYBACK_MAX_BYTES {
                return Err(ApiError::invalid(
                    "This recording is too large to play in one piece; it plays in parts.",
                ));
            }
            return self.with_vault(|open| Ok(open.vault.read_blob(&r.sha256)?));
        }
        let start_ms = window
            .checked_mul(WINDOW_MS)
            .ok_or_else(|| ApiError::invalid("That part of the recording is past its end."))?;
        if let Some(ms) = r.duration_ms
            && start_ms >= ms.max(1)
        {
            return Err(ApiError::invalid(
                "That part of the recording is past its end.",
            ));
        }
        let reader = self.with_vault(|open| Ok(open.vault.open_blob_reader(&r.sha256)?))?;
        let ext = extension_of(&r);
        let audio = transcribe::decode_window_reader(
            reader,
            ext.as_deref(),
            start_ms,
            WINDOW_MS,
            &AtomicBool::new(false),
        )
        .map_err(|e| {
            ApiError::new(
                match e {
                    transcribe::TranscribeError::Unsupported(_) => ErrorCode::UnsupportedAudio,
                    _ => ErrorCode::Decode,
                },
                "This part of the recording could not be played. The recording itself is safe \
                 in your case.",
            )
        })?;
        Ok(transcribe::wav_bytes(&audio.samples))
    }
}

// ------------------------------------------------------------------ commands

type CoreState<'a> = State<'a, Arc<Core>>;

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

/// `recordings_list()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn recordings_list(core: CoreState<'_>) -> ApiResult<Vec<RecordingSummary>> {
    blocking(&core, |c| c.recordings_list()).await
}

/// `recording_get(id)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn recording_get(core: CoreState<'_>, id: String) -> ApiResult<RecordingDetail> {
    blocking(&core, move |c| c.recording_get(&id)).await
}

/// `recording_set_time(id, recorded_utc, confirm)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn recording_set_time(
    core: CoreState<'_>,
    id: String,
    recorded_utc: Option<DateTime<Utc>>,
    confirm: Option<bool>,
) -> ApiResult<RecordingSummary> {
    blocking(&core, move |c| {
        c.recording_set_time(&id, recorded_utc, confirm.unwrap_or(false))
    })
    .await
}

/// `speakers_pending()`.
#[tauri::command(rename_all = "snake_case")]
pub async fn speakers_pending(core: CoreState<'_>) -> ApiResult<Vec<SpeakerCard>> {
    blocking(&core, |c| c.speakers_pending()).await
}

/// `speaker_card(recording_id)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn speaker_card(core: CoreState<'_>, recording_id: String) -> ApiResult<SpeakerCard> {
    blocking(&core, move |c| c.speaker_card(&recording_id)).await
}

/// `speaker_decide(recording_id, voice, choice, via_suggestion)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn speaker_decide(
    core: CoreState<'_>,
    recording_id: String,
    voice: u32,
    choice: Option<SpeakerChoiceInput>,
    via_suggestion: bool,
) -> ApiResult<SpeakerCard> {
    blocking(&core, move |c| {
        c.speaker_decide(&recording_id, voice, choice, via_suggestion)
    })
    .await
}

/// `speaker_name_person(recording_id, voice, name)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn speaker_name_person(
    core: CoreState<'_>,
    recording_id: String,
    voice: u32,
    name: String,
) -> ApiResult<NamedPerson> {
    blocking(&core, move |c| {
        c.speaker_name_person(&recording_id, voice, &name)
    })
    .await
}

/// `person_remove(recording_id, handle_key)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn person_remove(
    core: CoreState<'_>,
    recording_id: String,
    handle_key: String,
) -> ApiResult<SpeakerCard> {
    blocking(&core, move |c| c.person_remove(&recording_id, &handle_key)).await
}

/// `person_rename(handle_key, name)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn person_rename(
    core: CoreState<'_>,
    handle_key: String,
    name: String,
) -> ApiResult<PersonChoice> {
    blocking(&core, move |c| c.person_rename(&handle_key, &name)).await
}

/// `source_recordings(session)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn source_recordings(
    core: CoreState<'_>,
    session: String,
) -> ApiResult<SourceRecordings> {
    blocking(&core, move |c| c.source_recordings(&session)).await
}

/// `recordings_add(paths)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn recordings_add(core: CoreState<'_>, paths: Vec<String>) -> ApiResult<JobStarted> {
    blocking(&core, move |c| c.recordings_add(paths)).await
}

/// `recordings_listen(ids)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn recordings_listen(
    core: CoreState<'_>,
    ids: Option<Vec<String>>,
) -> ApiResult<JobStarted> {
    blocking(&core, move |c| c.recordings_listen(ids)).await
}

/// `recording_playback(id, force_windows)`.
#[tauri::command(rename_all = "snake_case")]
pub async fn recording_playback(
    core: CoreState<'_>,
    id: String,
    force_windows: bool,
) -> ApiResult<PlaybackInfo> {
    blocking(&core, move |c| c.recording_playback(&id, force_windows)).await
}

/// `recording_audio(id, window)`: raw bytes (an `ArrayBuffer` in the window).
#[tauri::command(rename_all = "snake_case")]
pub async fn recording_audio(
    core: CoreState<'_>,
    id: String,
    window: u64,
) -> ApiResult<tauri::ipc::Response> {
    blocking(&core, move |c| {
        // The mode `recording_playback` chose for this recording (asked first if not yet).
        let mode = match c.playback_mode(&id) {
            Some(m) => m,
            None => c.recording_playback(&id, false)?.mode,
        };
        c.recording_audio(&id, window, mode == PlaybackMode::Original)
    })
    .await
    .map(tauri::ipc::Response::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use vault_core::{SeparationIds, Sha256Hex, VoicePrint};

    fn rec() -> Recording {
        Recording {
            id: "rec-1".into(),
            sha256: Sha256Hex("ab".repeat(32)),
            file_name: "Kitchen talk.m4a".into(),
            extension: Some("m4a".into()),
            size_bytes: 1_000,
            origin: RecordingOrigin::File,
            title: "Kitchen talk".into(),
            recorded_utc: Some(Utc.with_ymd_and_hms(2025, 3, 14, 22, 2, 0).unwrap()),
            time_source: "FileModified".into(),
            time_note: None,
            needs_time_check: true,
            time_set_by_user: None,
            time_confirmed: false,
            time_decided_utc: None,
            duration_ms: Some(60_000),
            recently_deleted: false,
            first_record_id: "record-1".into(),
            imported_utc: Utc.with_ymd_and_hms(2025, 3, 20, 12, 0, 0).unwrap(),
        }
    }

    fn sep(stale: bool) -> (SpeakerSeparation, SeparationMeta) {
        let v = |voice: u32, speech_ms: u64, c: Vec<f32>| SeparatedVoice {
            voice,
            speech_ms,
            centroid: c,
            clips: vec![(0, 2_000)],
        };
        (
            SpeakerSeparation {
                duration_ms: 60_000,
                voices: vec![v(1, 10_000, vec![1.0, 0.0]), v(2, 30_000, vec![0.0, 1.0])],
                spans: Vec::new(),
                turns: Vec::new(),
                cluster_threshold: 0.5,
                merge_cosine: 0.5,
            },
            SeparationMeta {
                ids: SeparationIds {
                    transcript_model_id: "parakeet-v3-int8".into(),
                    segmentation_id: "pyannote-segmentation-3.0".into(),
                    embedding_id: "campplus".into(),
                    engine: "sherpa-onnx 2.0.3".into(),
                },
                transcript_sha256: Sha256Hex("cd".repeat(32)),
                created_utc: Utc.with_ymd_and_hms(2025, 3, 20, 13, 0, 0).unwrap(),
                content_sha256: Sha256Hex("ef".repeat(32)),
                stale,
            },
        )
    }

    fn decided(voice: u32, choice: SpeakerChoice) -> SpeakerDecision {
        SpeakerDecision {
            voice,
            choice,
            via_suggestion: false,
            decided_utc: Utc.with_ymd_and_hms(2025, 3, 20, 15, 0, 0).unwrap(),
        }
    }

    fn alex() -> Vec<PersonChoice> {
        vec![PersonChoice {
            handle_key: "h-alex".into(),
            name: "Alex Example".into(),
            messages: 0,
            typed: false,
            recordings: 0,
        }]
    }

    #[test]
    fn the_summary_keeps_both_times_and_says_where_they_came_from() {
        let mut r = rec();
        let s = summary_of(&r, RecordingState::NotListened);
        assert_eq!(s.time_source, TimeSourceView::FileDate);
        assert!(s.needs_time_check);
        assert_eq!(
            s.time_source_words,
            "Time from the file's date on this computer"
        );
        let hers = Utc.with_ymd_and_hms(2025, 3, 13, 23, 30, 0).unwrap();
        r.time_set_by_user = Some(hers);
        let s = summary_of(&r, RecordingState::NotListened);
        assert_eq!(s.recorded_utc, Some(hers));
        assert_eq!(s.as_read_utc, r.recorded_utc);
        assert!(s.time_set_by_user && !s.needs_time_check);
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["origin"], "File");
        assert_eq!(json["state"], "NotListened");
    }

    #[test]
    fn states_follow_transcript_separation_and_names() {
        let (s, m) = sep(false);
        assert_eq!(state_of(false, None, &[]), RecordingState::NotListened);
        assert_eq!(state_of(true, None, &[]), RecordingState::Listened);
        assert_eq!(
            state_of(true, Some((&s, &m)), &[]),
            RecordingState::NeedsNames
        );
        let both = [
            decided(1, SpeakerChoice::Me),
            decided(2, SpeakerChoice::NotSure),
        ];
        assert_eq!(state_of(true, Some((&s, &m)), &both), RecordingState::Named);
        let (s2, m2) = sep(true);
        assert_eq!(
            state_of(true, Some((&s2, &m2)), &[]),
            RecordingState::Listened
        );
    }

    #[test]
    fn the_card_suggests_from_other_recordings_and_never_carries_prints() {
        let (s, m) = sep(false);
        let prints = vec![
            VoicePrint {
                who_key: "me".into(),
                embedding_id: "campplus".into(),
                embedding: vec![0.98, 0.05],
            },
            VoicePrint {
                who_key: "handle:h-alex".into(),
                embedding_id: "campplus".into(),
                embedding: vec![0.1, 0.99],
            },
        ];
        let card = build_speaker_card(
            summary_of(&rec(), RecordingState::NeedsNames),
            Some((&s, &m)),
            &[],
            &prints,
            alex(),
        );
        assert!(card.separated && !card.all_decided);
        assert_eq!(card.voices[0].voice, 2, "most speech first");
        assert_eq!(
            card.voices[0].suggestion.as_ref().unwrap().words,
            "Looks like Alex Example. Right?"
        );
        assert_eq!(
            card.voices[1].suggestion.as_ref().unwrap().words,
            "Looks like you. Right?"
        );
        let json = serde_json::to_string(&card).unwrap();
        assert!(!json.contains("centroid") && !json.contains("0.98"));

        // Decided voices carry her answer and no suggestion; a named person is not offered
        // for another voice.
        let card = build_speaker_card(
            summary_of(&rec(), RecordingState::NeedsNames),
            Some((&s, &m)),
            &[decided(
                1,
                SpeakerChoice::Person {
                    handle_key: "h-alex".into(),
                },
            )],
            &prints,
            alex(),
        );
        let v1 = card.voices.iter().find(|v| v.voice == 1).unwrap();
        assert_eq!(v1.label, "Alex Example");
        assert!(v1.suggestion.is_none());
        let v2 = card.voices.iter().find(|v| v.voice == 2).unwrap();
        assert!(
            v2.suggestion.is_none(),
            "Alex is taken; nothing else is close"
        );
        assert_eq!(v2.label, "Voice 2");
    }

    #[test]
    fn a_stale_separation_shows_no_voices() {
        let (s, m) = sep(true);
        let card = build_speaker_card(
            summary_of(&rec(), RecordingState::Listened),
            Some((&s, &m)),
            &[decided(1, SpeakerChoice::Me)],
            &[],
            alex(),
        );
        assert!(!card.separated && card.voices.is_empty());
    }

    #[test]
    fn someone_else_input_drops_blank_names() {
        let c: SpeakerChoice = SpeakerChoiceInput::SomeoneElse {
            name: Some("  ".into()),
        }
        .into();
        assert_eq!(c, SpeakerChoice::SomeoneElse { name: None });
        assert_eq!(
            voice_label(
                3,
                Some(&SpeakerChoiceView::SomeoneElse {
                    name: Some("Coach".into())
                })
            ),
            "Someone else: Coach"
        );
    }

    #[test]
    fn mp3_plays_as_the_original() {
        use transcribe::AudioCodec as C;
        assert_eq!(
            original_mime(b"ID3\x04\0\0", Some(C::Mp3)),
            Some("audio/mpeg")
        );
        assert_eq!(
            original_mime(&[0xFF, 0xFB, 0x90, 0x00], Some(C::Mp3)),
            Some("audio/mpeg")
        );
        assert_eq!(original_mime(b"not audio", Some(C::Mp3)), None);
    }
}
