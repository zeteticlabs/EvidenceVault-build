//! Imported documents (PDFs, emails, images, text, DOCX): storage, queries and the user's
//! date overlay.
//!
//! A document is stored once per distinct set of bytes (its SHA-256). Its original bytes go
//! into an encrypted blob, its text into the `document_fts` index, and every import record
//! that brought it is kept in `document_sources`. A date the user sets later lives in the
//! `document_dates` overlay; the raw row keeps the date found at import.

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::audit;
use crate::config::BLOBS_DIR;
use crate::error::{Result, VaultError};
use crate::hash::sha256_bytes;
use crate::model::{
    DateSource, DetectedDate, Document, DocumentImport, DocumentKind, EmailMeta, Sha256Hex,
    TextMethod,
};
use crate::query::{DOC_EFFECTIVE_DATE, DOC_FROM, DocumentFilter};
use crate::timefmt::{fmt_ts, parse_opt_ts, parse_ts};
use crate::timeline::ItemKind;
use crate::vault::{BlobOutcome, NoteSink, Vault, raw_digest, store_file_blob, store_record};

/// Bytes status values of the `documents.bytes_status` column.
const BYTES_STORED: &str = "stored";
const BYTES_NOT_OFFERED: &str = "not_offered";
const BYTES_HASH_MISMATCH: &str = "hash_mismatch";
const BYTES_UNREADABLE: &str = "unreadable";

/// What one [`Vault::import_documents`] call did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocImportSummary {
    /// `ExtractionRecord::id` of the import.
    pub record_id: String,
    /// False when this exact record had been imported before.
    pub record_added: bool,
    /// Documents stored for the first time.
    pub documents_added: u64,
    /// Documents whose bytes were already in the vault (same SHA-256); stored once, and this
    /// import is recorded as another source of them.
    pub documents_already_present: u64,
    /// New encrypted blobs written.
    pub blobs_stored: u64,
    /// Documents whose original bytes could not be stored (no file given, unreadable, or not
    /// matching their SHA-256). Their text and details are still kept.
    pub documents_without_bytes: u64,
    /// Of those, how many did not match their recorded SHA-256.
    pub hash_mismatches: u64,
    /// One entry per input document, in input order.
    pub items: Vec<DocImportItem>,
    /// The notes recorded for this import (also kept in the vault, see `Vault::import_notes`).
    pub notes: Vec<String>,
}

/// What happened to one input document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocImportItem {
    /// The vault's id for the document: the input's own id when it was added, or the id of
    /// the document already stored with the same bytes.
    pub id: String,
    pub sha256: Sha256Hex,
    pub original_name: String,
    /// True when this import added the document; false when the same bytes were already in.
    pub added: bool,
    /// True when the vault holds the document's original bytes.
    pub bytes_stored: bool,
}

/// Filters for [`Vault::documents`]. Every filter that is set must match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentQuery {
    /// Only these document kinds; empty means every kind. [`ItemKind::Message`] names no
    /// document, so a list holding only it matches nothing.
    pub kinds: Vec<ItemKind>,
    /// Dated at or after this instant (the user's date when set). Undated documents never
    /// match a date bound.
    pub since: Option<DateTime<Utc>>,
    /// Dated before this instant.
    pub until: Option<DateTime<Utc>>,
    /// Search text as a person types it (title, text, file name, email addresses).
    pub text: Option<String>,
    /// Only documents carrying this tag.
    pub tag: Option<String>,
    /// Leave out documents without a date.
    pub exclude_undated: bool,
    /// Return at most this many (after sorting).
    pub limit: Option<usize>,
}

/// A document's date as found at import and as set by the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDates {
    /// The date found at import (kept in the raw row, never changed).
    pub original_date_utc: Option<DateTime<Utc>>,
    pub original_source: Option<DateSource>,
    /// The date the user set, if any (overlay).
    pub user_date_utc: Option<DateTime<Utc>>,
    /// When the user set it.
    pub user_set_at_utc: Option<DateTime<Utc>>,
}

