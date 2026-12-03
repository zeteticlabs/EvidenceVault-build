//! Recorded conversations (docs/RECORDINGS.md section 3).
//!
//! - Raw rows: `recordings` (one per distinct audio file, its blob under the plaintext SHA-256)
//!   and `recording_sources` (every import that brought it). Never changed after import;
//!   digested as `recording_digest`, recorded in the audit log, kept apart from `raw_digest`.
//! - Derived: `speaker_separations` (who spoke when, made on this computer), newest replaces
//!   per recording; digested as `speaker_digest`. A separation names the transcript it was made
//!   with (`transcript_sha256`); when the recording is listened to again the old separation is
//!   removed in the same transaction, so a transcript and turns from different listens never
//!   sit side by side.
//! - Her decisions (overlays): `recording_times` (a corrected or confirmed time; the raw row
//!   keeps the time as read), `speaker_decisions` ("Who is speaking?") and `voice_prints` (the
//!   voice fingerprints of her `Me` / person choices, for suggestions). Not digested, but
//!   [`Vault::verify`] replays them from the hash-chained audit log and requires the tables to
//!   match exactly, because they decide who said what in an exhibit. Voice prints never appear
//!   in an audit event, export, log or error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::audit::{self, AuditEvent};
use crate::blobs::store_large_or_small;
use crate::config::BLOBS_DIR;
use crate::error::{Result, VaultError};
use crate::hash::sha256_bytes;
use crate::model::{ExtractionRecord, Sha256Hex};
use crate::timefmt::{fmt_ts, parse_opt_ts, parse_ts};
use crate::transcripts::{Transcript, save_transcript_in};
use crate::vault::{
    BlobOutcome, Vault, VerifyReport, check_sha256, last_recorded, raw_digest, recording_digest,
    speaker_digest, store_record, to_i64,
};

/// Where a recording came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RecordingOrigin {
    /// Voice Memos in an iPhone backup.
    VoiceMemos,
    /// A file she added from this computer.
    File,
}

impl RecordingOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            RecordingOrigin::VoiceMemos => "VoiceMemos",
            RecordingOrigin::File => "File",
        }
    }

    fn parse(s: &str) -> Result<RecordingOrigin> {
        match s {
            "VoiceMemos" => Ok(RecordingOrigin::VoiceMemos),
            "File" => Ok(RecordingOrigin::File),
            other => Err(VaultError::Corrupt(format!(
                "unknown recording origin {other:?}"
            ))),
        }
    }
}

/// Her words for where a recording's time came from (`recordings.time_source`, as written
/// by `ingest-recordings`' `TimeSource::as_str`), shared by the timeline, the PDF and the
/// chronology rows. Unknown labels read as "No recorded time".
pub fn time_source_words(time_source: &str) -> &'static str {
    match time_source {
        "VoiceMemosDb" => "Time from Voice Memos",
        "Mp4Header" => "Time from the recording file",
        "Tag" => "Time from the file's details",
        "FileName" => "Time read from the file name",
        "FileModified" => "Time from the file's date on this computer",
        _ => "No recorded time",
    }
}

/// One stored recording, with her time decision applied beside the time as read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    /// `rec-<uuid v4>`.
    pub id: String,
    /// Plaintext SHA-256 of the audio (its blob's name).
    pub sha256: Sha256Hex,
    /// The original file name.
    pub file_name: String,
    pub extension: Option<String>,
    pub size_bytes: u64,
    pub origin: RecordingOrigin,
    pub title: String,
    /// The recorded time as read at import (`None` when unknown).
    pub recorded_utc: Option<DateTime<Utc>>,
    /// Where that time came from (`TimeSource` name: `VoiceMemosDb`, `Mp4Header`, `Tag`,
    /// `FileName`, `FileModified`, `Unknown`).
    pub time_source: String,
    /// Her words about the time, e.g. "The file name says 2025-03-12 09:40 (case time)".
    pub time_note: Option<String>,
    /// True when the time as read should be checked (file date, unknown, or two sources
    /// that disagree).
    pub needs_time_check: bool,
    /// The time she set (from `recording_times`); `None` when she did not set one.
    pub time_set_by_user: Option<DateTime<Utc>>,
    /// True when she confirmed the time as read ("This time is right").
    pub time_confirmed: bool,
    /// When she set or confirmed the time.
    pub time_decided_utc: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    /// In Recently Deleted on the phone.
    pub recently_deleted: bool,
    pub first_record_id: String,
    pub imported_utc: DateTime<Utc>,
}

impl Recording {
    /// The time to show and sort by: hers when she set one, else as read.
    pub fn shown_utc(&self) -> Option<DateTime<Utc>> {
        self.time_set_by_user.or(self.recorded_utc)
    }

    /// True while the time as read still needs her check (she has neither set nor confirmed
    /// it).
    pub fn time_unchecked(&self) -> bool {
        self.needs_time_check && self.time_set_by_user.is_none() && !self.time_confirmed
    }
}

/// One recording to import (the raw columns), with the file its bytes are read from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewRecording {
    /// SHA-256 taken when the file was found; checked again while encrypting.
    pub sha256: Sha256Hex,
    pub file_name: String,
    pub extension: Option<String>,
    pub size_bytes: u64,
    pub origin: RecordingOrigin,
    pub title: String,
    pub recorded_utc: Option<DateTime<Utc>>,
    pub time_source: String,
    pub time_note: Option<String>,
    pub needs_time_check: bool,
    pub duration_ms: Option<u64>,
    pub recently_deleted: bool,
    /// The Voice Memos row as read (JSON), for recordings from a backup.
    pub source_row_json: Option<String>,
    /// The file holding the bytes (a work copy for backups, her file for added files).
    pub bytes_path: PathBuf,
    /// Backup `<domain>/<path>` or the file's path on this computer.
    pub source_path: String,
}

