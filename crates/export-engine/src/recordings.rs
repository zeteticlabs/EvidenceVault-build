//! Recorded conversations in an exhibit (docs/RECORDINGS.md section 5.3): the PDF section,
//! the custody entries, the chronology rows and the audio file names. Every block says where
//! the recorded time came from, every time; stale speaker labels are never printed; voice
//! fingerprints never leave the vault.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use serde_json::{Value, json};
use vault_core::{
    LabelledTurn, NameSince, Recording, RecordingOrigin, RecordingTurns, SeparationIds,
    SpeakerChoice, SpeakerDecision, time_source_words,
};

/// Printed above every recording's transcript.
pub const RECORDING_EXHIBIT_LINE: &str =
    "Machine-made transcript and speaker labels: check them against the audio.";
/// Printed instead of speaker labels when the recording was listened to again since its
/// voices were separated.
pub const STALE_SPEAKERS_LINE: &str = "Speaker labels are not shown because the recording was \
     listened to again; open it in the app to name the voices.";
/// Added to a time she has neither set nor confirmed when it needs a check.
pub const NOT_CHECKED_LINE: &str =
    "Not checked: this may be when the file was copied, not when it was recorded.";
/// The heading of a recording whose title is not printed (the default): a Voice Memos title
/// can be the place it was recorded, and a file name her own words.
pub const NEUTRAL_RECORDING_TITLE: &str = "Recorded conversation";
/// Characters of the transcript in a chronology row.
const CHRONOLOGY_EXCERPT_CHARS: usize = 300;

/// One recording of an exhibit, as the desktop gathers it from the vault.
#[derive(Clone, Debug)]
pub struct RecordingExhibit {
    pub recording: Recording,
    /// `Vault::recording_turns`; `None` when it was never listened to.
    pub turns: Option<RecordingTurns>,
    /// Display names of the people in the case, by handle key.
    pub person_names: BTreeMap<String, String>,
    /// The people she named herself by typing (`Vault::case_people_history`): every name each
    /// one had, oldest first. A voice decided before a rename prints the name she confirmed
    /// then; the custody record carries the whole history.
    pub typed_people: BTreeMap<String, Vec<NameSince>>,
    /// "Voice Memos in the iPhone backup of <device>" or "File added: <name>".
    pub source_words: String,
    pub source_record_id: String,
    pub source_paths: Vec<String>,
    /// `recordings/R-1 <name>` when the audio file is in the exhibit folder.
    pub audio_file_in_exhibit: Option<String>,
    /// The models of the current separation, when there is one.
    pub separation_ids: Option<SeparationIds>,
    /// Print the recording's own title and file name (off unless she turns it on). Off, the
    /// PDF and the chronology say "Recorded conversation" and the audio file is `R-n.<ext>`;
    /// the custody record keeps the title and file name either way.
    pub print_title: bool,
}

impl RecordingExhibit {
    /// The title as printed: hers when she chose to print titles, else
    /// [`NEUTRAL_RECORDING_TITLE`].
    pub fn printed_title(&self) -> &str {
        if self.print_title {
            &self.recording.title
        } else {
            NEUTRAL_RECORDING_TITLE
        }
    }
}

fn when(t: DateTime<Utc>, tz: Tz) -> String {
    format!(
        "{} ({} UTC)",
        t.with_timezone(&tz).format("%B %-d, %Y, %-I:%M %p %Z"),
        t.format("%H:%M")
    )
}

fn day(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz).format("%B %-d, %Y").to_string()
}

/// The recorded-time sentence, with where the time came from (section 5.3).
pub fn recording_time_words(r: &Recording, tz: Tz) -> String {
    let words = time_source_words(&r.time_source);
    let as_read = r
        .recorded_utc
        .map(|t| when(t, tz))
        .unwrap_or_else(|| "no time".into());
    let decided = r
        .time_decided_utc
        .map(|t| day(t, tz))
        .unwrap_or_else(|| "a date not recorded".into());
    if let Some(set) = r.time_set_by_user {
        return format!(
            "Recorded: {}. Time set by the case owner on {decided}; the file said {as_read} ({words}).",
            when(set, tz)
        );
    }
    let shown = r
        .recorded_utc
        .map(|t| when(t, tz))
        .unwrap_or_else(|| "time unknown".into());
    if r.time_confirmed {
        return format!("Recorded: {shown}. {words}, confirmed by the case owner on {decided}.");
    }
    if r.needs_time_check {
        let mut s = format!("Recorded: {shown}. {words}. {NOT_CHECKED_LINE}");
        if let Some(note) = r.time_note.as_deref().filter(|n| !n.trim().is_empty()) {
            s.push(' ');
            s.push_str(note.trim());
            if !note.trim().ends_with('.') {
                s.push('.');
            }
        }
        return s;
    }
    format!("Recorded: {shown}. {words}.")
}

