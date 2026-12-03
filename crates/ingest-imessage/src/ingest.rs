//! The main extraction: messages, tapbacks, edits, attachments and contacts.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use imessage_database::message_types::edited::EditStatus;
use imessage_database::message_types::variants::{TapbackAction, Variant};
use imessage_database::tables::attachment::Attachment as DbAttachment;
use imessage_database::tables::capabilities::Capabilities;
use imessage_database::tables::messages::Message as DbMessage;
use imessage_database::tables::table::get_connection;
use imessage_database::util::query_context::QueryContext;
use serde::{Deserialize, Serialize};
use vault_core::{
    Attachment, EditVersion, ExtractionRecord, HashedFile, Message, MessageExtraction, Tapback,
};

use crate::catalog::{Catalog, DbChat};
use crate::contacts::{ContactBook, handle_matches, table_columns};
use crate::convert;
use crate::error::{IngestError, Result};
use crate::snapshot;
use crate::source::AttachmentSource;

/// What to extract. Empty lists mean "no restriction".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngestOptions {
    /// Only these chats (`chat.guid`, as listed by [`list_threads`](crate::list_threads)).
    pub chat_guids: Vec<String>,
    /// Only chats (1:1 and group) in which one of these people takes part. Phone numbers in any
    /// format match by digits, falling back to the last ten digits; emails / Apple IDs match
    /// ignoring case. Combined with `chat_guids` as a union.
    pub handles: Vec<String>,
    /// Keep messages sent at or after this instant.
    pub since: Option<DateTime<Utc>>,
    /// Keep messages sent strictly before this instant (half-open range).
    pub until: Option<DateTime<Utc>>,
}

impl IngestOptions {
    fn is_selecting(&self) -> bool {
        !self.chat_guids.is_empty() || !self.handles.is_empty()
    }

    fn in_range(&self, at: DateTime<Utc>) -> bool {
        self.since.is_none_or(|since| at >= since) && self.until.is_none_or(|until| at < until)
    }

    /// The selection in words, for the extraction record.
    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if !self.chat_guids.is_empty() {
            parts.push(format!("chats: {}", self.chat_guids.join(", ")));
        }
        if !self.handles.is_empty() {
            parts.push(format!("people: {}", self.handles.join(", ")));
        }
        if parts.is_empty() {
            parts.push("all chats".to_string());
        }
        match (self.since, self.until) {
            (Some(s), Some(u)) => parts.push(format!(
                "sent from {} up to (not including) {}",
                s.to_rfc3339(),
                u.to_rfc3339()
            )),
            (Some(s), None) => parts.push(format!("sent from {}", s.to_rfc3339())),
            (None, Some(u)) => parts.push(format!("sent before {}", u.to_rfc3339())),
            (None, None) => parts.push("all dates".to_string()),
        }
        parts.join("; ")
    }
}

/// Collects warnings for the record, keeping at most [`NoteLog::PER_KIND`] lines per kind and
/// a count of the rest, so a phone with thousands of offloaded photos stays readable.
#[derive(Default)]
struct NoteLog {
    notes: Vec<String>,
    counts: BTreeMap<&'static str, usize>,
}

impl NoteLog {
    const PER_KIND: usize = 25;

    fn warn(&mut self, kind: &'static str, text: String) {
        let count = self.counts.entry(kind).or_default();
        *count += 1;
        if *count <= Self::PER_KIND {
            self.notes.push(text);
        }
    }

    fn finish(mut self) -> Vec<String> {
        for (kind, count) in &self.counts {
            if *count > Self::PER_KIND {
                self.notes.push(format!(
                    "... and {} more: {kind} ({count} in total)",
                    count - Self::PER_KIND
                ));
            }
        }
        self.notes
    }
}

/// Adds hashes to the record unless an entry with the same digest is already there (the CLI
/// may already have listed the file under its backup path).
fn add_source_files(record: &mut ExtractionRecord, hashes: &[HashedFile]) {
    for hashed in hashes {
        if !record
            .source_files
            .iter()
            .any(|f| f.sha256 == hashed.sha256)
        {
            record.source_files.push(hashed.clone());
        }
    }
}

/// Key prefix of a sender the database does not identify (a received row whose `handle_id`
/// is 0 or points at no handle row, in a chat with more than one participant), followed by
/// the row's `handle_id`. Such a handle's `raw` is empty: nothing was stored on the device.
pub const UNKNOWN_SENDER_KEY_PREFIX: &str = "unknown-handle-";

