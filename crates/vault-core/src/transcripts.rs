//! Machine transcripts of audio attachments (voice notes, audio messages, voice memos).
//!
//! A transcript is derived data: it is made on this computer from audio bytes the vault already
//! holds, and it never changes a raw row. It is keyed by the audio's SHA-256 and the id of the
//! model that made it, so the same voice note forwarded into two chats is transcribed once.
//! Its text goes into the `transcript_fts` index, so a timeline search finds words spoken in a
//! voice note and returns the message that carries the audio. Each save and delete is written to
//! the audit log with the new digest of the transcripts table (`transcript_digest`, kept apart
//! from the raw tables' `raw_digest`, so a transcript write never vouches for the raw tables),
//! and [`Vault::verify`] re-hashes every transcript.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::audit;
use crate::error::{Result, VaultError};
use crate::hash::sha256_bytes;
use crate::model::Sha256Hex;
use crate::timefmt::{fmt_ts, parse_ts};
use crate::vault::{Vault, check_sha256, last_recorded, to_i64, transcript_digest};

/// One timed piece of a transcript (about a sentence).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptSegment {
    /// Milliseconds from the start of the audio.
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// A machine transcript of one audio file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    /// The whole text.
    pub text: String,
    /// Spoken language as the engine reported it, if it did (e.g. `"en"`).
    pub language: Option<String>,
    pub segments: Vec<TranscriptSegment>,
    /// The engine and its version, e.g. `"sherpa-onnx 1.12.0"`.
    pub engine: String,
    /// The model's catalog id, e.g. `"parakeet-v3-int8"`.
    pub model_id: String,
    /// Length of the audio that was decoded.
    pub duration_ms: u64,
    pub created_utc: DateTime<Utc>,
    /// True when part of the recording could not be decoded (damaged packets were skipped, or
    /// less audio came out than the file declares), so some speech may be missing.
    #[serde(default)]
    pub incomplete: bool,
}

/// What every display or export of transcript text must show beside it (see
/// [`Transcript::notice`], which adds the model and engine).
pub const TRANSCRIPT_NOTICE: &str = "Machine transcript made on this computer; it may contain \
     errors and is not the original recording.";

/// Added to the notice of a transcript whose recording could not all be decoded.
pub const TRANSCRIPT_INCOMPLETE_NOTICE: &str =
    "Part of the recording could not be read, so some speech may be missing.";

impl Transcript {
    /// The notice to show with this transcript's text wherever it appears, e.g. "Machine
    /// transcript made on this computer by parakeet-v3-int8 (sherpa-onnx 2.0.3); it may contain
    /// errors and is not the original recording."
    pub fn notice(&self) -> String {
        let mut s = format!(
            "Machine transcript made on this computer by {} ({}); it may contain errors and \
             is not the original recording.",
            self.model_id, self.engine
        );
        if self.incomplete {
            s.push(' ');
            s.push_str(TRANSCRIPT_INCOMPLETE_NOTICE);
        }
        s
    }

    /// The SHA-256 the vault records for this transcript (`content_sha256`, of its JSON form).
    /// An exhibit's custody record carries it so the transcript can be matched to the vault's.
    pub fn content_sha256(&self) -> Sha256Hex {
        content_digest(self).unwrap_or_else(|_| sha256_bytes(b""))
    }
}

/// An audio attachment whose bytes the vault holds and that has no transcript yet. One entry
/// per distinct audio file (SHA-256), naming the first attachment that carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioAttachment {
    pub sha256: Sha256Hex,
    pub attachment_guid: String,
    pub message_guid: String,
    pub mime_type: Option<String>,
    pub uti: Option<String>,
    /// The attachment's file name (transfer name, else the last part of its device path).
    pub file_name: Option<String>,
    pub size_bytes: Option<u64>,
}

/// File extensions treated as audio (lowercase, no dot).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "opus", "ogg", "oga", "caf", "m4a", "mp3", "wav", "aac", "aif", "aiff", "flac",
];

/// Uniform type identifiers treated as audio (Apple attachments carry one).
pub const AUDIO_UTIS: &[&str] = &[
    "com.apple.coreaudio-format",
    "public.mpeg-4-audio",
    "com.apple.m4a-audio",
    "public.mp3",
    "public.aac-audio",
    "com.microsoft.waveform-audio",
    "public.aiff-audio",
    "public.aifc-audio",
    "org.xiph.opus",
    "org.xiph.ogg-audio",
    "org.xiph.flac",
    "public.audio",
];