/// A voice's name in the exhibit, or `None` when she has not named it.
fn voice_label(d: Option<&SpeakerDecision>, names: &BTreeMap<String, String>) -> Option<String> {
    match &d?.choice {
        SpeakerChoice::Me => Some("Case owner".into()),
        SpeakerChoice::Person { handle_key } => Some(
            names
                .get(handle_key)
                .cloned()
                .unwrap_or_else(|| handle_key.clone()),
        ),
        SpeakerChoice::SomeoneElse { name: Some(n) } if !n.trim().is_empty() => {
            Some(format!("Someone else: {}", n.trim()))
        }
        SpeakerChoice::SomeoneElse { .. } => Some("Someone else".into()),
        SpeakerChoice::NotSure => None,
    }
}

/// The key of the person she named herself that a decision names, if any.
fn typed_key<'a>(
    d: &'a SpeakerDecision,
    typed: &BTreeMap<String, Vec<NameSince>>,
) -> Option<&'a str> {
    match &d.choice {
        SpeakerChoice::Person { handle_key } if typed.contains_key(handle_key) => {
            Some(handle_key.as_str())
        }
        _ => None,
    }
}

/// Voices in order of first appearance with their decision.
fn voices(turns: &[LabelledTurn]) -> Vec<(u32, Option<&SpeakerDecision>)> {
    let mut seen = BTreeSet::new();
    turns
        .iter()
        .filter(|t| t.voice > 0 && seen.insert(t.voice))
        .map(|t| (t.voice, t.decision.as_ref()))
        .collect()
}

/// For a voice decided as a person she named herself and renamed since: the name she
/// confirmed then, and when the name was last changed after that.
fn name_then(
    d: &SpeakerDecision,
    typed: &BTreeMap<String, Vec<NameSince>>,
) -> Option<(String, DateTime<Utc>)> {
    let SpeakerChoice::Person { handle_key } = &d.choice else {
        return None;
    };
    let history = typed.get(handle_key)?;
    let then = history.iter().rev().find(|n| n.from_utc <= d.decided_utc)?;
    let now = history.last()?;
    (now.name != then.name && now.from_utc > d.decided_utc)
        .then(|| (then.name.clone(), now.from_utc))
}

/// "Voice 1: Alex Example (confirmed by the case owner on March 20, 2025)", one per voice. A
/// person she named herself and renamed after the decision also shows the name she confirmed:
/// "(confirmed by the case owner on March 20, 2025 as Alex Exmaple; name corrected on
/// December 3, 2026)".
pub fn speaker_key(
    rt: &RecordingTurns,
    names: &BTreeMap<String, String>,
    typed: &BTreeMap<String, Vec<NameSince>>,
    tz: Tz,
) -> Vec<String> {
    if !rt.separated {
        return Vec::new();
    }
    voices(&rt.turns)
        .into_iter()
        .map(|(v, d)| match (voice_label(d, names), d) {
            (Some(name), Some(d)) => {
                let how = if d.via_suggestion {
                    "suggested by voice matching, confirmed"
                } else {
                    "confirmed"
                };
                let renamed = name_then(d, typed)
                    .map(|(then, at)| format!(" as {then}; name corrected on {}", day(at, tz)))
                    .unwrap_or_default();
                format!(
                    "Voice {v}: {name} ({how} by the case owner on {}{renamed})",
                    day(d.decided_utc, tz)
                )
            }
            _ => format!("Voice {v}: not confirmed"),
        })
        .collect()
}

/// One printed turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecordingLineView {
    /// `m:ss` into the recording.
    pub at: String,
    /// The speaker's name or "Voice 2"; empty when voices are not shown.
    pub who: String,
    pub text: String,
}

/// One recording's block in the PDF.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecordingView {
    /// `R-1`, `R-2`, ...
    pub reference: String,
    pub title: String,
    pub time: String,
    /// Length, SHA-256 and source.
    pub details: Vec<String>,
    pub sha256: String,
    pub heading: String,
    /// `Transcript::notice()`, or a line saying it was not listened to.
    pub notice: String,
    pub speaker_key: Vec<String>,
    pub stale_line: Option<String>,
    pub lines: Vec<RecordingLineView>,
}

