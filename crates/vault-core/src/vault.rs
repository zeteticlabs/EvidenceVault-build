//! The encrypted case vault: one folder per case.
//!
//! ```text
//! <case>/vault.json            description, KDF salt and parameters (no secrets)
//! <case>/vault.db              SQLCipher database (raw rows, overlay, audit log, FTS5 index)
//! <case>/blobs/<sha256>.bin    AES-256-GCM encrypted attachment and document bytes
//! ```

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, params};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::audit::{self, AuditEvent};
use crate::config::{
    BLOBS_DIR, FORMAT_NAME, FORMAT_VERSION, KdfConfig, VAULT_DB, VAULT_JSON, VaultConfig,
    write_atomic,
};
use crate::crypto::{self, KdfParams, Key32, VaultKeys};
use crate::error::{Result, VaultError};
use crate::hash::sha256_bytes;
use crate::model::{
    Attachment, Chat, EditVersion, ExtractionRecord, Handle, Message, MessageExtraction, Rendition,
    Service, Sha256Hex, SourceKind, Tapback,
};
use crate::query::{MessageFilter, MessageQuery};
use crate::schema::{
    SCHEMA, SCHEMA_VERSION, UPGRADE_1_TO_2, UPGRADE_2_TO_3, UPGRADE_3_TO_4, UPGRADE_4_TO_5,
    UPGRADE_5_TO_6, UPGRADE_6_TO_7,
};
use crate::timefmt::{fmt_ts, parse_opt_ts, parse_ts};

/// Built-in family-law tag presets (spec 5.3).
pub const TAG_PRESETS: [&str; 8] = [
    "Custody / Parenting Time",
    "Missed Exchange",
    "Disparagement / Alienation",
    "Financial / Assets",
    "Threats / Harassment",
    "Medical / School",
    "Contradiction",
    "Agreement / Promise",
];

/// Longest tag accepted, in characters.
const MAX_TAG_CHARS: usize = 200;

/// What one `import_extraction` call did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    /// `ExtractionRecord::id` of the imported run.
    pub record_id: String,
    /// False when this exact record had been imported before.
    pub record_added: bool,
    pub handles_added: u64,
    pub chats_added: u64,
    pub messages_added: u64,
    /// Messages already in the vault (same GUID, same chat); not duplicated.
    pub messages_already_present: u64,
    /// Of those, how many differed from the stored copy. The first copy stays the raw row;
    /// the new copy is kept beside it in `message_sources`.
    pub messages_changed: u64,
    pub attachments_added: u64,
    pub attachments_already_present: u64,
    /// New encrypted blobs written (originals and renditions).
    pub blobs_stored: u64,
    /// Attachments whose bytes were not in the source or could not be read.
    pub attachments_missing: u64,
    /// Attachments (or renditions) whose bytes did not match their recorded SHA-256; not stored.
    pub hash_mismatches: u64,
    /// The notes recorded for this import (also kept in the vault, see `Vault::import_notes`).
    pub notes: Vec<String>,
}

/// A note the vault wrote while importing (missing file, hash mismatch, changed message, ...).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportNote {
    pub id: i64,
    pub record_id: String,
    pub at_utc: DateTime<Utc>,
    pub message_guid: Option<String>,
    pub attachment_guid: Option<String>,
    /// The vault document the note is about, if any.
    #[serde(default)]
    pub document_id: Option<String>,
    pub note: String,
}

/// A private note the user attached to a message or document (overlay; never part of the raw
/// rows).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    /// The message GUID or document id the note is on.
    pub message_guid: String,
    pub body: String,
    pub created_at_utc: DateTime<Utc>,
}

/// Result of [`Vault::verify`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyReport {
    /// Blobs listed in the database.
    pub blobs_checked: u64,
    /// Blobs that decrypted and hashed to their name.
    pub blobs_ok: u64,
    /// Blobs that failed authentication or hashed to something else.
    pub blobs_bad: Vec<Sha256Hex>,
    /// Blobs listed in the database whose file is gone.
    pub blobs_missing: Vec<Sha256Hex>,
    pub audit_entries: u64,
    pub audit_chain_ok: bool,
    /// First audit sequence number whose hash or link does not check out.
    pub audit_first_bad_seq: Option<i64>,
    /// Messages re-built from their stored rows and hashed again.
    pub messages_checked: u64,
    /// GUIDs of messages whose stored row no longer hashes to the digest taken at import.
    pub messages_altered: Vec<String>,
    /// GUIDs of attachments that claim bytes (a SHA-256 or rendition SHA-256) the vault does
    /// not hold, or that say "stored" without a SHA-256.
    pub attachments_without_bytes: Vec<String>,
    /// Documents re-built from their stored rows and hashed again.
    #[serde(default)]
    pub documents_checked: u64,
    /// Ids of documents whose stored row no longer hashes to the digest taken at import.
    #[serde(default)]
    pub documents_altered: Vec<String>,
    /// Ids of documents that say their bytes are stored but whose blob the vault does not
    /// list, or that say otherwise but whose status is unknown.
    #[serde(default)]
    pub documents_without_bytes: Vec<String>,
    /// Transcripts re-hashed from their stored rows.
    #[serde(default)]
    pub transcripts_checked: u64,
    /// `<audio sha256>/<model id>` of transcripts whose stored row no longer hashes to the
    /// digest taken when it was saved.
    #[serde(default)]
    pub transcripts_altered: Vec<String>,
    /// Whether the raw tables (custody records, people, chats, messages, attachments,
    /// documents, blob list, import notes, case details) still match the digest the audit log
    /// recorded after the last write to them. `None` when the log holds no such digest (a vault
    /// written by an earlier version that has not been written to since). Also `Some(false)`
    /// when a schema upgrade found the raw tables already differing from the recorded digest,
    /// so an upgrade never turns a failing vault into a passing one.
    pub raw_digest_matches: Option<bool>,
    /// Whether the transcripts table still matches the digest the audit log recorded after the
    /// last transcript save or delete (or vault creation / upgrade). `None` when no such digest
    /// was recorded. Kept apart from `raw_digest_matches`, so a transcript write never records a
    /// new digest of the raw tables.
    #[serde(default)]
    pub transcript_digest_matches: Option<bool>,
    /// Derived overnight-review rows (document texts, answers, month notes, pattern
    /// candidates) re-hashed from their stored rows.
    #[serde(default)]
    pub review_rows_checked: u64,
    /// `<table>/<key>` of review rows that no longer hash to the digest taken when they were
    /// saved.
    #[serde(default)]
    pub review_rows_altered: Vec<String>,
    /// Whether the derived review tables still match the digest the audit log recorded after
    /// the last save to them (`review_digest`). `None` when no such digest was recorded.
    #[serde(default)]
    pub review_digest_matches: Option<bool>,
    /// Recordings (raw rows) checked for their blob.
    #[serde(default)]
    pub recordings_checked: u64,
    /// Ids of recordings whose blob the vault does not list.
    #[serde(default)]
    pub recording_blobs_missing: Vec<String>,
    /// Whether the recording tables still match the last recorded `recording_digest`.
    #[serde(default)]
    pub recording_digest_matches: Option<bool>,
    /// Speaker separations re-hashed from their stored rows.
    #[serde(default)]
    pub speaker_rows_checked: u64,
    /// Recording ids of separations that no longer hash to the digest taken when saved.
    #[serde(default)]
    pub speaker_rows_altered: Vec<String>,
    /// Whether `speaker_separations` still matches the last recorded `speaker_digest`.
    #[serde(default)]
    pub speaker_digest_matches: Option<bool>,
    /// Recording ids whose separation was made from a transcript that is no longer the saved
    /// one (listened to again). Reported, and their turns are never exported, but not part of
    /// [`VerifyReport::is_ok`]: listening again is a normal state.
    #[serde(default)]
    pub speaker_separations_stale: Vec<String>,
    /// Recording ids whose "Who is speaking?" decisions (or voice prints) do not match her
    /// decisions replayed from the audit log.
    #[serde(default)]
    pub speaker_decisions_mismatched: Vec<String>,
    /// Recording ids whose time corrections do not match the audit log.
    #[serde(default)]
    pub recording_times_mismatched: Vec<String>,
    /// People she named herself (`case_people`) checked against the audit log.
    #[serde(default)]
    pub case_people_checked: u64,
    /// Keys of people she named herself whose row does not match the audit log's replay of
    /// `case_person_added` / `case_person_renamed` (a changed name, an extra or missing row).
    #[serde(default)]
    pub case_people_mismatched: Vec<String>,
}

impl VerifyReport {
    /// True when every blob, message, attachment and document checked out, the raw tables match the
    /// audit log's digest, and the audit chain is intact.
    pub fn is_ok(&self) -> bool {
        self.blobs_bad.is_empty()
            && self.blobs_missing.is_empty()
            && self.audit_chain_ok
            && self.messages_altered.is_empty()
            && self.attachments_without_bytes.is_empty()
            && self.documents_altered.is_empty()
            && self.documents_without_bytes.is_empty()
            && self.transcripts_altered.is_empty()
            && self.raw_digest_matches != Some(false)
            && self.transcript_digest_matches != Some(false)
            && self.review_rows_altered.is_empty()
            && self.review_digest_matches != Some(false)
            && self.recording_blobs_missing.is_empty()
            && self.recording_digest_matches != Some(false)
            && self.speaker_rows_altered.is_empty()
            && self.speaker_digest_matches != Some(false)
            && self.speaker_decisions_mismatched.is_empty()
            && self.recording_times_mismatched.is_empty()
            && self.case_people_mismatched.is_empty()
    }
}