impl Vault {
    /// Stores one document import: its custody record and every document.
    ///
    /// Idempotent by SHA-256: bytes already in the vault are not stored again (the existing
    /// document keeps its id), but each distinct import record is kept, and the import is
    /// recorded as another source of the document. Original bytes are read from
    /// `Document::local_path`, must hash to `Document::sha256`, and are encrypted into a blob;
    /// a missing, unreadable or mismatching file is noted and the document is kept without
    /// bytes. One transaction: either everything is stored or nothing is.
    pub fn import_documents(&mut self, import: &DocumentImport) -> Result<DocImportSummary> {
        let blobs_dir = self.dir.join(BLOBS_DIR);
        let blob_key = &self.blob_key;
        let tx = self.conn.transaction()?;
        let now = fmt_ts(&Utc::now());
        let rec = &import.record;
        let mut s = DocImportSummary {
            record_id: rec.id.clone(),
            ..DocImportSummary::default()
        };
        let mut notes = NoteSink {
            record_id: &rec.id,
            at: &now,
            notes: Vec::new(),
        };
        let (record_added, record_json) = store_record(&tx, rec, &now)?;
        s.record_added = record_added;

        for doc in &import.documents {
            crate::vault::check_sha256(&doc.sha256)?;
            if doc.id.trim().is_empty() {
                return Err(VaultError::InvalidInput(format!(
                    "document {} has no id",
                    doc.original_name
                )));
            }
            let doc_json = serde_json::to_string(doc)?;
            let content_sha = sha256_bytes(doc_json.as_bytes());
            let existing: Option<(i64, String, String)> = tx
                .query_row(
                    "SELECT seq, id, bytes_status FROM documents WHERE sha256 = ?1",
                    [&doc.sha256.0],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let label = format!("{} ({})", doc.original_name, doc.original_path);
            match existing {
                None => {
                    let id_taken = tx
                        .query_row("SELECT 1 FROM documents WHERE id = ?1", [&doc.id], |_| {
                            Ok(())
                        })
                        .optional()?
                        .is_some();
                    if id_taken {
                        return Err(VaultError::InvalidInput(format!(
                            "document id {} is already used by a document with other bytes",
                            doc.id
                        )));
                    }
                    let status = match &doc.local_path {
                        None => {
                            notes.add_document(
                                &tx,
                                &doc.id,
                                format!("document {label}: no file was given to store; its details and text are kept without the original bytes"),
                            )?;
                            BYTES_NOT_OFFERED
                        }
                        Some(path) => match store_file_blob(
                            &tx,
                            &blobs_dir,
                            blob_key,
                            path,
                            Some(&doc.sha256),
                        )? {
                            BlobOutcome::Stored { new, .. } => {
                                if new {
                                    s.blobs_stored += 1;
                                }
                                BYTES_STORED
                            }
                            BlobOutcome::Mismatch { expected, actual } => {
                                s.hash_mismatches += 1;
                                notes.add_document(
                                    &tx,
                                    &doc.id,
                                    format!("document {label}: file hashes to {actual}, but the import recorded {expected}; bytes not stored"),
                                )?;
                                BYTES_HASH_MISMATCH
                            }
                            BlobOutcome::Unreadable(err) => {
                                notes.add_document(
                                    &tx,
                                    &doc.id,
                                    format!("document {label}: file could not be read ({err}); bytes not stored"),
                                )?;
                                BYTES_UNREADABLE
                            }
                        },
                    };
                    if status != BYTES_STORED {
                        s.documents_without_bytes += 1;
                    }
                    let seq = insert_document(&tx, doc, status, &content_sha, &rec.id)?;
                    tx.execute(
                        "INSERT INTO document_fts (rowid, title, body, names) VALUES (?1, ?2, ?3, ?4)",
                        params![seq, doc.title, doc.text, search_names(doc)],
                    )?;
                    tx.execute(
                        "INSERT INTO document_sources (document_seq, record_id, content_sha256, document_json)
                         VALUES (?1, ?2, ?3, NULL)",
                        params![seq, rec.id, content_sha.0],
                    )?;
                    s.documents_added += 1;
                    s.items.push(DocImportItem {
                        id: doc.id.clone(),
                        sha256: doc.sha256.clone(),
                        original_name: doc.original_name.clone(),
                        added: true,
                        bytes_stored: status == BYTES_STORED,
                    });
                }
                Some((seq, stored_id, status)) => {
                    s.documents_already_present += 1;
                    tx.execute(
                        "INSERT OR IGNORE INTO document_sources (document_seq, record_id, content_sha256, document_json)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![seq, rec.id, content_sha.0, doc_json],
                    )?;
                    // An exact re-import (same document id) needs no note.
                    if stored_id != doc.id {
                        notes.add_document(
                            &tx,
                            &stored_id,
                            format!("document {label} has the same bytes (SHA-256 {}) as document {stored_id} already in the vault; it is stored once", doc.sha256),
                        )?;
                    }
                    let mut bytes_stored = status == BYTES_STORED;
                    if !bytes_stored && let Some(path) = &doc.local_path {
                        match store_file_blob(&tx, &blobs_dir, blob_key, path, Some(&doc.sha256))? {
                            BlobOutcome::Stored { new, .. } => {
                                if new {
                                    s.blobs_stored += 1;
                                }
                                tx.execute(
                                    "UPDATE documents SET bytes_status = 'stored' WHERE seq = ?1",
                                    [seq],
                                )?;
                                bytes_stored = true;
                                notes.add_document(
                                    &tx,
                                    &stored_id,
                                    format!("document {stored_id} had no stored bytes; they were added from {label}"),
                                )?;
                            }
                            BlobOutcome::Mismatch { expected, actual } => {
                                s.hash_mismatches += 1;
                                notes.add_document(
                                    &tx,
                                    &stored_id,
                                    format!("document {label}: file hashes to {actual}, but the import recorded {expected}; bytes not stored"),
                                )?;
                            }
                            BlobOutcome::Unreadable(err) => {
                                notes.add_document(
                                    &tx,
                                    &stored_id,
                                    format!("document {label}: file could not be read ({err}); bytes not stored"),
                                )?;
                            }
                        }
                    }
                    if !bytes_stored {
                        s.documents_without_bytes += 1;
                    }
                    s.items.push(DocImportItem {
                        id: stored_id,
                        sha256: doc.sha256.clone(),
                        original_name: doc.original_name.clone(),
                        added: false,
                        bytes_stored,
                    });
                }
            }
        }

        s.notes = notes.notes;
        let digest = raw_digest(&tx)?;
        audit::append(
            &tx,
            "documents_imported",
            &json!({
                "record_id": rec.id,
                "record_json_sha256": sha256_bytes(record_json.as_bytes()).0,
                "raw_digest": digest.0,
                "record_added": s.record_added,
                "documents_added": s.documents_added,
                "documents_already_present": s.documents_already_present,
                "documents_without_bytes": s.documents_without_bytes,
                "hash_mismatches": s.hash_mismatches,
                "blobs_stored": s.blobs_stored,
            }),
        )?;
        tx.commit()?;
        Ok(s)
    }

    /// Documents matching `q`, with the user's dates applied, in time order (undated last,
    /// in import order).
    pub fn documents(&self, q: &DocumentQuery) -> Result<Vec<Document>> {
        let mut sql = format!("SELECT {DOCUMENT_COLUMNS} FROM {DOC_FROM} WHERE 1 = 1");
        let mut args: Vec<Value> = Vec::new();
        let tags: Vec<String> = q.tag.iter().cloned().collect();
        let filter = DocumentFilter {
            kinds: document_kind_labels(&q.kinds, true),
            since: q.since.as_ref(),
            until: q.until.as_ref(),
            text: q.text.as_deref(),
            tags: &tags,
            exclude_undated: q.exclude_undated,
        };
        if !filter.push(&mut sql, &mut args) {
            return Ok(Vec::new());
        }
        sql.push_str(&format!(
            " ORDER BY {DOC_EFFECTIVE_DATE} IS NULL, {DOC_EFFECTIVE_DATE}, d.seq"
        ));
        if let Some(limit) = q.limit {
            sql.push_str(" LIMIT ?");
            args.push(Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        }
        self.query_documents(&sql, rusqlite::params_from_iter(args))
    }

    /// One document by id, with the user's date applied (if set).
    pub fn document(&self, id: &str) -> Result<Option<Document>> {
        let sql = format!("SELECT {DOCUMENT_COLUMNS} FROM {DOC_FROM} WHERE d.id = ?1");
        Ok(self.query_documents(&sql, [id])?.into_iter().next())
    }

    /// The original bytes of a document, decrypted and checked against its SHA-256.
    /// [`VaultError::NotFound`] for an unknown id; [`VaultError::BlobMissing`] when the vault
    /// does not hold the bytes (see the import notes for why).
    pub fn document_bytes(&self, id: &str) -> Result<Vec<u8>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT sha256, bytes_status FROM documents WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (sha, status) = row.ok_or_else(|| VaultError::NotFound(format!("document {id}")))?;
        let sha = Sha256Hex(sha);
        if status != BYTES_STORED {
            return Err(VaultError::BlobMissing(sha));
        }
        self.read_blob(&sha)
    }

    /// The import records that brought a document, oldest first.
    pub fn document_record_ids(&self, id: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.record_id FROM document_sources s
             JOIN documents d ON d.seq = s.document_seq
             JOIN extraction_records r ON r.id = s.record_id
             WHERE d.id = ?1 ORDER BY r.rowid",
        )?;
        let ids = stmt
            .query_map([id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }

    /// The date found at import and the date the user set, or `None` for an unknown id.
    pub fn document_dates(&self, id: &str) -> Result<Option<DocumentDates>> {
        let row: Option<[Option<String>; 4]> = self
            .conn
            .query_row(
                &format!(
                    "SELECT d.document_date_utc, d.date_source_json, dd.date_utc, dd.set_at_utc
                     FROM {DOC_FROM} WHERE d.id = ?1"
                ),
                [id],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?]),
            )
            .optional()?;
        let Some([date, source, user, set_at]) = row else {
            return Ok(None);
        };
        Ok(Some(DocumentDates {
            original_date_utc: parse_opt_ts(date)?,
            original_source: source.as_deref().map(serde_json::from_str).transpose()?,
            user_date_utc: parse_opt_ts(user)?,
            user_set_at_utc: parse_opt_ts(set_at)?,
        }))
    }