fn length_words(ms: Option<u64>) -> String {
    match ms {
        Some(ms) => {
            let s = ms / 1000;
            if s >= 3600 {
                format!("{} h {} min {} s", s / 3600, (s / 60) % 60, s % 60)
            } else {
                format!("{} min {} s", s / 60, s % 60)
            }
        }
        None => "not known".into(),
    }
}

/// The PDF block of recording number `n` (1-based).
pub fn recording_view(r: &RecordingExhibit, n: usize, tz: Tz) -> RecordingView {
    let rec = &r.recording;
    let mut details = vec![
        format!("Length: {}", length_words(rec.duration_ms)),
        format!("Source: {}", r.source_words),
    ];
    if let Some(f) = &r.audio_file_in_exhibit {
        details.push(format!("Audio file in this exhibit: {f}"));
    }
    let (notice, key, stale_line, lines) = match &r.turns {
        None => (
            "This recording has not been listened to on this computer; no transcript is shown."
                .to_string(),
            Vec::new(),
            None,
            Vec::new(),
        ),
        Some(rt) => {
            let names: BTreeMap<u32, Option<String>> = voices(&rt.turns)
                .into_iter()
                .map(|(v, d)| (v, voice_label(d, &r.person_names)))
                .collect();
            let lines = rt
                .turns
                .iter()
                .map(|t| RecordingLineView {
                    at: crate::view::clock(t.start_ms),
                    who: if rt.separated && t.voice > 0 {
                        names
                            .get(&t.voice)
                            .cloned()
                            .flatten()
                            .unwrap_or_else(|| format!("Voice {}", t.voice))
                    } else {
                        String::new()
                    },
                    text: t.text.trim().to_string(),
                })
                .collect();
            (
                rt.transcript.notice(),
                speaker_key(rt, &r.person_names, &r.typed_people, tz),
                rt.stale.then(|| STALE_SPEAKERS_LINE.to_string()),
                lines,
            )
        }
    };
    RecordingView {
        reference: format!("R-{n}"),
        title: r.printed_title().to_string(),
        time: recording_time_words(rec, tz),
        details,
        sha256: rec.sha256.to_string(),
        heading: RECORDING_EXHIBIT_LINE.to_string(),
        notice,
        speaker_key: key,
        stale_line,
        lines,
    }
}

/// The custody entry of one recording (format version 4). No voice fingerprints, ever.
pub fn recording_custody_json(r: &RecordingExhibit) -> Value {
    let rec = &r.recording;
    let transcript = r.turns.as_ref().map(|rt| {
        json!({
            "model_id": rt.transcript.model_id,
            "engine": rt.transcript.engine,
            "content_sha256": rt.transcript.content_sha256(),
            "incomplete": rt.transcript.incomplete,
            "notice": rt.transcript.notice(),
        })
    });
    let speakers = r.turns.as_ref().filter(|rt| rt.separated).map(|rt| {
        let voices: Vec<Value> = voices(&rt.turns)
            .into_iter()
            .map(|(v, d)| {
                json!({
                    "voice": v,
                    "label": voice_label(d, &r.person_names).unwrap_or_else(|| format!("Voice {v}")),
                    "decided_as": d.map(|d| match &d.choice {
                        SpeakerChoice::Me => "me".to_string(),
                        SpeakerChoice::Person { .. } => "person".to_string(),
                        SpeakerChoice::SomeoneElse { .. } => "someone_else".to_string(),
                        SpeakerChoice::NotSure => "not_sure".to_string(),
                    }),
                    "decided_utc": d.map(|d| d.decided_utc),
                    "via_suggestion": d.map(|d| d.via_suggestion),
                    // A person she named by typing on "Who is speaking?" (not a name from
                    // her messages): by the vault's table, never by the key's shape.
                    "name_typed_by_case_owner": d.map(|d| typed_key(d, &r.typed_people).is_some()),
                    // Every name that person had and from when (a rename changes the name on
                    // every recording; the audit log has the same events).
                    "name_history": d.and_then(|d| typed_key(d, &r.typed_people)).map(|k| {
                        r.typed_people[k]
                            .iter()
                            .map(|n| json!({ "name": n.name, "from_utc": n.from_utc }))
                            .collect::<Vec<_>>()
                    }),
                })
            })
            .collect();
        json!({
            "segmentation_id": r.separation_ids.as_ref().map(|i| i.segmentation_id.clone()),
            "embedding_id": r.separation_ids.as_ref().map(|i| i.embedding_id.clone()),
            "engine": r.separation_ids.as_ref().map(|i| i.engine.clone()),
            "content_sha256": rt.separation_sha256,
            "voices": voices,
        })
    });
    json!({
        "id": rec.id,
        "title": rec.title,
        "file_name": rec.file_name,
        "sha256": rec.sha256,
        "size_bytes": rec.size_bytes,
        "duration_ms": rec.duration_ms,
        "recorded_utc_as_read": rec.recorded_utc,
        "time_source": rec.time_source,
        "time_note": rec.time_note,
        "needs_time_check": rec.needs_time_check,
        "time_set_by_user_utc": rec.time_set_by_user,
        "time_confirmed_by_user": rec.time_confirmed,
        "origin": rec.origin.as_str(),
        "source_record_id": r.source_record_id,
        "source_paths": r.source_paths,
        "audio_file_in_exhibit": r.audio_file_in_exhibit,
        "transcript": transcript,
        "speakers": speakers,
        "exhibit_line": RECORDING_EXHIBIT_LINE,
    })
}