/// What [`Vault::destroy`] removed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DestroyReport {
    /// The vault folder.
    pub dir: PathBuf,
    /// The case name the vault carried.
    pub case_name: String,
    /// Encrypted blob files deleted.
    pub blobs_removed: u64,
    /// Other vault files deleted (`vault.db`, `vault.json`, ...), by name.
    pub files_removed: Vec<String>,
    /// Total size of everything deleted.
    pub bytes_removed: u64,
    /// True when the folder itself was removed (it held nothing else).
    pub folder_removed: bool,
    /// Files the vault did not create, left where they were.
    pub left_in_place: Vec<PathBuf>,
    /// What deletion does and does not guarantee, in plain words.
    pub note: String,
}

/// What the vault holds for an attachment's original file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttachmentBytes {
    /// The bytes are stored as an encrypted blob under the attachment's SHA-256.
    Stored,
    /// The message database names the file, but it was not in the source.
    NotInSource,
    /// The extracted file did not hash to the SHA-256 the extraction recorded; not stored.
    HashMismatch,
    /// The extracted file could not be read at import; not stored.
    Unreadable,
}

impl AttachmentBytes {
    fn as_str(self) -> &'static str {
        match self {
            AttachmentBytes::Stored => "stored",
            AttachmentBytes::NotInSource => "not_in_source",
            AttachmentBytes::HashMismatch => "hash_mismatch",
            AttachmentBytes::Unreadable => "unreadable",
        }
    }

    fn parse(s: &str) -> Result<AttachmentBytes> {
        Ok(match s {
            "stored" => AttachmentBytes::Stored,
            "not_in_source" => AttachmentBytes::NotInSource,
            "hash_mismatch" => AttachmentBytes::HashMismatch,
            "unreadable" => AttachmentBytes::Unreadable,
            other => {
                return Err(VaultError::Corrupt(format!(
                    "unknown attachment bytes status {other:?}"
                )));
            }
        })
    }

    /// The state in plain words, for exhibits.
    pub fn words(self) -> &'static str {
        match self {
            AttachmentBytes::Stored => "Stored in the vault",
            AttachmentBytes::NotInSource => "File not in source",
            AttachmentBytes::HashMismatch => {
                "File did not match its recorded SHA-256 when imported; not stored in the vault"
            }
            AttachmentBytes::Unreadable => {
                "File could not be read when imported; not stored in the vault"
            }
        }
    }
}

/// An open, unlocked case vault.
pub struct Vault {
    pub(crate) dir: PathBuf,
    pub(crate) config: VaultConfig,
    pub(crate) conn: Connection,
    pub(crate) blob_key: Key32,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault")
            .field("dir", &self.dir)
            .field("case_name", &self.config.case_name)
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// Creates a new vault in `dir` (which must not exist or be empty) with the default
    /// Argon2id cost (64 MiB, 3 passes).
    pub fn create(dir: &Path, case_name: &str, passphrase: &SecretString) -> Result<Vault> {
        Self::create_with_params(dir, case_name, passphrase, KdfParams::DEFAULT)
    }

    /// Like [`Vault::create`] with explicit KDF cost. Tests use
    /// [`KdfParams::INSECURE_FAST_FOR_TESTS`]; real cases should use the default.
    pub fn create_with_params(
        dir: &Path,
        case_name: &str,
        passphrase: &SecretString,
        params: KdfParams,
    ) -> Result<Vault> {
        if passphrase.expose_secret().is_empty() {
            return Err(VaultError::InvalidInput("the passphrase is empty".into()));
        }
        if dir.exists() {
            if !dir.is_dir() || fs::read_dir(dir)?.next().is_some() {
                return Err(VaultError::FolderNotEmpty(dir.to_path_buf()));
            }
        } else {
            fs::create_dir_all(dir)?;
        }
        fs::create_dir_all(dir.join(BLOBS_DIR))?;

        let salt = crypto::new_salt()?;
        let keys = crypto::derive_keys(passphrase.expose_secret().as_bytes(), &salt, params)?;
        let created = Utc::now();
        let config = VaultConfig {
            format: FORMAT_NAME.to_string(),
            format_version: FORMAT_VERSION,
            case_id: uuid::Uuid::new_v4().to_string(),
            case_name: case_name.to_string(),
            created_at_utc: created,
            kdf: KdfConfig {
                algorithm: "argon2id".into(),
                version: 0x13,
                params,
                salt_hex: hex::encode(salt),
            },
            database_cipher: "SQLCipher 4, raw 256-bit key = HKDF-SHA256(Argon2id key, info \"ios-evidence-vault/v1/sqlcipher\")".into(),
            blob_cipher: "AES-256-GCM, 96-bit random nonce per blob, AAD = plaintext SHA-256 hex, key = HKDF-SHA256(Argon2id key, info \"ios-evidence-vault/v1/blobs\")".into(),
        };
        config.save(dir)?;

        let mut conn = Connection::open(dir.join(VAULT_DB))?;
        apply_key(&conn, &keys.sqlcipher)?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let tx = conn.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(UPGRADE_2_TO_3)?;
        tx.execute_batch(UPGRADE_3_TO_4)?;
        tx.execute_batch(UPGRADE_4_TO_5)?;
        tx.execute_batch(UPGRADE_5_TO_6)?;
        tx.execute_batch(UPGRADE_6_TO_7)?;
        for (k, v) in [
            ("schema_version", SCHEMA_VERSION),
            ("case_id", config.case_id.as_str()),
            ("case_name", config.case_name.as_str()),
            ("created_at_utc", fmt_ts(&created).as_str()),
        ] {
            tx.execute(
                "INSERT INTO case_meta (key, value) VALUES (?1, ?2)",
                params![k, v],
            )?;
        }
        let digest = raw_digest(&tx)?;
        let transcripts = transcript_digest(&tx)?;
        let review = review_digest(&tx)?;
        let recordings = recording_digest(&tx)?;
        let speakers = speaker_digest(&tx)?;
        audit::append(
            &tx,
            "vault_created",
            &json!({
                "case_id": config.case_id,
                "case_name": config.case_name,
                "raw_digest": digest.0,
                "transcript_digest": transcripts.0,
                "review_digest": review.0,
                "recording_digest": recordings.0,
                "speaker_digest": speakers.0,
            }),
        )?;
        tx.commit()?;

        Ok(Vault {
            dir: dir.to_path_buf(),
            config,
            conn,
            blob_key: keys.blobs,
        })
    }

    /// Opens an existing vault. A wrong passphrase gives [`VaultError::WrongPassphrase`].
    /// A vault written by an earlier version is upgraded in place (schema 1 to 4 to 5),
    /// and the upgrade is recorded in the audit log.
    pub fn open(dir: &Path, passphrase: &SecretString) -> Result<Vault> {
        let (config, mut conn, keys) = unlock(dir, passphrase)?;
        let schema: Option<String> = conn
            .query_row(
                "SELECT value FROM case_meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match schema.as_deref() {
            Some(v) if v == SCHEMA_VERSION => {}
            Some(old @ ("1" | "2" | "3" | "4" | "5" | "6")) => upgrade_schema(&mut conn, old)?,
            _ => {
                return Err(VaultError::Corrupt(format!(
                    "unexpected schema version {schema:?}"
                )));
            }
        }
        fs::create_dir_all(dir.join(BLOBS_DIR))?;
        Ok(Vault {
            dir: dir.to_path_buf(),
            config,
            conn,
            blob_key: keys.blobs,
        })
    }