/// SQL condition (attachments aliased `a`) for "this attachment is audio".
fn audio_condition() -> String {
    let utis = AUDIO_UTIS
        .iter()
        .map(|u| format!("'{u}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let ext = |col: &str| {
        AUDIO_EXTENSIONS
            .iter()
            .map(|e| format!("lower({col}) LIKE '%.{e}'"))
            .collect::<Vec<_>>()
            .join(" OR ")
    };
    format!(
        "(lower(a.mime_type) LIKE 'audio/%' OR a.uti IN ({utis}) OR {} OR {})",
        ext("a.transfer_name"),
        ext("a.device_path")
    )
}

/// The transcript JSON whose SHA-256 is stored in `content_sha256`.
fn content_digest(t: &Transcript) -> Result<Sha256Hex> {
    Ok(sha256_bytes(serde_json::to_string(t)?.as_bytes()))
}

const TRANSCRIPT_COLUMNS: &str = "t.text, t.language, t.segments_json, t.engine, t.model_id, \
     t.duration_ms, t.created_utc, t.incomplete";

fn transcript_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawTranscript> {
    Ok(RawTranscript {
        text: r.get(0)?,
        language: r.get(1)?,
        segments_json: r.get(2)?,
        engine: r.get(3)?,
        model_id: r.get(4)?,
        duration_ms: r.get(5)?,
        created_utc: r.get(6)?,
        incomplete: r.get(7)?,
    })
}

struct RawTranscript {
    text: String,
    language: Option<String>,
    segments_json: String,
    engine: String,
    model_id: String,
    duration_ms: i64,
    created_utc: String,
    incomplete: bool,
}

impl RawTranscript {
    fn into_transcript(self) -> Result<Transcript> {
        Ok(Transcript {
            text: self.text,
            language: self.language,
            segments: serde_json::from_str(&self.segments_json)?,
            engine: self.engine,
            model_id: self.model_id,
            duration_ms: u64::try_from(self.duration_ms)
                .map_err(|_| VaultError::Corrupt("negative transcript duration".into()))?,
            created_utc: parse_ts(&self.created_utc)?,
            incomplete: self.incomplete,
        })
    }
}

/// Result of re-hashing every transcript row.
pub(crate) struct TranscriptCheck {
    pub checked: u64,
    /// `<sha256>/<model id>` of rows that no longer hash to their recorded digest.
    pub altered: Vec<String>,
}

pub(crate) fn check_transcripts(conn: &Connection) -> Result<TranscriptCheck> {
    let mut out = TranscriptCheck {
        checked: 0,
        altered: Vec::new(),
    };
    let sql = format!(
        "SELECT {TRANSCRIPT_COLUMNS}, t.attachment_sha256, t.content_sha256 \
         FROM transcripts t ORDER BY t.id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            transcript_from_row(r)?,
            r.get::<_, String>(8)?,
            r.get::<_, String>(9)?,
        ))
    })?;
    for row in rows {
        let (raw, sha, recorded) = row?;
        out.checked += 1;
        let label = format!("{sha}/{}", raw.model_id);
        let intact = match raw.into_transcript() {
            Ok(t) => content_digest(&t)?.0 == recorded,
            Err(_) => false,
        };
        if !intact {
            out.altered.push(label);
        }
    }
    Ok(out)
}