    /// Gives a document the date the user chose. `source` must be [`DateSource::UserSet`].
    ///
    /// This is overlay: the raw row keeps the date found at import (see
    /// [`Vault::document_dates`]), and the change is recorded in the audit log with the date
    /// it replaces. Returns the document as it now reads.
    pub fn set_document_date(
        &mut self,
        id: &str,
        date: DateTime<Utc>,
        source: DateSource,
    ) -> Result<Document> {
        if source != DateSource::UserSet {
            return Err(VaultError::InvalidInput(
                "only a date the user sets can be stored over a document's date".into(),
            ));
        }
        let tx = self.conn.transaction()?;
        let previous: Option<Option<String>> = tx
            .query_row(
                &format!("SELECT {DOC_EFFECTIVE_DATE} FROM {DOC_FROM} WHERE d.id = ?1"),
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let previous = previous.ok_or_else(|| VaultError::NotFound(format!("document {id}")))?;
        let date_text = fmt_ts(&date);
        tx.execute(
            "INSERT INTO document_dates (document_id, date_utc, source_json, set_at_utc)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(document_id) DO UPDATE SET
                date_utc = excluded.date_utc, source_json = excluded.source_json,
                set_at_utc = excluded.set_at_utc",
            params![
                id,
                date_text,
                serde_json::to_string(&source)?,
                fmt_ts(&Utc::now())
            ],
        )?;
        audit::append(
            &tx,
            "document_date_set",
            &json!({ "document_id": id, "date_utc": date_text, "previous_date_utc": previous }),
        )?;
        tx.commit()?;
        self.document(id)?
            .ok_or_else(|| VaultError::NotFound(format!("document {id}")))
    }

    /// Removes the user's date from a document, so the date found at import applies again.
    /// Returns false when no date had been set.
    pub fn clear_document_date(&mut self, id: &str) -> Result<bool> {
        let tx = self.conn.transaction()?;
        let removed = tx.execute("DELETE FROM document_dates WHERE document_id = ?1", [id])?;
        if removed > 0 {
            audit::append(&tx, "document_date_cleared", &json!({ "document_id": id }))?;
        }
        tx.commit()?;
        Ok(removed > 0)
    }

    pub(crate) fn query_documents<P: rusqlite::Params>(
        &self,
        sql: &str,
        args: P,
    ) -> Result<Vec<Document>> {
        Ok(self
            .query_documents_inner(sql, args, false)?
            .into_iter()
            .map(|(_, d)| d)
            .collect())
    }

    /// Like `query_documents`, for a query that selects `d.seq` after [`DOCUMENT_COLUMNS`].
    pub(crate) fn query_documents_with_seq<P: rusqlite::Params>(
        &self,
        sql: &str,
        args: P,
    ) -> Result<Vec<(i64, Document)>> {
        self.query_documents_inner(sql, args, true)
    }

    fn query_documents_inner<P: rusqlite::Params>(
        &self,
        sql: &str,
        args: P,
        with_seq: bool,
    ) -> Result<Vec<(i64, Document)>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(args, |r| {
            Ok((
                RawDocument::from_row(r)?,
                r.get::<_, Option<String>>(DOC_RAW_COLUMN_COUNT)?,
                r.get::<_, Option<String>>(DOC_RAW_COLUMN_COUNT + 1)?,
                if with_seq {
                    r.get::<_, i64>(DOC_RAW_COLUMN_COUNT + 2)?
                } else {
                    0
                },
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (raw, user_date, user_source, seq) = row?;
            let mut doc = raw.into_document()?;
            if let Some(date) = user_date {
                doc.document_date_utc = Some(parse_ts(&date)?);
                doc.date_source = Some(match user_source {
                    Some(s) => serde_json::from_str(&s)?,
                    None => DateSource::UserSet,
                });
            }
            out.push((seq, doc));
        }
        Ok(out)
    }
}

/// What [`check_documents`] found.
pub(crate) struct DocumentCheck {
    pub checked: u64,
    pub altered: Vec<String>,
    pub without_bytes: Vec<String>,
}

/// Re-hashes every document from its raw row and checks that every document claiming stored
/// bytes has a blob listed.
pub(crate) fn check_documents(conn: &Connection) -> Result<DocumentCheck> {
    let mut out = DocumentCheck {
        checked: 0,
        altered: Vec::new(),
        without_bytes: Vec::new(),
    };
    let sql = format!("SELECT {DOC_RAW_COLUMNS}, d.content_sha256 FROM documents d ORDER BY d.seq");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok((
            RawDocument::from_row(r)?,
            r.get::<_, String>(DOC_RAW_COLUMN_COUNT)?,
        ))
    })?;
    for row in rows {
        let (raw, recorded) = row?;
        out.checked += 1;
        let id = raw.id.clone();
        let intact = match raw.into_document() {
            Ok(d) => sha256_bytes(serde_json::to_string(&d)?.as_bytes()).0 == recorded,
            Err(_) => false,
        };
        if !intact {
            out.altered.push(id);
        }
    }
    let mut stmt = conn.prepare(
        "SELECT d.id FROM documents d
         WHERE (d.bytes_status = 'stored'
                AND NOT EXISTS (SELECT 1 FROM blobs b WHERE b.sha256 = d.sha256))
            OR d.bytes_status NOT IN ('stored', 'not_offered', 'hash_mismatch', 'unreadable')
         ORDER BY d.id",
    )?;
    out.without_bytes = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(out)
}

/// The kind label stored in `documents.kind` (and used by [`ItemKind`]).
pub(crate) fn document_kind_label(kind: &DocumentKind) -> &'static str {
    ItemKind::of_document(kind).label()
}