/// What [`Vault::import_recordings`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingImportSummary {
    pub record_id: String,
    /// Ids of recordings added, in input order.
    pub added: Vec<String>,
    /// Recordings whose bytes were already in the case (one more source row each).
    pub already_present: u64,
    /// Ids of the recordings already in the case, in input order.
    pub already_present_ids: Vec<String>,
    pub blobs_written: u64,
    /// File names not stored, with the reason in plain words (unreadable, changed while
    /// copying, too large).
    pub not_stored: Vec<(String, String)>,
}

/// Where a voice speaks, in milliseconds from the start of the recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceSpan {
    pub start_ms: u64,
    pub end_ms: u64,
    /// 1-based voice number (0 = "one voice": no separation).
    pub voice: u32,
}

/// One turn of the transcript, spoken by one voice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerTurn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub voice: u32,
    pub text: String,
}

/// A voice the computer told apart in one recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeparatedVoice {
    pub voice: u32,
    pub speech_ms: u64,
    /// The voice's fingerprint (mean embedding). Never sent over IPC or exported.
    pub centroid: Vec<f32>,
    /// Clips to play in "Who is speaking?": `(start_ms, end_ms)`, best first.
    pub clips: Vec<(u64, u64)>,
}

/// Who spoke when in one recording, made on this computer from one transcript.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeakerSeparation {
    pub duration_ms: u64,
    /// Voices numbered 1.. in order of first appearance (after merging).
    pub voices: Vec<SeparatedVoice>,
    pub spans: Vec<VoiceSpan>,
    pub turns: Vec<SpeakerTurn>,
    pub cluster_threshold: f32,
    pub merge_cosine: f32,
}

/// Her answer for one voice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeakerChoice {
    Me,
    Person { handle_key: String },
    SomeoneElse { name: Option<String> },
    NotSure,
}

impl SpeakerChoice {
    /// `"me"` or `"handle:<key>"` for choices that store a voice print.
    pub fn who_key(&self) -> Option<String> {
        match self {
            SpeakerChoice::Me => Some("me".into()),
            SpeakerChoice::Person { handle_key } => Some(format!("handle:{handle_key}")),
            _ => None,
        }
    }
}

/// One of her "Who is speaking?" decisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerDecision {
    pub voice: u32,
    pub choice: SpeakerChoice,
    pub via_suggestion: bool,
    pub decided_utc: DateTime<Utc>,
}

/// A stored voice fingerprint (only inside the vault).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoicePrint {
    pub who_key: String,
    pub embedding_id: String,
    pub embedding: Vec<f32>,
}

/// The models a separation was made with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeparationIds {
    /// The speech model of the transcript the turns came from (`parakeet-v3-int8`).
    pub transcript_model_id: String,
    pub segmentation_id: String,
    pub embedding_id: String,
    /// `sherpa-onnx 2.0.3`.
    pub engine: String,
}

/// Bookkeeping of a stored separation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeparationMeta {
    pub ids: SeparationIds,
    /// `content_sha256` of the transcript the turns came from.
    pub transcript_sha256: Sha256Hex,
    pub created_utc: DateTime<Utc>,
    pub content_sha256: Sha256Hex,
    /// True when the recording's saved transcript is no longer the one the turns came from.
    pub stale: bool,
}

pub(crate) const RECORDING_COLUMNS: &str = "r.id, r.sha256, r.file_name, r.extension, r.size_bytes, \
     r.origin, r.title, r.recorded_utc, r.time_source, r.time_note, r.needs_time_check, \
     r.duration_ms, r.recently_deleted, r.first_record_id, r.imported_utc, rt.recorded_utc, \
     rt.confirmed_only, rt.set_utc";
pub(crate) const RECORDING_COLUMN_COUNT: usize = 18;
pub(crate) const RECORDING_FROM: &str =
    "recordings r LEFT JOIN recording_times rt ON rt.recording_id = r.id";
/// SQL for a recording's shown time (hers when set, else as read).
pub(crate) const RECORDING_SHOWN: &str = "COALESCE(rt.recorded_utc, r.recorded_utc)";

fn u64_of(n: Option<i64>, what: &str) -> Result<Option<u64>> {
    n.map(|n| u64::try_from(n).map_err(|_| VaultError::Corrupt(format!("negative {what}"))))
        .transpose()
}

pub(crate) fn recording_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRecording> {
    Ok(RawRecording {
        id: r.get(0)?,
        sha256: r.get(1)?,
        file_name: r.get(2)?,
        extension: r.get(3)?,
        size_bytes: r.get(4)?,
        origin: r.get(5)?,
        title: r.get(6)?,
        recorded_utc: r.get(7)?,
        time_source: r.get(8)?,
        time_note: r.get(9)?,
        needs_time_check: r.get(10)?,
        duration_ms: r.get(11)?,
        recently_deleted: r.get(12)?,
        first_record_id: r.get(13)?,
        imported_utc: r.get(14)?,
        her_utc: r.get(15)?,
        her_confirmed: r.get(16)?,
        her_set_utc: r.get(17)?,
    })
}

pub(crate) struct RawRecording {
    id: String,
    sha256: String,
    file_name: String,
    extension: Option<String>,
    size_bytes: i64,
    origin: String,
    title: String,
    recorded_utc: Option<String>,
    time_source: String,
    time_note: Option<String>,
    needs_time_check: bool,
    duration_ms: Option<i64>,
    recently_deleted: bool,
    first_record_id: String,
    imported_utc: String,
    her_utc: Option<String>,
    her_confirmed: Option<bool>,
    her_set_utc: Option<String>,
}