pub(crate) fn transcript_matched_guids(
    conn: &Connection,
    text: &str,
) -> Result<std::collections::BTreeSet<String>> {
    let Some(fts) = crate::query::fts5_query_from_user(text) else {
        return Ok(Default::default());
    };
    let mut stmt = conn.prepare(
        "SELECT DISTINCT a.message_guid FROM attachments a
         JOIN transcripts t ON t.attachment_sha256 = a.sha256
         WHERE t.id IN (SELECT rowid FROM transcript_fts WHERE transcript_fts MATCH ?1)",
    )?;
    let guids = stmt
        .query_map([fts], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(guids)
}

/// Refuses a transcript write when the transcripts table no longer matches the digest the
/// audit log recorded after the last write to it: recording a new digest would hide the change.
fn check_transcripts_unchanged(conn: &Connection) -> Result<()> {
    let events = audit::all(conn)?;
    if let Some(recorded) = last_recorded(&events, "transcript_digest")
        && transcript_digest(conn)?.0 != recorded
    {
        return Err(VaultError::Corrupt(
            "the transcripts were changed outside this app since the last save; \
             nothing was written"
                .into(),
        ));
    }
    Ok(())
}

impl Vault {
    /// Saves the transcript of the audio whose bytes hash to `audio_sha256`. The vault must hold
    /// those bytes as an attachment. A transcript by the same model replaces the earlier one
    /// (the audit log records both). Raw rows are never changed.
    pub fn save_transcript(&mut self, audio_sha256: &Sha256Hex, t: &Transcript) -> Result<()> {
        let tx = self.conn.transaction()?;
        save_transcript_in(&tx, audio_sha256, t)?;
        tx.commit()?;
        Ok(())
    }
}

/// [`Vault::save_transcript`] inside the caller's transaction (recordings save a transcript
/// and its speaker separation together). Returns the transcript's `content_sha256`.
pub(crate) fn save_transcript_in(
    tx: &rusqlite::Transaction<'_>,
    audio_sha256: &Sha256Hex,
    t: &Transcript,
) -> Result<Sha256Hex> {
    {
        check_sha256(audio_sha256)?;
        if t.model_id.trim().is_empty() || t.engine.trim().is_empty() {
            return Err(VaultError::InvalidInput(
                "a transcript needs its engine and model id".into(),
            ));
        }
        let content = content_digest(t)?;
        let segments_json = serde_json::to_string(&t.segments)?;
        let duration = to_i64(t.duration_ms, "transcript duration")?;
        check_transcripts_unchanged(tx)?;
        // The audio may be an attachment's or a recording's.
        let held: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM attachments a JOIN blobs b ON b.sha256 = a.sha256
                            WHERE a.sha256 = ?1)
                 OR EXISTS (SELECT 1 FROM recordings r JOIN blobs b ON b.sha256 = r.sha256
                            WHERE r.sha256 = ?1)",
            [&audio_sha256.0],
            |r| r.get(0),
        )?;
        if !held {
            return Err(VaultError::InvalidInput(
                "the vault holds no attachment or recording with these audio bytes".into(),
            ));
        }
        let old: Option<i64> = tx
            .query_row(
                "SELECT id FROM transcripts WHERE attachment_sha256 = ?1 AND model_id = ?2",
                params![audio_sha256.0, t.model_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = old {
            tx.execute("DELETE FROM transcript_fts WHERE rowid = ?1", [id])?;
            tx.execute("DELETE FROM transcripts WHERE id = ?1", [id])?;
        }
        tx.execute(
            "INSERT INTO transcripts (attachment_sha256, model_id, text, language, segments_json,
                engine, duration_ms, created_utc, content_sha256, incomplete)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                audio_sha256.0,
                t.model_id,
                t.text,
                t.language,
                segments_json,
                t.engine,
                duration,
                fmt_ts(&t.created_utc),
                content.0,
                t.incomplete
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO transcript_fts (rowid, body) VALUES (?1, ?2)",
            params![id, t.text],
        )?;
        let digest = transcript_digest(tx)?;
        audit::append(
            tx,
            "transcript_saved",
            &json!({
                "attachment_sha256": audio_sha256.0,
                "model_id": t.model_id,
                "engine": t.engine,
                "content_sha256": content.0,
                "replaced": old.is_some(),
                "incomplete": t.incomplete,
                "transcript_digest": digest.0,
            }),
        )?;
        Ok(content)
    }
}

impl Vault {
    /// The newest transcript of the audio whose bytes hash to `audio_sha256`, if any.
    pub fn transcript_for(&self, audio_sha256: &Sha256Hex) -> Result<Option<Transcript>> {
        let sql = format!(
            "SELECT {TRANSCRIPT_COLUMNS} FROM transcripts t WHERE t.attachment_sha256 = ?1
             ORDER BY t.created_utc DESC, t.id DESC LIMIT 1"
        );
        self.conn
            .query_row(&sql, [&audio_sha256.0], transcript_from_row)
            .optional()?
            .map(RawTranscript::into_transcript)
            .transpose()
    }