    /// Permanently deletes a case vault after checking its passphrase.
    ///
    /// The passphrase must unlock the vault (otherwise [`VaultError::WrongPassphrase`] and
    /// nothing is touched). Then the encrypted blobs are deleted first, then `vault.db` (with
    /// any `-wal`, `-shm` or `-journal` file beside it), then `vault.json`, and finally the
    /// folder itself if nothing else is in it. Files the vault did not create are left in
    /// place and listed in the report.
    ///
    /// Files are removed, not overwritten: on SSDs and copy-on-write file systems (APFS) an
    /// overwrite pass gives no guarantee, so none is attempted. Everything removed was
    /// encrypted; without the passphrase the leftovers on disk cannot be read. Backups the
    /// user made of the folder (Time Machine, cloud sync) are not touched.
    pub fn destroy(dir: &Path, passphrase: &SecretString) -> Result<DestroyReport> {
        let (config, conn, keys) = unlock(dir, passphrase)?;
        drop(conn);
        drop(keys);
        let mut report = DestroyReport {
            dir: dir.to_path_buf(),
            case_name: config.case_name,
            note: "Files were deleted, not overwritten: on SSDs an overwrite pass gives no \
                   guarantee. Everything deleted was encrypted. Copies in backups (Time \
                   Machine, cloud sync) are not affected."
                .into(),
            ..DestroyReport::default()
        };

        let blobs_dir = dir.join(BLOBS_DIR);
        if blobs_dir.is_dir() {
            for entry in fs::read_dir(&blobs_dir)? {
                let entry = entry?;
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                let ours = entry.file_type()?.is_file()
                    && (is_blob_file_name(&name) || is_vault_litter(&name));
                if ours {
                    report.bytes_removed += entry.metadata()?.len();
                    fs::remove_file(&path)?;
                    report.blobs_removed += 1;
                } else {
                    report.left_in_place.push(path);
                }
            }
            if fs::read_dir(&blobs_dir)?.next().is_none() {
                fs::remove_dir(&blobs_dir)?;
            }
        }

        let db_files = [
            format!("{VAULT_DB}-wal"),
            format!("{VAULT_DB}-shm"),
            format!("{VAULT_DB}-journal"),
            VAULT_DB.to_string(),
        ];
        for name in db_files.iter().map(String::as_str).chain([VAULT_JSON]) {
            let path = dir.join(name);
            if path.is_file() {
                report.bytes_removed += fs::metadata(&path)?.len();
                fs::remove_file(&path)?;
                report.files_removed.push(name.to_string());
            }
        }

        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if is_vault_litter(&name) && entry.file_type()?.is_file() {
                report.bytes_removed += entry.metadata()?.len();
                fs::remove_file(&path)?;
                report.files_removed.push(name);
            } else {
                report.left_in_place.push(path);
            }
        }
        report.left_in_place.sort();
        report.left_in_place.dedup();
        if fs::read_dir(dir)?.next().is_none() {
            fs::remove_dir(dir)?;
            report.folder_removed = true;
        }
        Ok(report)
    }

    /// The vault folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The contents of `vault.json`.
    pub fn config(&self) -> &VaultConfig {
        &self.config
    }

    /// The case name given at creation (checked against the encrypted copy at open).
    pub fn case_name(&self) -> &str {
        &self.config.case_name
    }

    // ------------------------------------------------------------------ import

    /// Stores one extraction: its custody record, handles, chats, messages and attachments.
    ///
    /// Idempotent: a message already stored for the same chat (same GUID) is not stored
    /// again, and attachments and blobs are keyed by GUID and SHA-256. Each distinct
    /// extraction record is kept, since custody records every run. Attachment bytes are
    /// hashed and must match `Attachment::sha256` before they are encrypted into the vault;
    /// missing or mismatching files are recorded as import notes. One transaction: either
    /// everything is stored or nothing is.
    pub fn import_extraction(&mut self, ex: &MessageExtraction) -> Result<ImportSummary> {
        let blobs_dir = self.dir.join(BLOBS_DIR);
        let blob_key = &self.blob_key;
        let tx = self.conn.transaction()?;
        let now = fmt_ts(&Utc::now());
        let rec = &ex.record;
        let mut s = ImportSummary {
            record_id: rec.id.clone(),
            ..ImportSummary::default()
        };
        let mut notes = NoteSink {
            record_id: &rec.id,
            at: &now,
            notes: Vec::new(),
        };

        // Custody record.
        let (record_added, record_json) = store_record(&tx, rec, &now)?;
        s.record_added = record_added;

        // Handles: the first copy stays; a contact name is filled in if it was missing.
        for h in &ex.handles {
            let exists: Option<Option<String>> = tx
                .query_row(
                    "SELECT display_name FROM handles WHERE key = ?1",
                    [&h.key],
                    |r| r.get(0),
                )
                .optional()?;
            match exists {
                None => {
                    tx.execute(
                        "INSERT INTO handles (key, raw, display_name, service_json, first_record_id)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            h.key,
                            h.raw,
                            h.display_name,
                            h.service.as_ref().map(service_json).transpose()?,
                            rec.id
                        ],
                    )?;
                    s.handles_added += 1;
                }
                Some(None) if h.display_name.is_some() => {
                    tx.execute(
                        "UPDATE handles SET display_name = ?2 WHERE key = ?1",
                        params![h.key, h.display_name],
                    )?;
                }
                Some(_) => {}
            }
        }

        // Chats and participants.
        for c in &ex.chats {
            let exists = tx
                .query_row("SELECT 1 FROM chats WHERE guid = ?1", [&c.guid], |_| Ok(()))
                .optional()?
                .is_some();
            if !exists {
                tx.execute(
                    "INSERT INTO chats (guid, display_name, is_group, service_json, first_record_id)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        c.guid,
                        c.display_name,
                        c.is_group,
                        service_json(&c.service)?,
                        rec.id
                    ],
                )?;
                s.chats_added += 1;
            }
            for p in &c.participants {
                tx.execute(
                    "INSERT OR IGNORE INTO chat_participants (chat_guid, handle_key, position)
                     VALUES (?1, ?2,
                        (SELECT COUNT(*) FROM chat_participants WHERE chat_guid = ?1))",
                    params![c.guid, p],
                )?;
            }
        }

        // Messages.
        let handle_names: HashMap<&str, &Handle> =
            ex.handles.iter().map(|h| (h.key.as_str(), h)).collect();
        for m in &ex.messages {
            let message_json = serde_json::to_string(m)?;
            let content_sha = sha256_bytes(message_json.as_bytes());
            let chat_key = m.chat_guid.clone().unwrap_or_default();
            let existing: Option<(i64, String)> = tx
                .query_row(
                    "SELECT id, content_sha256 FROM messages WHERE chat_key = ?1 AND guid = ?2",
                    params![chat_key, m.guid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match existing {
                None => {
                    let id = insert_message(&tx, m, &chat_key, &content_sha, &rec.id)?;
                    let sender_name = sender_search_text(&tx, m, &handle_names)?;
                    tx.execute(
                        "INSERT INTO message_fts (rowid, text, subject, sender_name)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![id, m.text, m.subject, sender_name],
                    )?;
                    tx.execute(
                        "INSERT OR IGNORE INTO message_sources (message_id, record_id, content_sha256, message_json)
                         VALUES (?1, ?2, ?3, NULL)",
                        params![id, rec.id, content_sha.0],
                    )?;
                    s.messages_added += 1;
                }
                Some((id, stored_sha)) => {
                    s.messages_already_present += 1;
                    let differs =
                        stored_sha != content_sha.0 && !message_matches_digest(m, &stored_sha)?;
                    let inserted = tx.execute(
                        "INSERT OR IGNORE INTO message_sources (message_id, record_id, content_sha256, message_json)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![
                            id,
                            rec.id,
                            content_sha.0,
                            differs.then_some(message_json.as_str())
                        ],
                    )?;
                    if differs && inserted == 1 {
                        s.messages_changed += 1;
                        notes.add(
                            &tx,
                            Some(&m.guid),
                            None,
                            format!(
                                "message {} differs from the copy already in the vault; the first copy stays as the raw row and this copy is kept beside it",
                                m.guid
                            ),
                        )?;
                    }
                }
            }
        }

        // Attachments and their bytes.
        for a in &ex.attachments {
            // For a stored attachment: are its bytes already in the vault?
            let existing: Option<bool> = tx
                .query_row(
                    "SELECT a.sha256 IS NOT NULL
                        AND EXISTS (SELECT 1 FROM blobs b WHERE b.sha256 = a.sha256)
                     FROM attachments a WHERE a.guid = ?1",
                    [&a.guid],
                    |r| r.get(0),
                )
                .optional()?;
            let offers_bytes = a.local_path.is_some() && !a.missing;
            if let Some(has_bytes) = existing
                && (has_bytes || !offers_bytes)
            {
                s.attachments_already_present += 1;
                continue;
            }

            let label = attachment_label(a);
            // Only a hash the vault actually holds bytes for is ever recorded on the row.
            let mut stored_sha = None;
            let mut have_bytes = false;
            let mut bytes_status = AttachmentBytes::NotInSource;
            match (&a.local_path, a.missing) {
                (Some(path), false) => {
                    match store_file_blob(&tx, &blobs_dir, blob_key, path, a.sha256.as_ref())? {
                        BlobOutcome::Stored { sha256, new } => {
                            if new {
                                s.blobs_stored += 1;
                            }
                            if a.sha256.is_none() {
                                notes.add(
                                    &tx,
                                    Some(&a.message_guid),
                                    Some(&a.guid),
                                    format!("attachment {label} had no SHA-256 in the extraction; hashed on import as {sha256}"),
                                )?;
                            }
                            stored_sha = Some(sha256);
                            have_bytes = true;
                            bytes_status = AttachmentBytes::Stored;
                        }
                        BlobOutcome::Mismatch { expected, actual } => {
                            s.hash_mismatches += 1;
                            bytes_status = AttachmentBytes::HashMismatch;
                            notes.add(
                                &tx,
                                Some(&a.message_guid),
                                Some(&a.guid),
                                format!("attachment {label}: file hashes to {actual}, but the extraction recorded {expected}; bytes not stored"),
                            )?;
                        }
                        BlobOutcome::Unreadable(err) => {
                            s.attachments_missing += 1;
                            bytes_status = AttachmentBytes::Unreadable;
                            notes.add(
                                &tx,
                                Some(&a.message_guid),
                                Some(&a.guid),
                                format!("attachment {label}: extracted file could not be read ({err}); bytes not stored"),
                            )?;
                        }
                    }
                }
                _ => {
                    s.attachments_missing += 1;
                    notes.add(
                        &tx,
                        Some(&a.message_guid),
                        Some(&a.guid),
                        format!("attachment {label} is named by the message database but its file was not in the source"),
                    )?;
                }
            }

            // The rendition is recorded only when its bytes were stored.
            let mut stored_rendition = None;
            if let Some(r) = &a.rendition {
                match store_file_blob(&tx, &blobs_dir, blob_key, &r.path, Some(&r.sha256))? {
                    BlobOutcome::Stored { new, .. } => {
                        if new {
                            s.blobs_stored += 1;
                        }
                        stored_rendition = Some(r);
                    }
                    BlobOutcome::Mismatch { expected, actual } => {
                        s.hash_mismatches += 1;
                        notes.add(
                            &tx,
                            Some(&a.message_guid),
                            Some(&a.guid),
                            format!("rendition of attachment {label}: file hashes to {actual}, but the extraction recorded {expected}; not stored"),
                        )?;
                    }
                    BlobOutcome::Unreadable(err) => {
                        notes.add(
                            &tx,
                            Some(&a.message_guid),
                            Some(&a.guid),
                            format!("rendition of attachment {label} could not be read ({err}); not stored"),
                        )?;
                    }
                }
            }

            match existing {
                None => {
                    insert_attachment(
                        &tx,
                        a,
                        stored_sha.as_ref(),
                        stored_rendition,
                        bytes_status,
                        &rec.id,
                    )?;
                    s.attachments_added += 1;
                }
                Some(_) if have_bytes => {
                    tx.execute(
                        "UPDATE attachments SET sha256 = ?2, local_path = ?3, missing = 0,
                            bytes_status = 'stored',
                            rendition_path = COALESCE(rendition_path, ?4),
                            rendition_mime_type = COALESCE(rendition_mime_type, ?5),
                            rendition_sha256 = COALESCE(rendition_sha256, ?6)
                         WHERE guid = ?1",
                        params![
                            a.guid,
                            stored_sha.as_ref().map(|h| h.0.as_str()),
                            a.local_path.as_ref().map(|p| p.display().to_string()),
                            stored_rendition.map(|r| r.path.display().to_string()),
                            stored_rendition.map(|r| r.mime_type.as_str()),
                            stored_rendition.map(|r| r.sha256.0.as_str()),
                        ],
                    )?;
                    s.attachments_already_present += 1;
                    notes.add(
                        &tx,
                        Some(&a.message_guid),
                        Some(&a.guid),
                        format!("attachment {label} was missing in an earlier import; its bytes were added from this one"),
                    )?;
                }
                Some(_) => s.attachments_already_present += 1,
            }
        }

        s.notes = notes.notes;
        // The digest of every raw row after this import goes into the hash chain, so a later
        // edit to any of them (outside an import) is caught by `verify`.
        let digest = raw_digest(&tx)?;
        audit::append(
            &tx,
            "extraction_imported",
            &json!({
                "record_id": rec.id,
                "record_json_sha256": sha256_bytes(record_json.as_bytes()).0,
                "raw_digest": digest.0,
                "record_added": s.record_added,
                "handles_added": s.handles_added,
                "chats_added": s.chats_added,
                "messages_added": s.messages_added,
                "messages_already_present": s.messages_already_present,
                "messages_changed": s.messages_changed,
                "attachments_added": s.attachments_added,
                "attachments_missing": s.attachments_missing,
                "hash_mismatches": s.hash_mismatches,
                "blobs_stored": s.blobs_stored,
            }),
        )?;
        tx.commit()?;
        Ok(s)
    }

    // ------------------------------------------------------------------ queries

    /// Every stored extraction record, in import order.
    pub fn extraction_records(&self) -> Result<Vec<ExtractionRecord>> {
        let mut stmt = self
            .conn
            .prepare("SELECT record_json FROM extraction_records ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    /// How many messages each person sent (handle key -> count), for ordering people by how
    /// much they write.
    pub fn messages_by_sender(&self) -> Result<std::collections::HashMap<String, u64>> {
        let mut stmt = self.conn.prepare(
            "SELECT sender, COUNT(*) FROM messages WHERE sender IS NOT NULL AND is_from_me = 0
             GROUP BY sender",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (k, n) = row?;
            out.insert(k, u64::try_from(n).unwrap_or(0));
        }
        Ok(out)
    }

    /// Every handle, sorted by key.
    pub fn handles(&self) -> Result<Vec<Handle>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, raw, display_name, service_json FROM handles ORDER BY key")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (key, raw, display_name, service) = row?;
            out.push(Handle {
                key,
                raw,
                display_name,
                service: service.as_deref().map(parse_service).transpose()?,
            });
        }
        Ok(out)
    }

    /// Every chat with its participants, sorted by GUID.
    pub fn chats(&self) -> Result<Vec<Chat>> {
        let mut stmt = self.conn.prepare(
            "SELECT guid, display_name, is_group, service_json FROM chats ORDER BY guid",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut pstmt = self.conn.prepare(
            "SELECT handle_key FROM chat_participants WHERE chat_guid = ?1 ORDER BY position, handle_key",
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (guid, display_name, is_group, service) = row?;
            let participants = pstmt
                .query_map([&guid], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            out.push(Chat {
                guid,
                display_name,
                participants,
                is_group,
                service: parse_service(&service)?,
            });
        }
        Ok(out)
    }

    /// Messages matching `q`, fully populated, sorted by `sent_utc` then `source_rowid`.
    pub fn messages(&self, q: &MessageQuery) -> Result<Vec<Message>> {
        let mut sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages m WHERE 1 = 1");
        let mut args: Vec<Value> = Vec::new();
        let filter = MessageFilter {
            chat_guids: &q.chat_guids,
            handle_keys: &q.handle_keys,
            since: q.since.as_ref(),
            until: q.until.as_ref(),
            text: q.text.as_deref(),
            tags: &[],
        };
        if !filter.push(&mut sql, &mut args) {
            // Nothing searchable in the text: nothing can match.
            return Ok(Vec::new());
        }
        sql.push_str(" ORDER BY m.sent_utc, m.source_rowid, m.id");
        if let Some(limit) = q.limit {
            sql.push_str(" LIMIT ?");
            args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        }
        self.query_messages(&sql, rusqlite::params_from_iter(args))
    }

    /// One message by GUID (the earliest stored if the GUID appears in more than one chat).
    pub fn message(&self, guid: &str) -> Result<Option<Message>> {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m WHERE m.guid = ?1 ORDER BY m.id LIMIT 1"
        );
        Ok(self.query_messages(&sql, [guid])?.into_iter().next())
    }

    pub(crate) fn query_messages<P: rusqlite::Params>(
        &self,
        sql: &str,
        args: P,
    ) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(args, RawMessage::from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?.into_message()?);
        }
        Ok(out)
    }

    /// One attachment by GUID. `local_path` and the rendition path are the paths recorded at
    /// extraction time (work folders may be gone); read the bytes with [`Vault::read_blob`].
    pub fn attachment(&self, guid: &str) -> Result<Option<Attachment>> {
        let sql = format!("SELECT {ATTACHMENT_COLUMNS} FROM attachments WHERE guid = ?1");
        let raw = self
            .conn
            .query_row(&sql, [guid], RawAttachment::from_row)
            .optional()?;
        raw.map(RawAttachment::into_attachment).transpose()
    }

    /// What the vault holds for an attachment's original file, or `None` for an unknown GUID.
    /// An attachment whose file failed its hash check or could not be read has no SHA-256
    /// on its row; this says why.
    pub fn attachment_bytes(&self, guid: &str) -> Result<Option<AttachmentBytes>> {
        let status: Option<String> = self
            .conn
            .query_row(
                "SELECT bytes_status FROM attachments WHERE guid = ?1",
                [guid],
                |r| r.get(0),
            )
            .optional()?;
        status.as_deref().map(AttachmentBytes::parse).transpose()
    }

    /// The attachments of these messages, in message order then attachment order.
    pub fn attachments_for(&self, messages: &[Message]) -> Result<Vec<Attachment>> {
        let mut out = Vec::new();
        for m in messages {
            for guid in &m.attachment_guids {
                if let Some(a) = self.attachment(guid)? {
                    out.push(a);
                }
            }
        }
        Ok(out)
    }

    /// Notes the vault recorded during imports, oldest first.
    pub fn import_notes(&self) -> Result<Vec<ImportNote>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, record_id, at_utc, message_guid, attachment_guid, note, document_id
             FROM import_notes ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, record_id, at, message_guid, attachment_guid, note, document_id) = row?;
            out.push(ImportNote {
                id,
                record_id,
                at_utc: parse_ts(&at)?,
                message_guid,
                attachment_guid,
                document_id,
                note,
            });
        }
        Ok(out)
    }

    // ------------------------------------------------------------------ blobs

    /// Decrypts a blob and checks that its bytes hash to `sha256`. Reads both blob formats
    /// (`EVB1` whole, `EVB2` chunked); use [`Vault::open_blob_reader`] for large recordings.
    pub fn read_blob(&self, sha256: &Sha256Hex) -> Result<Vec<u8>> {
        let path = blob_path(&self.dir.join(BLOBS_DIR), sha256)?;
        if crate::blobs::is_chunked(&path, sha256)? {
            let mut out = Vec::new();
            let mut reader = self.open_blob_reader(sha256)?;
            crate::blobs::read_all(&mut reader, &mut out, sha256)?;
            return Ok(out);
        }
        let sealed = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(VaultError::BlobMissing(sha256.clone()));
            }
            Err(e) => return Err(e.into()),
        };
        let plain = crypto::open_blob(&self.blob_key, &sha256.0, &sealed)
            .ok_or_else(|| VaultError::BlobTampered(sha256.clone()))?;
        let actual = sha256_bytes(&plain);
        if &actual != sha256 {
            return Err(VaultError::HashMismatch {
                expected: sha256.clone(),
                actual,
            });
        }
        Ok(plain)
    }

    /// True when a blob with this hash is recorded in the vault.
    pub fn has_blob(&self, sha256: &Sha256Hex) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT 1 FROM blobs WHERE sha256 = ?1", [&sha256.0], |_| {
                Ok(())
            })
            .optional()?
            .is_some())
    }

    // ------------------------------------------------------------------ overlay

    /// Tags a message (by GUID) or a document (by id). Returns false if it already had the tag.
    /// Never changes raw rows.
    pub fn add_tag(&mut self, message_guid: &str, tag: &str) -> Result<bool> {
        let tag = clean_tag(tag)?;
        let tx = self.conn.transaction()?;
        require_item(&tx, message_guid)?;
        let added = tx.execute(
            "INSERT OR IGNORE INTO tags (message_guid, tag, added_at_utc) VALUES (?1, ?2, ?3)",
            params![message_guid, tag, fmt_ts(&Utc::now())],
        )?;
        if added == 1 {
            audit::append(
                &tx,
                "tag_added",
                &json!({ "message_guid": message_guid, "tag": tag }),
            )?;
        }
        tx.commit()?;
        Ok(added == 1)
    }

    /// Removes a tag from a message. Returns false if it did not have it.
    pub fn remove_tag(&mut self, message_guid: &str, tag: &str) -> Result<bool> {
        let tag = clean_tag(tag)?;
        let tx = self.conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM tags WHERE message_guid = ?1 AND tag = ?2",
            params![message_guid, tag],
        )?;
        if removed > 0 {
            audit::append(
                &tx,
                "tag_removed",
                &json!({ "message_guid": message_guid, "tag": tag }),
            )?;
        }
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Tags on one message, sorted.
    pub fn tags_for(&self, message_guid: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT tag FROM tags WHERE message_guid = ?1 ORDER BY tag")?;
        let tags = stmt
            .query_map([message_guid], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(tags)
    }

    /// GUIDs of messages carrying `tag`, in message time order.
    pub fn messages_with_tag(&self, tag: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT m.guid, m.sent_utc, m.source_rowid FROM tags t
             JOIN messages m ON m.guid = t.message_guid
             WHERE t.tag = ?1 ORDER BY m.sent_utc, m.source_rowid",
        )?;
        let guids = stmt
            .query_map([tag], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(guids)
    }

    /// The presets followed by every other tag in use, alphabetically.
    pub fn tag_names(&self) -> Result<Vec<String>> {
        let mut out: Vec<String> = TAG_PRESETS.iter().map(|t| t.to_string()).collect();
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT tag FROM tags ORDER BY tag")?;
        for tag in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let tag = tag?;
            if !TAG_PRESETS.contains(&tag.as_str()) {
                out.push(tag);
            }
        }
        Ok(out)
    }

    /// Attaches a private note to a message (by GUID) or a document (by id). Never changes raw
    /// rows.
    pub fn add_note(&mut self, message_guid: &str, body: &str) -> Result<Note> {
        if body.trim().is_empty() {
            return Err(VaultError::InvalidInput("the note is empty".into()));
        }
        let tx = self.conn.transaction()?;
        require_item(&tx, message_guid)?;
        let at = Utc::now();
        tx.execute(
            "INSERT INTO notes (message_guid, body, created_at_utc) VALUES (?1, ?2, ?3)",
            params![message_guid, body, fmt_ts(&at)],
        )?;
        let id = tx.last_insert_rowid();
        audit::append(
            &tx,
            "note_added",
            &json!({
                "note_id": id,
                "message_guid": message_guid,
                "body_sha256": sha256_bytes(body.as_bytes()).0,
            }),
        )?;
        tx.commit()?;
        Ok(Note {
            id,
            message_guid: message_guid.to_string(),
            body: body.to_string(),
            created_at_utc: at,
        })
    }

    /// Notes on one message, oldest first.
    pub fn notes_for(&self, message_guid: &str) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, body, created_at_utc FROM notes WHERE message_guid = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([message_guid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, body, at) = row?;
            out.push(Note {
                id,
                message_guid: message_guid.to_string(),
                body,
                created_at_utc: parse_ts(&at)?,
            });
        }
        Ok(out)
    }

    // ------------------------------------------------------------------ audit & verify

    /// The whole audit log, oldest first.
    pub fn audit_log(&self) -> Result<Vec<AuditEvent>> {
        audit::all(&self.conn)
    }

    /// Re-hashes every blob, re-hashes every message and document from its stored row, checks
    /// that every attachment's and document's claimed bytes are held, compares the raw tables with the digest the audit
    /// log recorded after the last write to them, and walks the audit chain.
    pub fn verify(&self) -> Result<VerifyReport> {
        let mut report = VerifyReport::default();
        let mut stmt = self
            .conn
            .prepare("SELECT sha256 FROM blobs ORDER BY sha256")?;
        let shas = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for sha in shas {
            let sha = Sha256Hex(sha);
            report.blobs_checked += 1;
            match self.check_blob(&sha) {
                Ok(_) => report.blobs_ok += 1,
                Err(VaultError::BlobMissing(_)) => report.blobs_missing.push(sha),
                Err(_) => report.blobs_bad.push(sha),
            }
        }

        // Each message, rebuilt from its row, must hash to the digest taken at import.
        let sql =
            format!("SELECT {MESSAGE_COLUMNS}, m.content_sha256 FROM messages m ORDER BY m.id");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                RawMessage::from_row(r)?,
                r.get::<_, String>(MESSAGE_COLUMN_COUNT)?,
            ))
        })?;
        for row in rows {
            let (raw, recorded) = row?;
            report.messages_checked += 1;
            let guid = raw.guid.clone();
            let intact = match raw.into_message() {
                Ok(m) => message_matches_digest(&m, &recorded)?,
                Err(_) => false,
            };
            if !intact {
                report.messages_altered.push(guid);
            }
        }

        // An attachment may only claim bytes the vault holds.
        let mut stmt = self.conn.prepare(
            "SELECT a.guid FROM attachments a
             WHERE (a.sha256 IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM blobs b WHERE b.sha256 = a.sha256))
                OR (a.rendition_sha256 IS NOT NULL
                    AND NOT EXISTS (SELECT 1 FROM blobs b WHERE b.sha256 = a.rendition_sha256))
                OR (a.bytes_status = 'stored' AND a.sha256 IS NULL)
                OR (a.bytes_status <> 'stored' AND a.sha256 IS NOT NULL)
             ORDER BY a.guid",
        )?;
        report.attachments_without_bytes = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        let docs = crate::documents::check_documents(&self.conn)?;
        report.documents_checked = docs.checked;
        report.documents_altered = docs.altered;
        report.documents_without_bytes = docs.without_bytes;

        let transcripts = crate::transcripts::check_transcripts(&self.conn)?;
        report.transcripts_checked = transcripts.checked;
        report.transcripts_altered = transcripts.altered;

        // The raw tables must still match the digest recorded after the last write to them,
        // and no schema upgrade may have found them already changed.
        let events = audit::all(&self.conn)?;
        let upgrade_found_change = events.iter().any(|e| {
            e.action == "schema_upgraded"
                && serde_json::from_str::<serde_json::Value>(&e.detail_json)
                    .ok()
                    .and_then(|d| d.get("pre_upgrade_digest_matched")?.as_bool())
                    == Some(false)
        });
        report.raw_digest_matches = match last_recorded(&events, "raw_digest") {
            Some(d) => Some(raw_digest(&self.conn)?.0 == d && !upgrade_found_change),
            None if upgrade_found_change => Some(false),
            None => None,
        };
        report.transcript_digest_matches = match last_recorded(&events, "transcript_digest") {
            Some(d) => Some(transcript_digest(&self.conn)?.0 == d),
            None => None,
        };
        let review = crate::review::check_review_rows(&self.conn)?;
        report.review_rows_checked = review.checked;
        report.review_rows_altered = review.altered;
        report.review_digest_matches = match last_recorded(&events, "review_digest") {
            Some(d) => Some(review_digest(&self.conn)?.0 == d),
            None => None,
        };
        crate::recordings::verify_recordings(&self.conn, &events, &mut report)?;
        crate::people::verify_people(&self.conn, &events, &mut report)?;

        let chain = audit::check(&self.conn)?;
        report.audit_entries = chain.entries;
        report.audit_chain_ok = chain.ok;
        report.audit_first_bad_seq = chain.first_bad_seq;
        Ok(report)
    }

    /// Tests in other crates only: runs one SQL statement on the open database (to tamper
    /// with a row and see `verify()` catch it).
    #[cfg(feature = "testkit")]
    #[doc(hidden)]
    pub fn testkit_execute(&self, sql: &str) -> Result<usize> {
        Ok(self.conn.execute(sql, [])?)
    }

    /// Direct access to the database for this crate's tests.
    #[cfg(test)]
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