/// The chronology row's words for a recording: `(what, time words)`.
/// `what` = "Recorded conversation, 42 min: <title>. [Machine-made ...] <first 300 chars>"
/// (without ": <title>" unless she chose to print titles).
pub fn recording_chronology_text(r: &RecordingExhibit, tz: Tz) -> (String, String) {
    let rec = &r.recording;
    let minutes = rec
        .duration_ms
        .map(|ms| format!(", {} min", ms.div_ceil(60_000)))
        .unwrap_or_default();
    let mut what = if r.print_title {
        format!("Recorded conversation{minutes}: {}.", rec.title)
    } else {
        format!("Recorded conversation{minutes}.")
    };
    if let Some(rt) = &r.turns {
        let text: String = rt
            .turns
            .iter()
            .map(|t| t.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let mut excerpt: String = text.chars().take(CHRONOLOGY_EXCERPT_CHARS).collect();
        if text.chars().count() > CHRONOLOGY_EXCERPT_CHARS {
            excerpt.push('…');
        }
        what.push_str(&format!(
            " [{}] {excerpt}",
            RECORDING_EXHIBIT_LINE.trim_end_matches('.')
        ));
    }
    (what, recording_time_words(rec, tz))
}

/// Where recording `n`'s audio goes in the exhibit folder: `recordings/R-1 <file name>` when
/// `keep_name` (she chose to print titles), else `recordings/R-1.<ext>`; ` (2)`, ` (3)` ...
/// before the extension on a clash.
pub fn recording_audio_name(
    n: usize,
    file_name: &str,
    keep_name: bool,
    taken: &mut HashSet<String>,
) -> String {
    if !keep_name {
        let ext: String = file_name
            .rsplit_once('.')
            .filter(|(s, _)| !s.is_empty())
            .map(|(_, e)| e.chars().filter(char::is_ascii_alphanumeric).collect())
            .unwrap_or_default();
        let ext = if ext.is_empty() {
            String::new()
        } else {
            format!(".{ext}")
        };
        let mut k = 1;
        loop {
            let name = if k == 1 {
                format!("recordings/R-{n}{ext}")
            } else {
                format!("recordings/R-{n} ({k}){ext}")
            };
            if taken.insert(name.to_lowercase()) {
                return name;
            }
            k += 1;
        }
    }
    let safe: String = file_name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let (stem, ext) = match safe.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (safe.clone(), String::new()),
    };
    let mut k = 1;
    loop {
        let name = if k == 1 {
            format!("recordings/R-{n} {stem}{ext}")
        } else {
            format!("recordings/R-{n} {stem} ({k}){ext}")
        };
        if taken.insert(name.to_lowercase()) {
            return name;
        }
        k += 1;
    }
}

/// "Voice Memos in the iPhone backup of <device>" / "File added: <name>" ("A file added to the
/// case" when `print_name` is off: the name stays in the custody record).
pub fn recording_source_words(
    rec: &Recording,
    device_name: Option<&str>,
    print_name: bool,
) -> String {
    match rec.origin {
        RecordingOrigin::VoiceMemos => match device_name {
            Some(d) if !d.trim().is_empty() => format!("Voice Memos in the iPhone backup of {d}"),
            _ => "Voice Memos in an iPhone backup".into(),
        },
        RecordingOrigin::File if print_name => format!("File added: {}", rec.file_name),
        RecordingOrigin::File => "A file added to the case".into(),
    }
}