/// Reads `db` (an `sms.db` or `chat.db`) into a [`MessageExtraction`].
///
/// - `address_book`: optional iOS `AddressBook.sqlitedb` or macOS `AddressBook-v22.abcddb`.
/// - `source`: where attachment files come from.
/// - `work_dir`: attachments are copied to `work_dir/attachments/<guid>/`, JPEG renditions of
///   HEIC images to `work_dir/renditions/<guid>.jpg`. Temporary database copies are made in
///   `work_dir` and removed before returning. The caller owns and cleans `work_dir`.
/// - `record`: the chain-of-custody record started by the caller. This function adds the
///   hashes of the database (and its `-wal`) and address book it read (unless the same digest
///   is already listed), fills `selection` when it is empty, and appends warnings to `notes`.
///
/// Tapbacks are attached to the message they react to and never appear as messages. Messages
/// are sorted by `sent_utc`, then `source_rowid`.
pub fn ingest(
    db: &Path,
    address_book: Option<&Path>,
    options: &IngestOptions,
    source: &dyn AttachmentSource,
    work_dir: &Path,
    mut record: ExtractionRecord,
) -> Result<MessageExtraction> {
    fs::create_dir_all(work_dir).map_err(|e| IngestError::io(work_dir, e))?;
    let mut log = NoteLog::default();

    let snap = snapshot::take(db, Some(work_dir))?;
    add_source_files(&mut record, &snap.hashes);
    if snap.changed_while_reading {
        log.warn(
            "source changed while reading",
            format!(
                "{} changed while it was being copied (another program was writing to it); the \
                 recorded hashes are of the exact copy that was read.",
                db.display()
            ),
        );
    }

    let contacts = match address_book {
        Some(path) => {
            let (book, book_snap) = ContactBook::open_with_hashes(path, Some(work_dir))?;
            add_source_files(&mut record, &book_snap.hashes);
            if book_snap.changed_while_reading {
                log.warn(
                    "source changed while reading",
                    format!(
                        "{} changed while it was being copied; the recorded hashes are of the \
                         exact copy that was read.",
                        path.display()
                    ),
                );
            }
            Some(book)
        }
        None => None,
    };

    let conn = get_connection(&snap.path).map_err(|e| IngestError::db(db, e))?;
    let caps = Capabilities::determine(&conn).map_err(|e| IngestError::db(db, e))?;
    let catalog = Catalog::load(&conn, db)?;
    let deleted = if caps.recoverable_messages {
        recoverable_messages(&conn, db)?
    } else {
        HashMap::new()
    };

    // Which chats are selected.
    let mut selected: BTreeSet<i32> = BTreeSet::new();
    for guid in &options.chat_guids {
        let chat = catalog
            .chats
            .iter()
            .find(|c| &c.guid == guid)
            .ok_or_else(|| IngestError::UnknownChat(guid.clone()))?;
        selected.insert(chat.rowid);
    }
    for filter in &options.handles {
        let matched: HashSet<i32> = catalog
            .handles
            .iter()
            .filter(|(_, h)| handle_matches(filter, &h.id))
            .map(|(rowid, _)| *rowid)
            .collect();
        if matched.is_empty() {
            log.warn(
                "unmatched person filter",
                format!("No handle in the database matches \"{filter}\"."),
            );
        }
        for chat in &catalog.chats {
            if chat.participants.iter().any(|p| matched.contains(p)) {
                selected.insert(chat.rowid);
            }
        }
    }

    let mut reader = Reader {
        conn: &conn,
        caps: &caps,
        catalog: &catalog,
        source,
        work_dir,
        log: &mut log,
        handle_keys: BTreeSet::new(),
        chat_rowids: BTreeSet::new(),
        attachments: Vec::new(),
        attachment_guids: HashSet::new(),
        heic_without_sips: 0,
        recently_deleted: 0,
        deleted: &deleted,
    };

    let tapbacks =
        DbMessage::tapbacks_by_target(&conn, &caps).map_err(|e| IngestError::db(db, e))?;

    let mut messages: Vec<Message> = Vec::new();
    if !options.is_selecting() || !selected.is_empty() {
        let mut context = QueryContext::default();
        if options.is_selecting() {
            context.set_selected_chat_ids(selected.clone());
        }
        let mut stmt =
            DbMessage::stream_rows(&conn, &caps, &context).map_err(|e| IngestError::db(db, e))?;
        let rows = DbMessage::rows(&mut stmt, []).map_err(|e| IngestError::db(db, e))?;
        let mut seen: HashSet<i32> = HashSet::new();
        for row in rows {
            let msg = match row {
                Ok(msg) => msg,
                Err(e) => {
                    reader.log.warn(
                        "unreadable message rows",
                        format!("Skipped a message row: {e}"),
                    );
                    continue;
                }
            };
            // A message joined to several chats comes back once per chat; keep the first.
            if !seen.insert(msg.rowid) || msg.is_tapback() {
                continue;
            }
            let Some(sent) = convert::apple_time(msg.date) else {
                reader.log.warn(
                    "unreadable message rows",
                    format!(
                        "Skipped message {} (row {}): its date {} cannot be read.",
                        msg.guid, msg.rowid, msg.date
                    ),
                );
                continue;
            };
            if !options.in_range(sent) {
                continue;
            }
            let targeted = tapbacks.get(&msg.guid);
            messages.push(reader.message(&msg, sent, targeted));
        }
    }

    if options.is_selecting() {
        reader.chat_rowids.extend(selected.iter().copied());
    }
    if reader.recently_deleted > 0 {
        reader.log.warn(
            "recently deleted",
            format!(
                "{} included message(s) were in the device's Recently Deleted folder \
                 (chat_recoverable_message_join).",
                reader.recently_deleted
            ),
        );
    }
    if reader.heic_without_sips > 0 {
        reader.log.warn(
            "no rendition",
            format!(
                "{} HEIC/HEIF image(s) were kept as the original files without a JPEG copy, \
                 because this computer has no HEIC converter. Exhibits list each \
                 one by file name and SHA-256 instead of showing the picture.{}",
                reader.heic_without_sips,
                if cfg!(windows) {
                    " On Windows, installing the free \"HEIF Image Extensions\" and \"HEVC \
                     Video Extensions\" from the Microsoft Store and importing again adds the \
                     pictures."
                } else {
                    ""
                }
            ),
        );
    }

    // Chats and the handles they mention.
    let chats: Vec<_> = reader
        .chat_rowids
        .iter()
        .filter_map(|rowid| catalog.chat(*rowid))
        .map(|chat| catalog.model_chat(chat))
        .collect();
    for chat in &chats {
        reader.handle_keys.extend(chat.participants.iter().cloned());
    }
    let handles = reader
        .handle_keys
        .iter()
        .map(|key| catalog.model_handle(key, contacts.as_ref()))
        .collect();
    let attachments = std::mem::take(&mut reader.attachments);
    drop(reader);
    // Close the database before its snapshot folder is removed.
    drop(conn);
    drop(snap);

    messages.sort_by(|a, b| {
        a.sent_utc
            .cmp(&b.sent_utc)
            .then(a.source_rowid.cmp(&b.source_rowid))
    });

    if record.selection.is_none() {
        record.selection = Some(options.describe());
    }
    record.notes.extend(log.finish());

    Ok(MessageExtraction {
        record,
        handles,
        chats,
        messages,
        attachments,
    })
}