// ---------------------------------------------------------------------- helpers

/// Keys the connection with a raw 256-bit key and proves the key by reading the schema.
fn apply_key(conn: &Connection, key: &Key32) -> Result<()> {
    let key_hex = Zeroizing::new(hex::encode(key.as_ref()));
    let pragma = Zeroizing::new(format!("PRAGMA key = \"x'{}'\";", key_hex.as_str()));
    // Errors here could echo the statement; never pass them on.
    conn.execute_batch(pragma.as_str())
        .map_err(|_| VaultError::Crypto("could not set the database key"))?;
    conn.execute_batch("PRAGMA cipher_compatibility = 4;")?;
    match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::NotADatabase => {
            Err(VaultError::WrongPassphrase)
        }
        Err(e) => Err(e.into()),
    }
}

/// Stores a custody record once. Returns whether it was new, and its JSON. The same id with
/// different content is refused.
pub(crate) fn store_record(
    tx: &Transaction<'_>,
    rec: &ExtractionRecord,
    now: &str,
) -> Result<(bool, String)> {
    let record_json = serde_json::to_string(rec)?;
    let existing: Option<String> = tx
        .query_row(
            "SELECT record_json FROM extraction_records WHERE id = ?1",
            [&rec.id],
            |r| r.get(0),
        )
        .optional()?;
    match existing {
        Some(stored) if stored == record_json => Ok((false, record_json)),
        Some(_) => Err(VaultError::RecordConflict(rec.id.clone())),
        None => {
            tx.execute(
                "INSERT INTO extraction_records (id, tool_name, tool_version, extracted_at_utc,
                    source_kind, source_path, imported_at_utc, record_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    rec.id,
                    rec.tool_name,
                    rec.tool_version,
                    fmt_ts(&rec.extracted_at_utc),
                    source_kind_label(&rec.source_kind),
                    rec.source_path,
                    now,
                    record_json
                ],
            )?;
            Ok((true, record_json))
        }
    }
}