/// Document kind labels for a kinds filter. `None` means every kind: the list is empty and
/// `empty_means_all`, or it names every document kind.
pub(crate) fn document_kind_labels(
    kinds: &[ItemKind],
    empty_means_all: bool,
) -> Option<Vec<&'static str>> {
    if kinds.is_empty() && empty_means_all {
        return None;
    }
    let mut labels: Vec<&'static str> = kinds
        .iter()
        .filter(|k| **k != ItemKind::Message && **k != ItemKind::Recording)
        .map(|k| k.label())
        .collect();
    labels.sort_unstable();
    labels.dedup();
    Some(labels)
}

/// File name, email addresses, subject and attachment names, for the search index.
fn search_names(doc: &Document) -> String {
    let mut parts = vec![doc.original_name.clone()];
    if let Some(e) = &doc.email {
        parts.extend(e.from.iter().cloned());
        parts.extend(e.to.iter().cloned());
        parts.extend(e.cc.iter().cloned());
        parts.extend(e.subject.iter().cloned());
        parts.extend(e.attachment_names.iter().cloned());
    }
    parts.join("\n")
}

fn insert_document(
    tx: &rusqlite::Transaction<'_>,
    d: &Document,
    bytes_status: &str,
    content_sha: &Sha256Hex,
    record_id: &str,
) -> Result<i64> {
    tx.execute(
        "INSERT INTO documents (id, sha256, size_bytes, original_name, original_path, kind,
            kind_json, mime_type, title, text, text_method_json, document_date_utc,
            date_source_json, detected_dates_json, email_json, page_count, local_path,
            notes_json, bytes_status, content_sha256, first_record_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
            ?18, ?19, ?20, ?21)",
        params![
            d.id,
            d.sha256.0,
            crate::vault::to_i64(d.size_bytes, "document size")?,
            d.original_name,
            d.original_path,
            document_kind_label(&d.kind),
            serde_json::to_string(&d.kind)?,
            d.mime_type,
            d.title,
            d.text,
            serde_json::to_string(&d.text_method)?,
            d.document_date_utc.as_ref().map(fmt_ts),
            d.date_source
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            serde_json::to_string(&d.detected_dates)?,
            d.email.as_ref().map(serde_json::to_string).transpose()?,
            d.page_count.map(i64::from),
            d.local_path.as_ref().map(|p| p.display().to_string()),
            serde_json::to_string(&d.notes)?,
            bytes_status,
            content_sha.0,
            record_id,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

/// Raw document columns [`RawDocument::from_row`] reads (table aliased `d`).
pub(crate) const DOC_RAW_COLUMNS: &str = "d.id, d.sha256, d.size_bytes, d.original_name, \
    d.original_path, d.kind_json, d.mime_type, d.title, d.text, d.text_method_json, \
    d.document_date_utc, d.date_source_json, d.detected_dates_json, d.email_json, \
    d.page_count, d.local_path, d.notes_json";

/// How many columns [`DOC_RAW_COLUMNS`] lists.
pub(crate) const DOC_RAW_COLUMN_COUNT: usize = 17;

/// Raw columns plus the user's date overlay (needs [`DOC_FROM`]).
pub(crate) const DOCUMENT_COLUMNS: &str = "d.id, d.sha256, d.size_bytes, d.original_name, \
    d.original_path, d.kind_json, d.mime_type, d.title, d.text, d.text_method_json, \
    d.document_date_utc, d.date_source_json, d.detected_dates_json, d.email_json, \
    d.page_count, d.local_path, d.notes_json, dd.date_utc, dd.source_json";

/// A document row before its JSON and timestamp columns are decoded.
pub(crate) struct RawDocument {
    id: String,
    sha256: String,
    size_bytes: i64,
    original_name: String,
    original_path: String,
    kind_json: String,
    mime_type: Option<String>,
    title: String,
    text: Option<String>,
    text_method_json: String,
    document_date_utc: Option<String>,
    date_source_json: Option<String>,
    detected_dates_json: String,
    email_json: Option<String>,
    page_count: Option<i64>,
    local_path: Option<String>,
    notes_json: String,
}

impl RawDocument {
    pub(crate) fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawDocument> {
        Ok(RawDocument {
            id: r.get(0)?,
            sha256: r.get(1)?,
            size_bytes: r.get(2)?,
            original_name: r.get(3)?,
            original_path: r.get(4)?,
            kind_json: r.get(5)?,
            mime_type: r.get(6)?,
            title: r.get(7)?,
            text: r.get(8)?,
            text_method_json: r.get(9)?,
            document_date_utc: r.get(10)?,
            date_source_json: r.get(11)?,
            detected_dates_json: r.get(12)?,
            email_json: r.get(13)?,
            page_count: r.get(14)?,
            local_path: r.get(15)?,
            notes_json: r.get(16)?,
        })
    }

    pub(crate) fn into_document(self) -> Result<Document> {
        let kind: DocumentKind = serde_json::from_str(&self.kind_json)?;
        let text_method: TextMethod = serde_json::from_str(&self.text_method_json)?;
        let date_source: Option<DateSource> = self
            .date_source_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let detected_dates: Vec<DetectedDate> = serde_json::from_str(&self.detected_dates_json)?;
        let email: Option<EmailMeta> = self
            .email_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let notes: Vec<String> = serde_json::from_str(&self.notes_json)?;
        Ok(Document {
            id: self.id,
            sha256: Sha256Hex(self.sha256),
            size_bytes: u64::try_from(self.size_bytes)
                .map_err(|_| VaultError::Corrupt("negative document size".into()))?,
            original_name: self.original_name,
            original_path: self.original_path,
            kind,
            mime_type: self.mime_type,
            title: self.title,
            text: self.text,
            text_method,
            document_date_utc: parse_opt_ts(self.document_date_utc)?,
            date_source,
            detected_dates,
            email,
            page_count: self
                .page_count
                .map(|n| {
                    u32::try_from(n)
                        .map_err(|_| VaultError::Corrupt("page count out of range".into()))
                })
                .transpose()?,
            local_path: self.local_path.map(PathBuf::from),
            notes,
        })
    }
}