/// Every row of `chat_recoverable_message_join` ("Recently Deleted"): `message.ROWID` to the
/// stored `delete_date` (`None` when the column is missing, `NULL` or `0`). A message joined to
/// several chats keeps its earliest non-zero date.
fn recoverable_messages(
    conn: &rusqlite::Connection,
    db: &Path,
) -> Result<HashMap<i32, Option<i64>>> {
    const TABLE: &str = "chat_recoverable_message_join";
    let columns = table_columns(conn, TABLE).map_err(|e| IngestError::db(db, e))?;
    let date_col = if columns.contains("delete_date") {
        "delete_date"
    } else {
        "NULL"
    };
    let mut stmt = conn
        .prepare(&format!("SELECT message_id, {date_col} FROM {TABLE}"))
        .map_err(|e| IngestError::db(db, e))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i32>(0)?, row.get::<_, Option<i64>>(1)?))
        })
        .map_err(|e| IngestError::db(db, e))?;
    let mut out: HashMap<i32, Option<i64>> = HashMap::new();
    for row in rows {
        let (rowid, stamp) = row.map_err(|e| IngestError::db(db, e))?;
        let stamp = stamp.filter(|s| *s != 0);
        let entry = out.entry(rowid).or_insert(stamp);
        *entry = match (*entry, stamp) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    Ok(out)
}

/// Per-run state for turning database rows into model values.
struct Reader<'a> {
    conn: &'a rusqlite::Connection,
    caps: &'a Capabilities,
    catalog: &'a Catalog,
    source: &'a dyn AttachmentSource,
    work_dir: &'a Path,
    log: &'a mut NoteLog,
    /// Every handle key referenced so far.
    handle_keys: BTreeSet<String>,
    /// Every chat referenced so far.
    chat_rowids: BTreeSet<i32>,
    attachments: Vec<Attachment>,
    attachment_guids: HashSet<String>,
    heic_without_sips: usize,
    recently_deleted: usize,
    /// `chat_recoverable_message_join`: message ROWID to its stored delete date.
    deleted: &'a HashMap<i32, Option<i64>>,
}