/// Reads `vault.json`, derives the keys, opens and keys `vault.db`, and checks that the
/// database belongs to this case and agrees with `vault.json`. No schema upgrade.
fn unlock(dir: &Path, passphrase: &SecretString) -> Result<(VaultConfig, Connection, VaultKeys)> {
    let config = VaultConfig::load(dir)?;
    let db_path = dir.join(VAULT_DB);
    if !db_path.is_file() {
        return Err(VaultError::NotAVault(format!(
            "{} is missing",
            db_path.display()
        )));
    }
    let salt = config.salt()?;
    let keys = crypto::derive_keys(
        passphrase.expose_secret().as_bytes(),
        &salt,
        config.kdf.params,
    )?;
    let conn = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )?;
    apply_key(&conn, &keys.sqlcipher)?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;

    let meta = |key: &str| -> Result<Option<String>> {
        Ok(conn
            .query_row("SELECT value FROM case_meta WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    };
    if meta("case_id")?.as_deref() != Some(config.case_id.as_str()) {
        return Err(VaultError::Corrupt(
            "vault.json and vault.db belong to different cases".into(),
        ));
    }
    // vault.json is not authenticated; the case details printed on exhibits must agree
    // with the copy inside the encrypted database.
    let stored_name = meta("case_name")?;
    let stored_created = meta("created_at_utc")?.map(|t| parse_ts(&t)).transpose()?;
    if stored_name.as_deref() != Some(config.case_name.as_str())
        || stored_created != Some(config.created_at_utc)
    {
        return Err(VaultError::Corrupt(
            "vault.json does not match the case details inside the encrypted vault \
             (its case name or creation time was changed)"
                .into(),
        ));
    }
    Ok((config, conn, keys))
}

/// Upgrades a schema version 1, 2 or 3 database to the current version in one transaction and
/// records the upgrade, with the new raw-row digest, in the audit log.
fn upgrade_schema(conn: &mut Connection, from: &str) -> Result<()> {
    let tx = conn.transaction()?;
    if from == "1" {
        tx.execute_batch(UPGRADE_1_TO_2)?;
    }
    if from == "1" || from == "2" {
        tx.execute_batch(UPGRADE_2_TO_3)?;
    }
    // A schema 3 or 4 vault already records the digest of the same raw tables: check it before
    // the upgrade records a new one, so earlier changes are not hidden. (Schema 1 and 2 vaults
    // were digested over a different table list, so they cannot be checked here.)
    let pre_upgrade_matched: Option<bool> = if from == "3" || from == "4" {
        let events = audit::all(&tx)?;
        match last_recorded(&events, "raw_digest") {
            Some(d) => Some(raw_digest(&tx)?.0 == d),
            None => None,
        }
    } else if from == "5" || from == "6" {
        // A schema 5 vault records the raw, transcript and review digests (schema 6 also the
        // recording and speaker digests): all must still match before the upgrade records new
        // ones. (Her schema 6 decisions are replayed from the audit log by `verify`, so an
        // upgrade cannot hide a change to them either.)
        let events = audit::all(&tx)?;
        let mut checked = None;
        let mut digests = vec![
            ("raw_digest", raw_digest(&tx)?),
            ("transcript_digest", transcript_digest(&tx)?),
            ("review_digest", review_digest(&tx)?),
        ];
        if from == "6" {
            digests.push(("recording_digest", recording_digest(&tx)?));
            digests.push(("speaker_digest", speaker_digest(&tx)?));
        }
        for (key, current) in digests {
            if let Some(d) = last_recorded(&events, key) {
                checked = Some(checked.unwrap_or(true) && current.0 == d);
            }
        }
        checked
    } else {
        None
    };
    if !matches!(from, "4" | "5" | "6") {
        tx.execute_batch(UPGRADE_3_TO_4)?;
    }
    if !matches!(from, "5" | "6") {
        tx.execute_batch(UPGRADE_4_TO_5)?;
    }
    if from != "6" {
        tx.execute_batch(UPGRADE_5_TO_6)?;
    }
    tx.execute_batch(UPGRADE_6_TO_7)?;
    let added = match from {
        "6" => "people named by the case owner (empty)",
        "5" => "recorded conversations (empty), people named by the case owner (empty)",
        "4" => {
            "the overnight review (empty), recorded conversations (empty), people named by the \
             case owner (empty)"
        }
        "3" => {
            "machine transcripts of audio attachments (empty), the overnight review (empty), \
             recorded conversations (empty), people named by the case owner (empty)"
        }
        _ => {
            "message unsent and Recently Deleted fields (empty for existing rows), documents, \
             document dates, machine transcripts of audio attachments (empty), the overnight \
             review (empty), recorded conversations (empty), people named by the case owner \
             (empty)"
        }
    };
    tx.execute(
        "UPDATE case_meta SET value = ?1 WHERE key = 'schema_version'",
        [SCHEMA_VERSION],
    )?;
    let digest = raw_digest(&tx)?;
    let transcripts = transcript_digest(&tx)?;
    let review = review_digest(&tx)?;
    let recordings = recording_digest(&tx)?;
    let speakers = speaker_digest(&tx)?;
    audit::append(
        &tx,
        "schema_upgraded",
        &json!({
            "from": from,
            "to": SCHEMA_VERSION,
            "added": added,
            "pre_upgrade_digest_matched": pre_upgrade_matched,
            "raw_digest": digest.0,
            "transcript_digest": transcripts.0,
            "review_digest": review.0,
            "recording_digest": recordings.0,
            "speaker_digest": speakers.0,
        }),
    )?;
    tx.commit()?;
    Ok(())
}

/// Files [`Vault::destroy`] may remove besides the vault's own: half-written temp files from
/// an interrupted write, and Finder's `.DS_Store` (folder view settings, no user data).
fn is_vault_litter(name: &str) -> bool {
    name.starts_with(".tmp-") || name == ".DS_Store"
}

/// True for `<64 lowercase hex>.bin`, the name of a blob file.
fn is_blob_file_name(name: &str) -> bool {
    name.strip_suffix(".bin").is_some_and(|stem| {
        stem.len() == 64 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Raw tables covered by [`raw_digest`], each with the columns that order its rows.
/// The overlay (`tags`, `notes`, `document_dates`), the derived `transcripts` (they have their
/// own [`transcript_digest`]), the audit log itself and the search indexes are not raw rows.
const RAW_TABLES: [(&str, &str); 12] = [
    ("case_meta", "key"),
    ("extraction_records", "id"),
    ("handles", "key"),
    ("chats", "guid"),
    ("chat_participants", "chat_guid, handle_key"),
    ("messages", "id"),
    ("message_sources", "message_id, record_id"),
    ("attachments", "guid"),
    ("blobs", "sha256"),
    ("import_notes", "id"),
    ("documents", "seq"),
    ("document_sources", "document_seq, record_id"),
];

/// SHA-256 over every row of every raw table, in a fixed order and encoding. Raw tables are
/// written only by vault creation, imports and schema upgrades, each of which records this
/// digest in its audit event; any other change to them makes the current digest differ.
pub(crate) fn raw_digest(conn: &Connection) -> Result<Sha256Hex> {
    tables_digest(conn, b"ievault-raw-v1\n", &RAW_TABLES)
}

/// SHA-256 over every row of `transcripts` (derived data). Written by vault creation, schema
/// upgrades and transcript saves and deletes, each of which records it as `transcript_digest`.
pub(crate) fn transcript_digest(conn: &Connection) -> Result<Sha256Hex> {
    tables_digest(
        conn,
        b"ievault-transcripts-v1\n",
        &[("transcripts", "attachment_sha256, model_id")],
    )
}

/// SHA-256 over every row of the derived overnight-review tables (`document_texts`,
/// `review_answers`, `review_months`, `pattern_candidates`). Written by vault creation, schema
/// upgrades and every review unit save, each of which records it as `review_digest`.
pub(crate) fn review_digest(conn: &Connection) -> Result<Sha256Hex> {
    tables_digest(
        conn,
        b"ievault-review-v1\n",
        &[
            ("document_texts", "document_id"),
            ("review_answers", "run_id, starter_id"),
            ("review_months", "run_id, month, batch"),
            ("pattern_candidates", "message_guid, category"),
        ],
    )
}

/// SHA-256 over every row of the raw recording tables (`recordings`, `recording_sources`).
/// Written by vault creation, schema upgrades and recording imports, each of which records it
/// as `recording_digest`. Kept apart from [`raw_digest`], whose definition does not change.
pub(crate) fn recording_digest(conn: &Connection) -> Result<Sha256Hex> {
    tables_digest(
        conn,
        b"ievault-recordings-v1\n",
        &[
            ("recordings", "id"),
            ("recording_sources", "recording_id, record_id, source_path"),
        ],
    )
}

/// SHA-256 over every row of `speaker_separations` (derived). Recorded as `speaker_digest` by
/// vault creation, schema upgrades and every separation save or removal.
pub(crate) fn speaker_digest(conn: &Connection) -> Result<Sha256Hex> {
    tables_digest(
        conn,
        b"ievault-speakers-v1\n",
        &[("speaker_separations", "recording_id")],
    )
}

/// The value of `key` in the newest audit event that records one (e.g. `raw_digest`).
pub(crate) fn last_recorded(events: &[audit::AuditEvent], key: &str) -> Option<String> {
    events.iter().rev().find_map(|e| {
        serde_json::from_str::<serde_json::Value>(&e.detail_json)
            .ok()?
            .get(key)?
            .as_str()
            .map(str::to_string)
    })
}

fn tables_digest(conn: &Connection, tag: &[u8], tables: &[(&str, &str)]) -> Result<Sha256Hex> {
    let mut hasher = Sha256::new();
    hasher.update(tag);
    for &(table, order) in tables {
        hasher.update(format!("table {table}\n").as_bytes());
        let mut stmt = conn.prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))?;
        let columns = stmt.column_count();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let mut cells = Vec::with_capacity(columns);
            for i in 0..columns {
                cells.push(match row.get::<_, Value>(i)? {
                    Value::Null => serde_json::Value::Null,
                    Value::Integer(n) => json!(n),
                    Value::Real(x) => json!(x),
                    Value::Text(t) => json!(t),
                    Value::Blob(b) => json!({ "blob": hex::encode(b) }),
                });
            }
            hasher.update(serde_json::to_string(&cells)?.as_bytes());
            hasher.update(b"\n");
        }
    }
    Ok(Sha256Hex(hex::encode(hasher.finalize())))
}

fn service_json(s: &Service) -> Result<String> {
    Ok(serde_json::to_string(s)?)
}

fn parse_service(s: &str) -> Result<Service> {
    Ok(serde_json::from_str(s)?)
}

pub(crate) fn source_kind_label(k: &SourceKind) -> &'static str {
    match k {
        SourceKind::IosBackup { encrypted: true } => "ios_backup_encrypted",
        SourceKind::IosBackup { encrypted: false } => "ios_backup",
        SourceKind::MacMessagesDb => "mac_messages_db",
        SourceKind::RawMessagesDb => "raw_messages_db",
        SourceKind::ImportedFiles => "imported_files",
        SourceKind::WhatsAppChatExport => "whatsapp_chat_export",
        SourceKind::RecordingFiles => "recording_files",
    }
}

fn attachment_label(a: &Attachment) -> String {
    match &a.transfer_name {
        Some(name) => format!("{} ({name})", a.guid),
        None => a.guid.clone(),
    }
}

fn clean_tag(tag: &str) -> Result<&str> {
    let tag = tag.trim();
    if tag.is_empty() {
        return Err(VaultError::InvalidInput("the tag is empty".into()));
    }
    if tag.chars().count() > MAX_TAG_CHARS {
        return Err(VaultError::InvalidInput(format!(
            "tags are limited to {MAX_TAG_CHARS} characters"
        )));
    }
    Ok(tag)
}

/// Checks that `id` is a stored message GUID or document id (tags and notes go on either).
pub(crate) fn require_item(conn: &Connection, id: &str) -> Result<()> {
    let found = conn
        .query_row(
            "SELECT 1 FROM messages WHERE guid = ?1
             UNION ALL SELECT 1 FROM documents WHERE id = ?1
             UNION ALL SELECT 1 FROM recordings WHERE id = ?1 LIMIT 1",
            [id],
            |_| Ok(()),
        )
        .optional()?;
    found.ok_or_else(|| VaultError::NotFound(format!("message, document or recording {id}")))
}

/// True when `m` hashes to `recorded`, either in today's form or, for a message without the
/// fields added in schema 3, in the form Phase 1 hashed at import (those fields absent).
pub(crate) fn message_matches_digest(m: &Message, recorded: &str) -> Result<bool> {
    if sha256_bytes(serde_json::to_string(m)?.as_bytes()).0 == recorded {
        return Ok(true);
    }
    if m.unsent_utc.is_some() || m.recently_deleted || m.deleted_utc.is_some() {
        return Ok(false);
    }
    let legacy = LegacyMessage {
        guid: &m.guid,
        source_rowid: m.source_rowid,
        chat_guid: &m.chat_guid,
        sender: &m.sender,
        is_from_me: m.is_from_me,
        service: &m.service,
        sent_utc: &m.sent_utc,
        delivered_utc: &m.delivered_utc,
        read_utc: &m.read_utc,
        edited_utc: &m.edited_utc,
        text: &m.text,
        subject: &m.subject,
        edit_history: &m.edit_history,
        unsent: m.unsent,
        unsent_parts: m.unsent_parts,
        reply_to_guid: &m.reply_to_guid,
        tapbacks: &m.tapbacks,
        attachment_guids: &m.attachment_guids,
    };
    Ok(sha256_bytes(serde_json::to_string(&legacy)?.as_bytes()).0 == recorded)
}

/// [`Message`] as Phase 1 serialized it (before `unsent_utc`, `recently_deleted` and
/// `deleted_utc`), field for field and in the same order, so its import digests still verify.
#[derive(Serialize)]
struct LegacyMessage<'a> {
    guid: &'a str,
    source_rowid: i64,
    chat_guid: &'a Option<String>,
    sender: &'a Option<String>,
    is_from_me: bool,
    service: &'a Service,
    sent_utc: &'a DateTime<Utc>,
    delivered_utc: &'a Option<DateTime<Utc>>,
    read_utc: &'a Option<DateTime<Utc>>,
    edited_utc: &'a Option<DateTime<Utc>>,
    text: &'a Option<String>,
    subject: &'a Option<String>,
    edit_history: &'a Vec<EditVersion>,
    unsent: bool,
    unsent_parts: u32,
    reply_to_guid: &'a Option<String>,
    tapbacks: &'a Vec<Tapback>,
    attachment_guids: &'a Vec<String>,
}