impl RawRecording {
    pub(crate) fn into_recording(self) -> Result<Recording> {
        let confirmed = self.her_confirmed.unwrap_or(false);
        let her = parse_opt_ts(self.her_utc)?;
        Ok(Recording {
            id: self.id,
            sha256: Sha256Hex(self.sha256),
            file_name: self.file_name,
            extension: self.extension,
            size_bytes: u64_of(Some(self.size_bytes), "recording size")?.unwrap_or(0),
            origin: RecordingOrigin::parse(&self.origin)?,
            title: self.title,
            recorded_utc: parse_opt_ts(self.recorded_utc)?,
            time_source: self.time_source,
            time_note: self.time_note,
            needs_time_check: self.needs_time_check,
            time_set_by_user: if confirmed { None } else { her },
            time_confirmed: confirmed,
            time_decided_utc: parse_opt_ts(self.her_set_utc)?,
            duration_ms: u64_of(self.duration_ms, "recording length")?,
            recently_deleted: self.recently_deleted,
            first_record_id: self.first_record_id,
            imported_utc: parse_ts(&self.imported_utc)?,
        })
    }
}

/// Refuses a write when `key`'s tables no longer match the digest the audit log recorded after
/// the last write to them: recording a new digest would hide the change.
fn check_unchanged(
    conn: &Connection,
    key: &str,
    current: fn(&Connection) -> Result<Sha256Hex>,
    what: &str,
) -> Result<()> {
    let events = audit::all(conn)?;
    if let Some(recorded) = last_recorded(&events, key)
        && current(conn)?.0 != recorded
    {
        return Err(VaultError::Corrupt(format!(
            "the {what} were changed outside this app since the last save; nothing was written"
        )));
    }
    Ok(())
}

fn separation_digest(json: &str) -> Sha256Hex {
    sha256_bytes(json.as_bytes())
}

/// The saved transcript's `content_sha256` for audio `sha` (the newest), if any.
fn current_transcript_sha(conn: &Connection, sha: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT content_sha256 FROM transcripts WHERE attachment_sha256 = ?1
             ORDER BY created_utc DESC, id DESC LIMIT 1",
            [sha],
            |r| r.get(0),
        )
        .optional()?)
}

fn recording_sha(conn: &Connection, id: &str) -> Result<String> {
    conn.query_row("SELECT sha256 FROM recordings WHERE id = ?1", [id], |r| {
        r.get(0)
    })
    .optional()?
    .ok_or_else(|| VaultError::NotFound(format!("recording {id}")))
}

fn embedding_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn embedding_from_bytes(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// Removes every decision and voice print of a recording; audits `speaker_decisions_cleared`
/// when there was anything to remove.
fn clear_decisions(tx: &Transaction<'_>, recording_id: &str) -> Result<()> {
    let decisions = tx.execute(
        "DELETE FROM speaker_decisions WHERE recording_id = ?1",
        [recording_id],
    )?;
    let prints = tx.execute(
        "DELETE FROM voice_prints WHERE recording_id = ?1",
        [recording_id],
    )?;
    if decisions + prints > 0 {
        audit::append(
            tx,
            "speaker_decisions_cleared",
            &json!({ "recording_id": recording_id, "count": decisions }),
        )?;
    }
    Ok(())
}

/// Saves a separation inside the caller's transaction (it must already have checked the
/// speaker digest). Clears the recording's decisions and prints: voice numbers may change.
fn save_separation_in(
    tx: &Transaction<'_>,
    recording_id: &str,
    sep: &SpeakerSeparation,
    transcript_sha256: &Sha256Hex,
    ids: &SeparationIds,
) -> Result<Sha256Hex> {
    let sha = recording_sha(tx, recording_id)?;
    if current_transcript_sha(tx, &sha)?.as_deref() != Some(transcript_sha256.0.as_str()) {
        return Err(VaultError::Corrupt(
            "this speaker separation was made from a transcript that is not the recording's \
             saved one; nothing was written"
                .into(),
        ));
    }
    let json = serde_json::to_string(sep)?;
    let content = separation_digest(&json);
    tx.execute(
        "DELETE FROM speaker_separations WHERE recording_id = ?1",
        [recording_id],
    )?;
    tx.execute(
        "INSERT INTO speaker_separations (recording_id, transcript_model_id, transcript_sha256,
            segmentation_id, embedding_id, engine, separation_json, created_utc, content_sha256)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            recording_id,
            ids.transcript_model_id,
            transcript_sha256.0,
            ids.segmentation_id,
            ids.embedding_id,
            ids.engine,
            json,
            fmt_ts(&Utc::now()),
            content.0
        ],
    )?;
    clear_decisions(tx, recording_id)?;
    let digest = speaker_digest(tx)?;
    audit::append(
        tx,
        "speakers_saved",
        &json!({
            "recording_id": recording_id,
            "content_sha256": content.0,
            "transcript_sha256": transcript_sha256.0,
            "voices": sep.voices.len(),
            "speaker_digest": digest.0,
        }),
    )?;
    Ok(content)
}