    /// Deletes every transcript of the audio whose bytes hash to `audio_sha256`. Returns how
    /// many were deleted. The audio itself and its message are not touched.
    pub fn delete_transcript(&mut self, audio_sha256: &Sha256Hex) -> Result<u64> {
        check_sha256(audio_sha256)?;
        let tx = self.conn.transaction()?;
        check_transcripts_unchanged(&tx)?;
        let models: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT model_id FROM transcripts WHERE attachment_sha256 = ?1 ORDER BY model_id",
            )?;
            stmt.query_map([&audio_sha256.0], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        if models.is_empty() {
            return Ok(0);
        }
        tx.execute(
            "DELETE FROM transcript_fts WHERE rowid IN
                (SELECT id FROM transcripts WHERE attachment_sha256 = ?1)",
            [&audio_sha256.0],
        )?;
        let removed = tx.execute(
            "DELETE FROM transcripts WHERE attachment_sha256 = ?1",
            [&audio_sha256.0],
        )?;
        let digest = transcript_digest(&tx)?;
        audit::append(
            &tx,
            "transcript_deleted",
            &json!({
                "attachment_sha256": audio_sha256.0,
                "model_ids": models,
                "transcript_digest": digest.0,
            }),
        )?;
        tx.commit()?;
        Ok(u64::try_from(removed).unwrap_or(0))
    }

    /// GUIDs of messages that carry an audio attachment whose machine transcript matches this
    /// search text (same words syntax as [`crate::MessageQuery::text`]). Message and timeline
    /// searches include these messages; use this set to mark such a result as "matched in a
    /// machine transcript" and show [`TRANSCRIPT_NOTICE`], since the message itself may not
    /// contain the words. Empty when the text has nothing searchable in it.
    pub fn messages_matched_by_transcript(
        &self,
        text: &str,
    ) -> Result<std::collections::BTreeSet<String>> {
        transcript_matched_guids(&self.conn, text)
    }

    /// Audio attachments whose bytes the vault holds and that have no transcript yet (by any
    /// model), one per distinct SHA-256, oldest message first. "Audio" means an `audio/*` MIME
    /// type, one of [`AUDIO_UTIS`], or a file name ending in one of [`AUDIO_EXTENSIONS`].
    pub fn attachments_needing_transcripts(&self) -> Result<Vec<AudioAttachment>> {
        self.audio_rows(true)
    }

    /// Every audio attachment whose bytes the vault holds, transcribed or not, one per distinct
    /// SHA-256, oldest message first (same meaning of "audio" as
    /// [`Vault::attachments_needing_transcripts`]).
    pub fn audio_attachments(&self) -> Result<Vec<AudioAttachment>> {
        self.audio_rows(false)
    }

    fn audio_rows(&self, untranscribed_only: bool) -> Result<Vec<AudioAttachment>> {
        let untranscribed = if untranscribed_only {
            "AND NOT EXISTS (SELECT 1 FROM transcripts t WHERE t.attachment_sha256 = a.sha256)"
        } else {
            ""
        };
        let sql = format!(
            "SELECT a.sha256, a.guid, a.message_guid, a.mime_type, a.uti, a.transfer_name,
                    a.device_path, a.size_bytes
             FROM attachments a
             LEFT JOIN messages m ON m.guid = a.message_guid
             WHERE a.bytes_status = 'stored' AND a.sha256 IS NOT NULL
               AND EXISTS (SELECT 1 FROM blobs b WHERE b.sha256 = a.sha256)
               {untranscribed}
               AND {}
             ORDER BY m.sent_utc, m.id, a.guid",
            audio_condition()
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<i64>>(7)?,
            ))
        })?;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for row in rows {
            let (sha, guid, message_guid, mime_type, uti, transfer, device_path, size) = row?;
            if !seen.insert(sha.clone()) {
                continue;
            }
            let file_name = transfer.or_else(|| {
                device_path.and_then(|p| p.rsplit(['/', '\\']).next().map(str::to_string))
            });
            out.push(AudioAttachment {
                sha256: Sha256Hex(sha),
                attachment_guid: guid,
                message_guid,
                mime_type,
                uti,
                file_name,
                size_bytes: size.and_then(|n| u64::try_from(n).ok()),
            });
        }
        Ok(out)
    }
}