/// Checks that `sha256` is 64 lowercase hex characters.
pub(crate) fn check_sha256(sha256: &Sha256Hex) -> Result<()> {
    blob_path(Path::new(""), sha256).map(|_| ())
}

/// Checks that `sha256` is 64 lowercase hex characters and returns its blob file path.
pub(crate) fn blob_path(blobs_dir: &Path, sha256: &Sha256Hex) -> Result<PathBuf> {
    let s = sha256.0.as_str();
    if s.len() != 64 || !s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(VaultError::InvalidHash(s.to_string()));
    }
    Ok(blobs_dir.join(format!("{s}.bin")))
}

pub(crate) fn to_i64(n: u64, what: &str) -> Result<i64> {
    i64::try_from(n).map_err(|_| VaultError::InvalidInput(format!("{what} is too large")))
}

/// Collects import notes, writing each to the database as it goes.
pub(crate) struct NoteSink<'a> {
    pub(crate) record_id: &'a str,
    pub(crate) at: &'a str,
    pub(crate) notes: Vec<String>,
}

impl NoteSink<'_> {
    fn add(
        &mut self,
        tx: &Transaction<'_>,
        message_guid: Option<&str>,
        attachment_guid: Option<&str>,
        note: String,
    ) -> Result<()> {
        tx.execute(
            "INSERT INTO import_notes (record_id, at_utc, message_guid, attachment_guid, note)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![self.record_id, self.at, message_guid, attachment_guid, note],
        )?;
        self.notes.push(note);
        Ok(())
    }

    /// Records a note about an imported document.
    pub(crate) fn add_document(
        &mut self,
        tx: &Transaction<'_>,
        document_id: &str,
        note: String,
    ) -> Result<()> {
        tx.execute(
            "INSERT INTO import_notes (record_id, at_utc, document_id, note)
             VALUES (?1, ?2, ?3, ?4)",
            params![self.record_id, self.at, document_id, note],
        )?;
        self.notes.push(note);
        Ok(())
    }
}