impl Vault {
    /// Imports recordings under one custody record, in one transaction. Each file's SHA-256 is
    /// checked while it is encrypted into a blob (whole up to 256 MiB, streamed above). A
    /// recording whose bytes are already in the case is not added again: its source path is
    /// added as one more `recording_sources` row. Refused when the recording tables no longer
    /// match the last recorded `recording_digest`.
    pub fn import_recordings(
        &mut self,
        rec: &ExtractionRecord,
        items: &[NewRecording],
    ) -> Result<RecordingImportSummary> {
        let blobs_dir = self.dir.join(BLOBS_DIR);
        let tx = self.conn.transaction()?;
        check_unchanged(&tx, "recording_digest", recording_digest, "recordings")?;
        let now = fmt_ts(&Utc::now());
        let (_, record_json) = store_record(&tx, rec, &now)?;
        let mut s = RecordingImportSummary {
            record_id: rec.id.clone(),
            ..Default::default()
        };
        for item in items {
            check_sha256(&item.sha256)?;
            if item.file_name.trim().is_empty() {
                return Err(VaultError::InvalidInput(
                    "a recording needs its file name".into(),
                ));
            }
            let existing: Option<String> = tx
                .query_row(
                    "SELECT id FROM recordings WHERE sha256 = ?1",
                    [&item.sha256.0],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                tx.execute(
                    "INSERT OR IGNORE INTO recording_sources (recording_id, record_id, source_path)
                     VALUES (?1, ?2, ?3)",
                    params![id, rec.id, item.source_path],
                )?;
                s.already_present += 1;
                s.already_present_ids.push(id);
                continue;
            }
            match store_large_or_small(
                &tx,
                &blobs_dir,
                &self.blob_key,
                &item.bytes_path,
                &item.sha256,
            )? {
                BlobOutcome::Stored { new, .. } => {
                    if new {
                        s.blobs_written += 1;
                    }
                }
                BlobOutcome::Mismatch { .. } => {
                    s.not_stored.push((
                        item.file_name.clone(),
                        "the file changed while it was being copied".into(),
                    ));
                    continue;
                }
                BlobOutcome::Unreadable(why) => {
                    let reason = if why == "too large to copy" {
                        why
                    } else {
                        "the file could not be read".to_string()
                    };
                    s.not_stored.push((item.file_name.clone(), reason));
                    continue;
                }
            }
            let id = format!("rec-{}", uuid::Uuid::new_v4());
            tx.execute(
                "INSERT INTO recordings (id, sha256, file_name, extension, size_bytes, origin,
                    title, recorded_utc, time_source, time_note, needs_time_check, duration_ms,
                    recently_deleted, source_row_json, first_record_id, imported_utc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    id,
                    item.sha256.0,
                    item.file_name,
                    item.extension,
                    to_i64(item.size_bytes, "recording size")?,
                    item.origin.as_str(),
                    item.title,
                    item.recorded_utc.as_ref().map(fmt_ts),
                    item.time_source,
                    item.time_note,
                    item.needs_time_check,
                    item.duration_ms
                        .map(|d| to_i64(d, "recording length"))
                        .transpose()?,
                    item.recently_deleted,
                    item.source_row_json,
                    rec.id,
                    now
                ],
            )?;
            tx.execute(
                "INSERT INTO recording_sources (recording_id, record_id, source_path)
                 VALUES (?1, ?2, ?3)",
                params![id, rec.id, item.source_path],
            )?;
            audit::append(
                &tx,
                "recording_imported",
                &json!({ "recording_id": id, "sha256": item.sha256.0, "record_id": rec.id }),
            )?;
            s.added.push(id);
        }
        let recordings = recording_digest(&tx)?;
        let raw = raw_digest(&tx)?;
        audit::append(
            &tx,
            "recordings_saved",
            &json!({
                "record_id": rec.id,
                "record_json_sha256": sha256_bytes(record_json.as_bytes()).0,
                "added": s.added.len(),
                "already_present": s.already_present,
                "not_stored": s.not_stored.len(),
                "recording_digest": recordings.0,
                "raw_digest": raw.0,
            }),
        )?;
        tx.commit()?;
        Ok(s)
    }

    /// Every recording, in shown-time order (unknown times last, in import order).
    pub fn recordings(&self) -> Result<Vec<Recording>> {
        let sql = format!(
            "SELECT {RECORDING_COLUMNS} FROM {RECORDING_FROM}
             ORDER BY {RECORDING_SHOWN} IS NULL, {RECORDING_SHOWN}, r.rowid"
        );
        self.query_recordings(&sql, [])
    }

    pub(crate) fn query_recordings<P: rusqlite::Params>(
        &self,
        sql: &str,
        p: P,
    ) -> Result<Vec<Recording>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(p, recording_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?.into_recording()?);
        }
        Ok(out)
    }

    /// One recording, or [`VaultError::NotFound`].
    pub fn recording(&self, id: &str) -> Result<Recording> {
        let sql = format!("SELECT {RECORDING_COLUMNS} FROM {RECORDING_FROM} WHERE r.id = ?1");
        self.query_recordings(&sql, [id])?
            .pop()
            .ok_or_else(|| VaultError::NotFound(format!("recording {id}")))
    }

    /// The recording whose bytes hash to `sha256`, if any.
    pub fn recording_by_sha(&self, sha256: &Sha256Hex) -> Result<Option<Recording>> {
        let sql = format!("SELECT {RECORDING_COLUMNS} FROM {RECORDING_FROM} WHERE r.sha256 = ?1");
        Ok(self.query_recordings(&sql, [&sha256.0])?.pop())
    }

    /// Every place a recording came from: `(record id, source path)`, oldest import first.
    pub fn recording_sources(&self, id: &str) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.record_id, s.source_path FROM recording_sources s
             LEFT JOIN extraction_records e ON e.id = s.record_id
             WHERE s.recording_id = ?1 ORDER BY e.imported_at_utc, s.record_id, s.source_path",
        )?;
        let rows = stmt
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Recordings that need listening: no transcript by `model_id`, or (when the speaker files
    /// are here, `with_speakers`) no separation or a stale one.
    pub fn recordings_needing_listening(
        &self,
        model_id: &str,
        with_speakers: bool,
    ) -> Result<Vec<Recording>> {
        let mut out = Vec::new();
        for r in self.recordings()? {
            let has_transcript: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM transcripts
                                WHERE attachment_sha256 = ?1 AND model_id = ?2)",
                params![r.sha256.0, model_id],
                |row| row.get(0),
            )?;
            let needs = if !has_transcript {
                true
            } else if with_speakers {
                match self.separation(&r.id)? {
                    None => true,
                    Some((_, meta)) => meta.stale,
                }
            } else {
                false
            };
            if needs {
                out.push(r);
            }
        }
        Ok(out)
    }

    fn write_time(
        &mut self,
        id: &str,
        new_utc: DateTime<Utc>,
        confirmed_only: bool,
    ) -> Result<Recording> {
        let before = self.recording(id)?;
        if confirmed_only && before.recorded_utc.is_none() {
            return Err(VaultError::InvalidInput(
                "this recording has no time to confirm; set one instead".into(),
            ));
        }
        let tx = self.conn.transaction()?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT recorded_utc FROM recording_times WHERE recording_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let new_text = fmt_ts(&new_utc);
        tx.execute(
            "INSERT OR REPLACE INTO recording_times (recording_id, recorded_utc, confirmed_only, set_utc)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, new_text, confirmed_only, fmt_ts(&Utc::now())],
        )?;
        audit::append(
            &tx,
            "recording_time_set",
            &json!({
                "id": id,
                "as_read_utc": before.recorded_utc.as_ref().map(fmt_ts),
                "as_read_source": before.time_source,
                "previous_set_utc": previous,
                "new_utc": new_text,
                "confirmed_only": confirmed_only,
            }),
        )?;
        tx.commit()?;
        self.recording(id)
    }

    /// Her time for a recording. The raw row keeps the time as read; the audit log records
    /// both.
    pub fn set_recording_time(&mut self, id: &str, utc: DateTime<Utc>) -> Result<Recording> {
        self.write_time(id, utc, false)
    }

    /// "This time is right": stores the as-read time as confirmed.
    pub fn confirm_recording_time(&mut self, id: &str) -> Result<Recording> {
        let r = self.recording(id)?;
        let t = r.recorded_utc.ok_or_else(|| {
            VaultError::InvalidInput(
                "this recording has no time to confirm; set one instead".into(),
            )
        })?;
        self.write_time(id, t, true)
    }

    /// Removes her time (set or confirmed). A no-op without one writes nothing.
    pub fn clear_recording_time(&mut self, id: &str) -> Result<Recording> {
        self.recording(id)?;
        let tx = self.conn.transaction()?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT recorded_utc FROM recording_times WHERE recording_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(previous) = previous {
            tx.execute("DELETE FROM recording_times WHERE recording_id = ?1", [id])?;
            audit::append(
                &tx,
                "recording_time_cleared",
                &json!({ "id": id, "previous_set_utc": previous }),
            )?;
        }
        tx.commit()?;
        self.recording(id)
    }

    /// Saves a speaker separation of a recording, replacing an earlier one. `transcript_sha256`
    /// must be the recording's saved transcript. Clears the recording's decisions and voice
    /// prints (voice numbers may change).
    pub fn save_separation(
        &mut self,
        recording_id: &str,
        sep: &SpeakerSeparation,
        transcript_sha256: &Sha256Hex,
        ids: &SeparationIds,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        check_unchanged(&tx, "speaker_digest", speaker_digest, "speaker separations")?;
        save_separation_in(&tx, recording_id, sep, transcript_sha256, ids)?;
        tx.commit()?;
        Ok(())
    }

    /// Saves one listening of a recording in ONE transaction: the transcript, and either its
    /// new separation, or (none given: speaker files missing, separation failed or cancelled)
    /// the removal of an old separation, its decisions and prints when the transcript changed.
    pub fn save_listening(
        &mut self,
        recording_id: &str,
        t: &Transcript,
        separation: Option<(&SpeakerSeparation, &SeparationIds)>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        check_unchanged(&tx, "speaker_digest", speaker_digest, "speaker separations")?;
        let sha = Sha256Hex(recording_sha(&tx, recording_id)?);
        let content = save_transcript_in(&tx, &sha, t)?;
        match separation {
            Some((sep, ids)) => {
                save_separation_in(&tx, recording_id, sep, &content, ids)?;
            }
            None => {
                let old: Option<String> = tx
                    .query_row(
                        "SELECT transcript_sha256 FROM speaker_separations WHERE recording_id = ?1",
                        [recording_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if old.is_some_and(|o| o != content.0) {
                    tx.execute(
                        "DELETE FROM speaker_separations WHERE recording_id = ?1",
                        [recording_id],
                    )?;
                    clear_decisions(&tx, recording_id)?;
                    let digest = speaker_digest(&tx)?;
                    audit::append(
                        &tx,
                        "speakers_removed",
                        &json!({
                            "recording_id": recording_id,
                            "reason": "transcript_changed",
                            "speaker_digest": digest.0,
                        }),
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The stored separation of a recording, with its bookkeeping (`stale` when the saved
    /// transcript is no longer the one its turns came from).
    pub fn separation(
        &self,
        recording_id: &str,
    ) -> Result<Option<(SpeakerSeparation, SeparationMeta)>> {
        type Row = (
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
        );
        let row: Option<Row> = self
            .conn
            .query_row(
                "SELECT transcript_model_id, transcript_sha256, segmentation_id, embedding_id,
                        engine, separation_json, created_utc, content_sha256
                 FROM speaker_separations WHERE recording_id = ?1",
                [recording_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((model, tsha, seg, emb, engine, json, created, content)) = row else {
            return Ok(None);
        };
        let sha = recording_sha(&self.conn, recording_id)?;
        let stale = current_transcript_sha(&self.conn, &sha)?.as_deref() != Some(tsha.as_str());
        let sep: SpeakerSeparation = serde_json::from_str(&json)?;
        Ok(Some((
            sep,
            SeparationMeta {
                ids: SeparationIds {
                    transcript_model_id: model,
                    segmentation_id: seg,
                    embedding_id: emb,
                    engine,
                },
                transcript_sha256: Sha256Hex(tsha),
                created_utc: parse_ts(&created)?,
                content_sha256: Sha256Hex(content),
                stale,
            },
        )))
    }

    /// Records her answer for one voice (`None` undoes it). `Me` and a person also keep that
    /// voice's fingerprint as a voice print (inside the vault only); any other choice or an
    /// undo removes it. Returns the recording's decisions.
    pub fn decide_speaker(
        &mut self,
        recording_id: &str,
        voice: u32,
        choice: Option<SpeakerChoice>,
        via_suggestion: bool,
    ) -> Result<Vec<SpeakerDecision>> {
        let (sep, meta) = self.separation(recording_id)?.ok_or_else(|| {
            VaultError::InvalidInput("the voices of this recording are not told apart yet".into())
        })?;
        if meta.stale {
            return Err(VaultError::InvalidInput(
                "this recording was listened to again; its voices must be told apart again first"
                    .into(),
            ));
        }
        let Some(v) = sep.voices.iter().find(|v| v.voice == voice) else {
            return Err(VaultError::NotFound(format!(
                "voice {voice} in recording {recording_id}"
            )));
        };
        if let Some(SpeakerChoice::Person { handle_key }) = &choice {
            let known = self
                .conn
                .query_row("SELECT 1 FROM handles WHERE key = ?1", [handle_key], |_| {
                    Ok(())
                })
                .optional()?
                .is_some();
            if !known {
                return Err(VaultError::NotFound(format!("person {handle_key}")));
            }
        }
        if let Some(SpeakerChoice::SomeoneElse { name: Some(n) }) = &choice
            && n.chars().count() > 200
        {
            return Err(VaultError::InvalidInput("the name is too long".into()));
        }
        let tx = self.conn.transaction()?;
        let voice_i = i64::from(voice);
        match &choice {
            None => {
                let removed = tx.execute(
                    "DELETE FROM speaker_decisions WHERE recording_id = ?1 AND voice = ?2",
                    params![recording_id, voice_i],
                )?;
                tx.execute(
                    "DELETE FROM voice_prints WHERE recording_id = ?1 AND voice = ?2",
                    params![recording_id, voice_i],
                )?;
                if removed > 0 {
                    audit::append(
                        &tx,
                        "speaker_decision_undone",
                        &json!({ "recording_id": recording_id, "voice": voice }),
                    )?;
                }
            }
            Some(c) => {
                let now = Utc::now();
                tx.execute(
                    "INSERT OR REPLACE INTO speaker_decisions
                        (recording_id, voice, choice_json, via_suggestion, decided_utc)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        recording_id,
                        voice_i,
                        serde_json::to_string(c)?,
                        via_suggestion,
                        fmt_ts(&now)
                    ],
                )?;
                audit::append(
                    &tx,
                    "speaker_decided",
                    &json!({
                        "recording_id": recording_id,
                        "voice": voice,
                        "choice": c,
                        "via_suggestion": via_suggestion,
                    }),
                )?;
                tx.execute(
                    "DELETE FROM voice_prints WHERE recording_id = ?1 AND voice = ?2",
                    params![recording_id, voice_i],
                )?;
                if let Some(who) = c.who_key()
                    && !v.centroid.is_empty()
                {
                    tx.execute(
                        "INSERT INTO voice_prints (who_key, embedding_id, dim, embedding,
                            recording_id, voice, created_utc)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            who,
                            meta.ids.embedding_id,
                            i64::try_from(v.centroid.len()).unwrap_or(0),
                            embedding_bytes(&v.centroid),
                            recording_id,
                            voice_i,
                            fmt_ts(&now)
                        ],
                    )?;
                    // Never the vector itself.
                    audit::append(
                        &tx,
                        "voice_print_saved",
                        &json!({ "recording_id": recording_id, "voice": voice, "who_key": who }),
                    )?;
                }
            }
        }
        tx.commit()?;
        self.speaker_decisions(recording_id)
    }

    /// Her decisions for a recording, by voice.
    pub fn speaker_decisions(&self, recording_id: &str) -> Result<Vec<SpeakerDecision>> {
        let mut stmt = self.conn.prepare(
            "SELECT voice, choice_json, via_suggestion, decided_utc FROM speaker_decisions
             WHERE recording_id = ?1 ORDER BY voice",
        )?;
        let rows = stmt.query_map([recording_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (voice, choice, via, at) = row?;
            out.push(SpeakerDecision {
                voice: u32::try_from(voice)
                    .map_err(|_| VaultError::Corrupt("bad voice number".into()))?,
                choice: serde_json::from_str(&choice)?,
                via_suggestion: via,
                decided_utc: parse_ts(&at)?,
            });
        }
        Ok(out)
    }

    /// Voice prints made with `embedding_id` in every recording except `recording_id` (a
    /// recording never suggests from its own voices).
    pub fn voice_prints(&self, embedding_id: &str, recording_id: &str) -> Result<Vec<VoicePrint>> {
        let mut stmt = self.conn.prepare(
            "SELECT who_key, embedding_id, embedding FROM voice_prints
             WHERE embedding_id = ?1 AND recording_id <> ?2 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![embedding_id, recording_id], |r| {
                Ok(VoicePrint {
                    who_key: r.get(0)?,
                    embedding_id: r.get(1)?,
                    embedding: embedding_from_bytes(&r.get::<_, Vec<u8>>(2)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Ids of recordings whose saved transcript matches this search text (same syntax as
    /// message search).
    pub fn recordings_matched_by_transcript(&self, text: &str) -> Result<BTreeSet<String>> {
        recording_transcript_matches(&self.conn, text)
    }

    /// The turns of a recording as everything downstream (Ask, the overnight review,
    /// exhibits) reads them: the current separation's turns with her decision per voice, or,
    /// with no separation or a stale one, the transcript's segments as voice 0 without any
    /// speaker (stale labels are never shown). `None` when it has no transcript.
    pub fn recording_turns(&self, recording_id: &str) -> Result<Option<RecordingTurns>> {
        let rec = self.recording(recording_id)?;
        let Some(transcript) = self.transcript_for(&rec.sha256)? else {
            return Ok(None);
        };
        let sep = self.separation(recording_id)?;
        let (turns, separated, stale, separation_sha256) = match sep {
            Some((s, meta)) if !meta.stale => {
                let decisions: BTreeMap<u32, SpeakerDecision> = self
                    .speaker_decisions(recording_id)?
                    .into_iter()
                    .map(|d| (d.voice, d))
                    .collect();
                let turns = s
                    .turns
                    .iter()
                    .map(|t| LabelledTurn {
                        start_ms: t.start_ms,
                        end_ms: t.end_ms,
                        voice: t.voice,
                        text: t.text.clone(),
                        decision: decisions.get(&t.voice).cloned(),
                    })
                    .collect();
                (turns, true, false, Some(meta.content_sha256))
            }
            other => {
                let stale = other.is_some();
                let turns = transcript
                    .segments
                    .iter()
                    .filter(|s| !s.text.trim().is_empty())
                    .map(|s| LabelledTurn {
                        start_ms: s.start_ms,
                        end_ms: s.end_ms,
                        voice: 0,
                        text: s.text.trim().to_string(),
                        decision: None,
                    })
                    .collect();
                (turns, false, stale, None)
            }
        };
        Ok(Some(RecordingTurns {
            recording: rec,
            transcript,
            turns,
            separated,
            stale,
            separation_sha256,
        }))
    }
}

/// One turn with her decision for its voice (see [`Vault::recording_turns`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelledTurn {
    pub start_ms: u64,
    pub end_ms: u64,
    /// 0 = voices not separated.
    pub voice: u32,
    pub text: String,
    pub decision: Option<SpeakerDecision>,
}

impl LabelledTurn {
    /// `<recording id>@<start_ms>-<end_ms>`: how a turn is named everywhere.
    pub fn turn_id(&self, recording_id: &str) -> String {
        format!("{recording_id}@{}-{}", self.start_ms, self.end_ms)
    }

    /// True when she named this voice as herself or a person in the case (the only voices a
    /// quote or a flag may be attributed to).
    pub fn confirmed(&self) -> bool {
        self.decision.as_ref().is_some_and(|d| {
            matches!(
                d.choice,
                SpeakerChoice::Me
                    | SpeakerChoice::Person { .. }
                    | SpeakerChoice::SomeoneElse { .. }
            )
        })
    }
}

/// A recording's transcript as turns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingTurns {
    pub recording: Recording,
    pub transcript: Transcript,
    pub turns: Vec<LabelledTurn>,
    /// True when the turns come from a current separation.
    pub separated: bool,
    /// True when a separation exists but the recording was listened to again since.
    pub stale: bool,
    /// The current separation's `content_sha256`.
    pub separation_sha256: Option<Sha256Hex>,
}

/// Resolves a turn id (`<recording id>@<start_ms>-<end_ms>`) to the index of the turn that
/// overlaps most of that range, or `None` (the recording was listened to again: open it at
/// `start_ms`). Returns the parsed `(recording id, start_ms, end_ms)` too.
pub fn resolve_turn_id(
    id: &str,
    turns: &[LabelledTurn],
) -> Option<(String, u64, u64, Option<usize>)> {
    let (rec, range) = id.rsplit_once('@')?;
    let (a, b) = range.split_once('-')?;
    let (start, end) = (a.parse::<u64>().ok()?, b.parse::<u64>().ok()?);
    let best = turns
        .iter()
        .enumerate()
        .map(|(i, t)| (i, t.end_ms.min(end).saturating_sub(t.start_ms.max(start))))
        .filter(|(_, overlap)| *overlap > 0)
        .max_by_key(|(i, overlap)| (*overlap, std::cmp::Reverse(*i)))
        .map(|(i, _)| i);
    Some((rec.to_string(), start, end, best))
}

pub(crate) fn recording_transcript_matches(
    conn: &Connection,
    text: &str,
) -> Result<BTreeSet<String>> {
    let Some(fts) = crate::query::fts5_query_from_user(text) else {
        return Ok(BTreeSet::new());
    };
    let mut stmt = conn.prepare(
        "SELECT DISTINCT r.id FROM recordings r
         JOIN transcripts t ON t.attachment_sha256 = r.sha256
         WHERE t.id IN (SELECT rowid FROM transcript_fts WHERE transcript_fts MATCH ?1)",
    )?;
    let ids = stmt
        .query_map([fts], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Counts for the case overview: `(recordings, listened, awaiting names)`. Listened = has a
/// transcript; awaiting names = a current separation with a voice she has not answered for.
pub(crate) fn recording_counts(vault: &Vault) -> Result<(u64, u64, u64)> {
    let conn = &vault.conn;
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM recordings", [], |r| r.get(0))?;
    let listened: i64 = conn.query_row(
        "SELECT COUNT(*) FROM recordings r
         WHERE EXISTS (SELECT 1 FROM transcripts t WHERE t.attachment_sha256 = r.sha256)",
        [],
        |r| r.get(0),
    )?;
    let ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT recording_id FROM speaker_separations")?;
        stmt.query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let mut awaiting = 0u64;
    for id in ids {
        if let Some((sep, meta)) = vault.separation(&id)?
            && !meta.stale
        {
            let decided: BTreeSet<u32> = vault
                .speaker_decisions(&id)?
                .into_iter()
                .map(|d| d.voice)
                .collect();
            if sep.voices.iter().any(|v| !decided.contains(&v.voice)) {
                awaiting += 1;
            }
        }
    }
    Ok((
        u64::try_from(total).unwrap_or(0),
        u64::try_from(listened).unwrap_or(0),
        awaiting,
    ))
}

/// Her decisions as replayed from the audit log.
#[derive(Default)]
struct Replayed {
    /// (recording, voice) -> (choice JSON, via_suggestion)
    decisions: BTreeMap<(String, u32), (Json, bool)>,
    /// recording -> (recorded_utc text, confirmed_only)
    times: BTreeMap<String, (String, bool)>,
}

fn replay(events: &[AuditEvent]) -> Replayed {
    let mut out = Replayed::default();
    for e in events {
        let Ok(d) = serde_json::from_str::<Json>(&e.detail_json) else {
            continue;
        };
        let rec = |key: &str| d.get(key).and_then(Json::as_str).map(str::to_string);
        let voice = || {
            d.get("voice")
                .and_then(Json::as_u64)
                .and_then(|v| u32::try_from(v).ok())
        };
        match e.action.as_str() {
            "speaker_decided" => {
                if let (Some(r), Some(v), Some(choice)) =
                    (rec("recording_id"), voice(), d.get("choice"))
                {
                    let via = d
                        .get("via_suggestion")
                        .and_then(Json::as_bool)
                        .unwrap_or(false);
                    out.decisions.insert((r, v), (choice.clone(), via));
                }
            }
            "speaker_decision_undone" => {
                if let (Some(r), Some(v)) = (rec("recording_id"), voice()) {
                    out.decisions.remove(&(r, v));
                }
            }
            "speaker_decisions_cleared" | "speakers_removed" => {
                if let Some(r) = rec("recording_id") {
                    out.decisions.retain(|(id, _), _| id != &r);
                }
            }
            "recording_time_set" => {
                if let (Some(r), Some(t)) = (rec("id"), rec("new_utc")) {
                    let confirmed = d
                        .get("confirmed_only")
                        .and_then(Json::as_bool)
                        .unwrap_or(false);
                    out.times.insert(r, (t, confirmed));
                }
            }
            "recording_time_cleared" => {
                if let Some(r) = rec("id") {
                    out.times.remove(&r);
                }
            }
            _ => {}
        }
    }
    out
}

/// The recording part of [`Vault::verify`].
pub(crate) fn verify_recordings(
    conn: &Connection,
    events: &[AuditEvent],
    report: &mut VerifyReport,
) -> Result<()> {
    // Raw rows: each recording's blob must be listed.
    report.recordings_checked =
        u64::try_from(conn.query_row("SELECT COUNT(*) FROM recordings", [], |r| {
            r.get::<_, i64>(0)
        })?)
        .unwrap_or(0);
    let mut stmt = conn.prepare(
        "SELECT r.id FROM recordings r
         WHERE NOT EXISTS (SELECT 1 FROM blobs b WHERE b.sha256 = r.sha256) ORDER BY r.id",
    )?;
    report.recording_blobs_missing = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    report.recording_digest_matches = match last_recorded(events, "recording_digest") {
        Some(d) => Some(recording_digest(conn)?.0 == d),
        None => None,
    };

    // Derived separations: each row re-hashed; stale ones reported.
    let mut stmt = conn.prepare(
        "SELECT s.recording_id, s.separation_json, s.content_sha256, s.transcript_sha256, r.sha256
         FROM speaker_separations s LEFT JOIN recordings r ON r.id = s.recording_id
         ORDER BY s.recording_id",
    )?;
    let rows: Vec<(String, String, String, String, Option<String>)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (id, json, content, tsha, audio) in rows {
        report.speaker_rows_checked += 1;
        if separation_digest(&json).0 != content
            || serde_json::from_str::<SpeakerSeparation>(&json).is_err()
        {
            report.speaker_rows_altered.push(id.clone());
        }
        let current = match &audio {
            Some(a) => current_transcript_sha(conn, a)?,
            None => None,
        };
        if current.as_deref() != Some(tsha.as_str()) {
            report.speaker_separations_stale.push(id);
        }
    }
    report.speaker_digest_matches = match last_recorded(events, "speaker_digest") {
        Some(d) => Some(speaker_digest(conn)?.0 == d),
        None => None,
    };

    // Her decisions: the tables must equal the audit log's replay, both ways.
    let replayed = replay(events);
    let mut stmt = conn.prepare(
        "SELECT recording_id, voice, choice_json, via_suggestion FROM speaker_decisions",
    )?;
    let table: Vec<(String, i64, String, bool)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut bad_decisions: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<(String, u32)> = BTreeSet::new();
    for (rec, voice, choice, via) in &table {
        let Ok(v) = u32::try_from(*voice) else {
            bad_decisions.insert(rec.clone());
            continue;
        };
        let key = (rec.clone(), v);
        let parsed = serde_json::from_str::<Json>(choice).ok();
        match replayed.decisions.get(&key) {
            Some((c, w)) if Some(c) == parsed.as_ref() && w == via => {}
            _ => {
                bad_decisions.insert(rec.clone());
            }
        }
        seen.insert(key);
    }
    for key in replayed.decisions.keys() {
        if !seen.contains(key) {
            bad_decisions.insert(key.0.clone());
        }
    }
    // Voice prints follow from Me / person decisions.
    let mut stmt = conn.prepare("SELECT recording_id, voice, who_key FROM voice_prints")?;
    let prints: Vec<(String, i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (rec, voice, who) in prints {
        let expected = u32::try_from(voice)
            .ok()
            .and_then(|v| replayed.decisions.get(&(rec.clone(), v)))
            .and_then(|(c, _)| serde_json::from_value::<SpeakerChoice>(c.clone()).ok())
            .and_then(|c| c.who_key());
        if expected.as_deref() != Some(who.as_str()) {
            bad_decisions.insert(rec);
        }
    }
    report.speaker_decisions_mismatched = bad_decisions.into_iter().collect();

    let mut stmt =
        conn.prepare("SELECT recording_id, recorded_utc, confirmed_only FROM recording_times")?;
    let times: Vec<(String, String, bool)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut bad_times: BTreeSet<String> = BTreeSet::new();
    let mut seen_times = BTreeSet::new();
    for (rec, utc, confirmed) in times {
        match replayed.times.get(&rec) {
            Some((t, c)) if *t == utc && *c == confirmed => {}
            _ => {
                bad_times.insert(rec.clone());
            }
        }
        seen_times.insert(rec);
    }
    for rec in replayed.times.keys() {
        if !seen_times.contains(rec) {
            bad_times.insert(rec.clone());
        }
    }
    report.recording_times_mismatched = bad_times.into_iter().collect();
    Ok(())
}