impl Reader<'_> {
    /// The model key of whoever sent a row that is not from the device owner. Falls back to the
    /// only participant of a 1:1 chat when the row has no usable `handle_id`, and to a marker
    /// key when even that is unknown.
    fn sender_key(&mut self, handle_id: Option<i32>, chat: Option<&DbChat>) -> String {
        let key = handle_id
            .and_then(|id| self.catalog.handle_key(id))
            .map(str::to_string)
            .or_else(|| {
                let keys = chat.map(|c| self.catalog.participant_keys(c))?;
                match keys.as_slice() {
                    [only] => Some(only.clone()),
                    _ => None,
                }
            })
            .unwrap_or_else(|| format!("{UNKNOWN_SENDER_KEY_PREFIX}{}", handle_id.unwrap_or(0)));
        self.handle_keys.insert(key.clone());
        key
    }

    fn message(
        &mut self,
        msg: &DbMessage,
        sent: DateTime<Utc>,
        targeted: Option<&HashMap<usize, Vec<DbMessage>>>,
    ) -> Message {
        let chat = msg.chat_rowid().and_then(|id| self.catalog.chat(id));
        if let Some(chat) = chat {
            self.chat_rowids.insert(chat.rowid);
        }
        let recoverable = self.deleted.get(&msg.rowid);
        let recently_deleted = msg.is_deleted() || recoverable.is_some();
        if recently_deleted {
            self.recently_deleted += 1;
        }
        let deleted_utc = recoverable
            .copied()
            .flatten()
            .and_then(convert::optional_apple_time);
        let is_from_me = msg.is_from_me();
        let sender = (!is_from_me).then(|| self.sender_key(msg.handle_id, chat));

        // Edits and unsends.
        let unsent = msg.is_fully_unsent();
        let mut unsent_parts = 0u32;
        let mut edit_history = Vec::new();
        let mut any_edited_part = false;
        let mut latest_edit_text = None;
        if let Some(parts) = &msg.edited_parts {
            for part in &parts.parts {
                match part.status {
                    EditStatus::Edited => {
                        any_edited_part = true;
                        let n = part.edit_history.len();
                        for event in part.edit_history.iter().take(n.saturating_sub(1)) {
                            edit_history.push(EditVersion {
                                text: Some(event.text.clone()),
                                at_utc: convert::optional_apple_time(event.date),
                            });
                        }
                        if let Some(last) = part.edit_history.last() {
                            latest_edit_text = Some(last.text.clone());
                        }
                    }
                    EditStatus::Unsent if !unsent => unsent_parts += 1,
                    _ => {}
                }
            }
            edit_history.sort_by_key(|v| v.at_utc);
        } else if msg.is_edited() {
            self.log.warn(
                "undecodable edit history",
                format!(
                    "Message {} is marked edited but its edit history (message_summary_info) \
                     could not be decoded.",
                    msg.guid
                ),
            );
            any_edited_part = true;
        }
        // `date_edited` is the time of the last edit or unsend. It is an edit time only when a
        // part was edited; on a fully unsent row (or one where parts were unsent and none
        // edited) it is the unsend time, and the message is not "edited".
        let edited_utc = if any_edited_part {
            convert::optional_apple_time(msg.date_edited)
        } else {
            None
        };
        let unsent_utc = if unsent || (unsent_parts > 0 && !any_edited_part) {
            convert::optional_apple_time(msg.date_edited)
        } else {
            None
        };

        let mut text = convert::clean_text(msg.text.clone());
        if text.is_none() && !unsent {
            text = convert::clean_text(latest_edit_text);
        }

        let tapbacks = targeted
            .map(|by_part| self.tapbacks(by_part, chat))
            .unwrap_or_default();

        let attachment_guids = self.attachments_of(msg);

        Message {
            guid: msg.guid.clone(),
            source_rowid: i64::from(msg.rowid),
            chat_guid: chat.map(|c| c.guid.clone()),
            sender,
            is_from_me,
            service: convert::service(msg.service.as_deref()),
            sent_utc: sent,
            delivered_utc: convert::optional_apple_time(msg.date_delivered),
            read_utc: convert::optional_apple_time(msg.date_read),
            edited_utc,
            text,
            subject: msg.subject.clone().filter(|s| !s.trim().is_empty()),
            edit_history,
            unsent,
            unsent_parts,
            unsent_utc,
            recently_deleted,
            deleted_utc,
            reply_to_guid: msg.thread_originator_guid.clone(),
            tapbacks,
            attachment_guids,
        }
    }

    /// Tapbacks on one message, oldest first.
    fn tapbacks(
        &mut self,
        by_part: &HashMap<usize, Vec<DbMessage>>,
        chat: Option<&DbChat>,
    ) -> Vec<Tapback> {
        let mut rows: Vec<&DbMessage> = by_part.values().flatten().collect();
        rows.sort_by_key(|t| (t.date, t.rowid));
        let mut out = Vec::new();
        for row in rows {
            let Variant::Tapback(_, action, kind) = row.variant() else {
                continue;
            };
            let Some(at_utc) = convert::apple_time(row.date) else {
                continue;
            };
            let from = (!row.is_from_me()).then(|| self.sender_key(row.handle_id, chat));
            out.push(Tapback {
                from,
                kind: convert::tapback_kind(&kind),
                removed: matches!(action, TapbackAction::Removed),
                at_utc,
            });
        }
        out
    }

    /// Reads, fetches and hashes a message's attachments; returns their GUIDs in order.
    fn attachments_of(&mut self, msg: &DbMessage) -> Vec<String> {
        if !msg.has_attachments() {
            return Vec::new();
        }
        let rows = match DbAttachment::from_message(self.conn, msg, self.caps) {
            Ok(rows) => rows,
            Err(e) => {
                self.log.warn(
                    "unreadable attachment rows",
                    format!(
                        "Could not read the attachments of message {}: {e}",
                        msg.guid
                    ),
                );
                return Vec::new();
            }
        };
        let mut guids = Vec::new();
        for row in rows {
            let guid = row
                .guid
                .clone()
                .filter(|g| !g.trim().is_empty())
                .unwrap_or_else(|| format!("attachment-rowid-{}", row.rowid));
            guids.push(guid.clone());
            if self.attachment_guids.insert(guid.clone()) {
                let attachment = self.attachment(&row, guid, &msg.guid);
                self.attachments.push(attachment);
            }
        }
        guids
    }

    fn attachment(&mut self, row: &DbAttachment, guid: String, message_guid: &str) -> Attachment {
        let mut out = Attachment {
            guid,
            message_guid: message_guid.to_string(),
            device_path: row.filename.clone(),
            transfer_name: row.transfer_name.clone(),
            mime_type: row.mime_type.clone(),
            uti: row.uti.clone(),
            size_bytes: u64::try_from(row.total_bytes).ok().filter(|n| *n > 0),
            sha256: None,
            local_path: None,
            rendition: None,
            missing: false,
        };
        let folder = convert::safe_file_name(&out.guid);

        let Some(device_path) = row.filename.as_deref().filter(|p| !p.trim().is_empty()) else {
            out.missing = true;
            self.log.warn(
                "missing attachments",
                format!(
                    "Attachment {} of message {message_guid} has no file path in the database.",
                    out.guid
                ),
            );
            return out;
        };

        let dest_dir = self.work_dir.join("attachments").join(&folder);
        match self.source.fetch(device_path, &dest_dir) {
            Ok(Some((path, hashed))) => {
                out.sha256 = Some(hashed.sha256);
                out.local_path = Some(path);
            }
            Ok(None) => {
                out.missing = true;
                self.log.warn(
                    "missing attachments",
                    format!(
                        "Attachment {} ({device_path}) of message {message_guid} is named in the \
                         database but its file is not in the source.",
                        out.guid
                    ),
                );
            }
            Err(e) => {
                out.missing = true;
                self.log.warn(
                    "missing attachments",
                    format!(
                        "Attachment {} ({device_path}) of message {message_guid} could not be \
                         read: {e}",
                        out.guid
                    ),
                );
            }
        }

        if let Some(local) = out.local_path.clone()
            && convert::is_heic(
                out.mime_type.as_deref(),
                out.uti.as_deref(),
                Some(device_path),
            )
        {
            let jpeg = self
                .work_dir
                .join("renditions")
                .join(format!("{folder}.jpg"));
            match convert::heic_to_jpeg(&local, &jpeg) {
                Ok(Some(rendition)) => out.rendition = Some(rendition),
                Ok(None) => self.heic_without_sips += 1,
                Err(e) => self.log.warn(
                    "failed renditions",
                    format!("No JPEG copy of attachment {}: {e}", out.guid),
                ),
            }
        }
        out
    }
}