pub(crate) enum BlobOutcome {
    Stored {
        sha256: Sha256Hex,
        new: bool,
    },
    Mismatch {
        expected: Sha256Hex,
        actual: Sha256Hex,
    },
    Unreadable(String),
}

/// Reads a file, checks its hash, and stores it as an encrypted blob (once per hash).
pub(crate) fn store_file_blob(
    tx: &Transaction<'_>,
    blobs_dir: &Path,
    key: &Key32,
    path: &Path,
    expected: Option<&Sha256Hex>,
) -> Result<BlobOutcome> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => return Ok(BlobOutcome::Unreadable(e.kind().to_string())),
    };
    let actual = sha256_bytes(&bytes);
    if let Some(expected) = expected
        && expected != &actual
    {
        return Ok(BlobOutcome::Mismatch {
            expected: expected.clone(),
            actual,
        });
    }
    let file = blob_path(blobs_dir, &actual)?;
    let known = tx
        .query_row("SELECT 1 FROM blobs WHERE sha256 = ?1", [&actual.0], |_| {
            Ok(())
        })
        .optional()?
        .is_some();
    if known && file.is_file() {
        return Ok(BlobOutcome::Stored {
            sha256: actual,
            new: false,
        });
    }
    let sealed = crypto::seal_blob(key, &actual.0, &bytes)?;
    write_atomic(blobs_dir, &format!("{}.bin", actual.0), &sealed)?;
    tx.execute(
        "INSERT OR IGNORE INTO blobs (sha256, size_bytes, stored_at_utc) VALUES (?1, ?2, ?3)",
        params![
            actual.0,
            to_i64(bytes.len() as u64, "blob size")?,
            fmt_ts(&Utc::now())
        ],
    )?;
    Ok(BlobOutcome::Stored {
        sha256: actual,
        new: true,
    })
}

/// Sender name and raw handle, for the full-text index.
fn sender_search_text(
    conn: &Connection,
    m: &Message,
    from_extraction: &HashMap<&str, &Handle>,
) -> Result<Option<String>> {
    let Some(key) = m.sender.as_deref() else {
        return Ok(None);
    };
    let (raw, name) = match from_extraction.get(key) {
        Some(h) => (h.raw.clone(), h.display_name.clone()),
        None => conn
            .query_row(
                "SELECT raw, display_name FROM handles WHERE key = ?1",
                [key],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .unwrap_or_else(|| (key.to_string(), None)),
    };
    Ok(Some(match name {
        Some(name) => format!("{name} {raw}"),
        None => raw,
    }))
}

fn insert_message(
    tx: &Transaction<'_>,
    m: &Message,
    chat_key: &str,
    content_sha: &Sha256Hex,
    record_id: &str,
) -> Result<i64> {
    tx.execute(
        "INSERT INTO messages (guid, chat_guid, chat_key, source_rowid, sender, is_from_me,
            service_json, sent_utc, delivered_utc, read_utc, edited_utc, text, subject,
            edit_history_json, unsent, unsent_parts, reply_to_guid, tapbacks_json,
            attachment_guids_json, content_sha256, first_record_id, unsent_utc,
            recently_deleted, deleted_utc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
            ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
        params![
            m.guid,
            m.chat_guid,
            chat_key,
            m.source_rowid,
            m.sender,
            m.is_from_me,
            service_json(&m.service)?,
            fmt_ts(&m.sent_utc),
            m.delivered_utc.as_ref().map(fmt_ts),
            m.read_utc.as_ref().map(fmt_ts),
            m.edited_utc.as_ref().map(fmt_ts),
            m.text,
            m.subject,
            serde_json::to_string(&m.edit_history)?,
            m.unsent,
            i64::from(m.unsent_parts),
            m.reply_to_guid,
            serde_json::to_string(&m.tapbacks)?,
            serde_json::to_string(&m.attachment_guids)?,
            content_sha.0,
            record_id,
            m.unsent_utc.as_ref().map(fmt_ts),
            m.recently_deleted,
            m.deleted_utc.as_ref().map(fmt_ts),
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

fn insert_attachment(
    tx: &Transaction<'_>,
    a: &Attachment,
    sha256: Option<&Sha256Hex>,
    rendition: Option<&Rendition>,
    bytes_status: AttachmentBytes,
    record_id: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO attachments (guid, message_guid, device_path, transfer_name, mime_type, uti,
            size_bytes, sha256, local_path, rendition_path, rendition_mime_type, rendition_sha256,
            missing, first_record_id, bytes_status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            a.guid,
            a.message_guid,
            a.device_path,
            a.transfer_name,
            a.mime_type,
            a.uti,
            a.size_bytes
                .map(|n| to_i64(n, "attachment size"))
                .transpose()?,
            sha256.map(|h| h.0.as_str()),
            a.local_path.as_ref().map(|p| p.display().to_string()),
            rendition.map(|r| r.path.display().to_string()),
            rendition.map(|r| r.mime_type.as_str()),
            rendition.map(|r| r.sha256.0.as_str()),
            // The extraction's own flag, or no file offered at all.
            a.missing || a.local_path.is_none(),
            record_id,
            bytes_status.as_str(),
        ],
    )?;
    Ok(())
}

/// Columns [`RawMessage::from_row`] reads, in order (the messages table is aliased `m`).
pub(crate) const MESSAGE_COLUMNS: &str = "m.guid, m.source_rowid, m.chat_guid, m.sender, \
    m.is_from_me, m.service_json, m.sent_utc, m.delivered_utc, m.read_utc, m.edited_utc, \
    m.text, m.subject, m.edit_history_json, m.unsent, m.unsent_parts, m.reply_to_guid, \
    m.tapbacks_json, m.attachment_guids_json, m.unsent_utc, m.recently_deleted, m.deleted_utc";

/// How many columns [`MESSAGE_COLUMNS`] lists.
pub(crate) const MESSAGE_COLUMN_COUNT: usize = 21;

/// A message row before its JSON and timestamp columns are decoded.
pub(crate) struct RawMessage {
    guid: String,
    source_rowid: i64,
    chat_guid: Option<String>,
    sender: Option<String>,
    is_from_me: bool,
    service_json: String,
    sent_utc: String,
    delivered_utc: Option<String>,
    read_utc: Option<String>,
    edited_utc: Option<String>,
    text: Option<String>,
    subject: Option<String>,
    edit_history_json: String,
    unsent: bool,
    unsent_parts: i64,
    reply_to_guid: Option<String>,
    tapbacks_json: String,
    attachment_guids_json: String,
    unsent_utc: Option<String>,
    recently_deleted: bool,
    deleted_utc: Option<String>,
}

impl RawMessage {
    pub(crate) fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawMessage> {
        Ok(RawMessage {
            guid: r.get(0)?,
            source_rowid: r.get(1)?,
            chat_guid: r.get(2)?,
            sender: r.get(3)?,
            is_from_me: r.get(4)?,
            service_json: r.get(5)?,
            sent_utc: r.get(6)?,
            delivered_utc: r.get(7)?,
            read_utc: r.get(8)?,
            edited_utc: r.get(9)?,
            text: r.get(10)?,
            subject: r.get(11)?,
            edit_history_json: r.get(12)?,
            unsent: r.get(13)?,
            unsent_parts: r.get(14)?,
            reply_to_guid: r.get(15)?,
            tapbacks_json: r.get(16)?,
            attachment_guids_json: r.get(17)?,
            unsent_utc: r.get(18)?,
            recently_deleted: r.get(19)?,
            deleted_utc: r.get(20)?,
        })
    }

    pub(crate) fn into_message(self) -> Result<Message> {
        let edit_history: Vec<EditVersion> = serde_json::from_str(&self.edit_history_json)?;
        let tapbacks: Vec<Tapback> = serde_json::from_str(&self.tapbacks_json)?;
        let attachment_guids: Vec<String> = serde_json::from_str(&self.attachment_guids_json)?;
        Ok(Message {
            guid: self.guid,
            source_rowid: self.source_rowid,
            chat_guid: self.chat_guid,
            sender: self.sender,
            is_from_me: self.is_from_me,
            service: parse_service(&self.service_json)?,
            sent_utc: parse_ts(&self.sent_utc)?,
            delivered_utc: parse_opt_ts(self.delivered_utc)?,
            read_utc: parse_opt_ts(self.read_utc)?,
            edited_utc: parse_opt_ts(self.edited_utc)?,
            text: self.text,
            subject: self.subject,
            edit_history,
            unsent: self.unsent,
            unsent_parts: u32::try_from(self.unsent_parts)
                .map_err(|_| VaultError::Corrupt("unsent_parts out of range".into()))?,
            unsent_utc: parse_opt_ts(self.unsent_utc)?,
            recently_deleted: self.recently_deleted,
            deleted_utc: parse_opt_ts(self.deleted_utc)?,
            reply_to_guid: self.reply_to_guid,
            tapbacks,
            attachment_guids,
        })
    }
}

const ATTACHMENT_COLUMNS: &str = "guid, message_guid, device_path, transfer_name, mime_type, uti, \
    size_bytes, sha256, local_path, rendition_path, rendition_mime_type, rendition_sha256, missing";

struct RawAttachment {
    guid: String,
    message_guid: String,
    device_path: Option<String>,
    transfer_name: Option<String>,
    mime_type: Option<String>,
    uti: Option<String>,
    size_bytes: Option<i64>,
    sha256: Option<String>,
    local_path: Option<String>,
    rendition_path: Option<String>,
    rendition_mime_type: Option<String>,
    rendition_sha256: Option<String>,
    missing: bool,
}

impl RawAttachment {
    fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawAttachment> {
        Ok(RawAttachment {
            guid: r.get(0)?,
            message_guid: r.get(1)?,
            device_path: r.get(2)?,
            transfer_name: r.get(3)?,
            mime_type: r.get(4)?,
            uti: r.get(5)?,
            size_bytes: r.get(6)?,
            sha256: r.get(7)?,
            local_path: r.get(8)?,
            rendition_path: r.get(9)?,
            rendition_mime_type: r.get(10)?,
            rendition_sha256: r.get(11)?,
            missing: r.get(12)?,
        })
    }

    fn into_attachment(self) -> Result<Attachment> {
        let rendition = match (
            self.rendition_path,
            self.rendition_mime_type,
            self.rendition_sha256,
        ) {
            (Some(path), Some(mime_type), Some(sha256)) => Some(Rendition {
                path: PathBuf::from(path),
                mime_type,
                sha256: Sha256Hex(sha256),
            }),
            _ => None,
        };
        Ok(Attachment {
            guid: self.guid,
            message_guid: self.message_guid,
            device_path: self.device_path,
            transfer_name: self.transfer_name,
            mime_type: self.mime_type,
            uti: self.uti,
            size_bytes: self
                .size_bytes
                .map(|n| u64::try_from(n).map_err(|_| VaultError::Corrupt("negative size".into())))
                .transpose()?,
            sha256: self.sha256.map(Sha256Hex),
            local_path: self.local_path.map(PathBuf::from),
            rendition,
            missing: self.missing,
        })
    }
}
