//! Thread listing for the contact / thread picker.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use imessage_database::tables::table::get_connection;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use vault_core::{Handle, Service};

use crate::catalog::Catalog;
use crate::contacts::{ContactBook, table_columns};
use crate::convert;
use crate::error::{IngestError, Result};
use crate::snapshot;

/// SQL condition that is true for rows that are not tapbacks. Tapbacks are stored as message
/// rows with `associated_message_type` 1000 (sticker), 2000–2007 (added) or 3000–3007
/// (removed), matching `imessage-database`'s classification.
pub(crate) const NOT_TAPBACK_SQL: &str = "(m.associated_message_type IS NULL \
     OR NOT (m.associated_message_type = 1000 \
     OR m.associated_message_type BETWEEN 2000 AND 2007 \
     OR m.associated_message_type BETWEEN 3000 AND 3007))";

/// One conversation, as shown in a thread picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSummary {
    /// `chat.guid`, the value to pass in [`IngestOptions::chat_guids`](crate::IngestOptions).
    pub chat_guid: String,
    /// `chat.chat_identifier` (the other party's number / Apple ID, or `chat…` for groups).
    pub chat_identifier: Option<String>,
    /// Group name set by participants, if any.
    pub display_name: Option<String>,
    /// True for group chats.
    pub is_group: bool,
    /// Service recorded on the chat.
    pub service: Service,
    /// Everyone in the chat except the device owner, with contact names when known.
    pub participants: Vec<Handle>,
    /// Number of messages in the chat, not counting tapbacks.
    pub message_count: u64,
    /// Time of the first and last counted message.
    pub first_utc: Option<DateTime<Utc>>,
    /// Time of the last counted message.
    pub last_utc: Option<DateTime<Utc>>,
}

impl ThreadSummary {
    /// A short label: the group name, else participant names (or raw ids) joined by commas.
    pub fn label(&self) -> String {
        if let Some(name) = &self.display_name {
            return name.clone();
        }
        let names: Vec<&str> = self
            .participants
            .iter()
            .map(|h| h.display_name.as_deref().unwrap_or(h.raw.as_str()))
            .collect();
        if names.is_empty() {
            self.chat_identifier
                .clone()
                .unwrap_or_else(|| self.chat_guid.clone())
        } else {
            names.join(", ")
        }
    }
}

/// Lists every chat in `db`, most messages first (ties: most recent first, then GUID).
///
/// `address_book` (iOS `AddressBook.sqlitedb` or macOS `AddressBook-v22.abcddb`) adds contact
/// names to participants. Both files are copied to a temporary folder before SQLite opens them.
/// Use [`list_threads_in`] to choose where those copies go.
pub fn list_threads(db: &Path, address_book: Option<&Path>) -> Result<Vec<ThreadSummary>> {
    list_threads_in(db, address_book, None)
}

/// Like [`list_threads`], with the temporary copies made inside `scratch_parent` (the system
/// temp folder when `None`). A caller that must remove every copy of the source when it is
/// interrupted passes a folder it watches.
pub fn list_threads_in(
    db: &Path,
    address_book: Option<&Path>,
    scratch_parent: Option<&Path>,
) -> Result<Vec<ThreadSummary>> {
    let contacts = match address_book {
        Some(path) => Some(ContactBook::open_with_hashes(path, scratch_parent)?.0),
        None => None,
    };
    let snap = snapshot::take(db, scratch_parent)?;
    let conn = get_connection(&snap.path).map_err(|e| IngestError::db(db, e))?;
    let catalog = Catalog::load(&conn, db)?;
    let stats = chat_stats(&conn, db)?;

    let mut out: Vec<ThreadSummary> = catalog
        .chats
        .iter()
        .map(|chat| {
            let model = catalog.model_chat(chat);
            let (count, first, last) = stats.get(&chat.rowid).copied().unwrap_or((0, None, None));
            ThreadSummary {
                chat_guid: model.guid,
                chat_identifier: chat.chat_identifier.clone(),
                display_name: model.display_name,
                is_group: model.is_group,
                service: model.service,
                participants: model
                    .participants
                    .iter()
                    .map(|key| catalog.model_handle(key, contacts.as_ref()))
                    .collect(),
                message_count: count,
                first_utc: first.and_then(convert::apple_time),
                last_utc: last.and_then(convert::apple_time),
            }
        })
        .collect();

    out.sort_by(|a, b| {
        b.message_count
            .cmp(&a.message_count)
            .then(b.last_utc.cmp(&a.last_utc))
            .then(a.chat_guid.cmp(&b.chat_guid))
    });
    drop(conn);
    Ok(out)
}

/// Per chat `ROWID`: (message count without tapbacks, min date, max date).
type ChatStats = HashMap<i32, (u64, Option<i64>, Option<i64>)>;

fn chat_stats(conn: &Connection, source: &Path) -> Result<ChatStats> {
    let message_cols = table_columns(conn, "message").map_err(|e| IngestError::db(source, e))?;
    let filter = if message_cols.contains("associated_message_type") {
        NOT_TAPBACK_SQL
    } else {
        "1"
    };
    let sql = format!(
        "SELECT j.chat_id, COUNT(DISTINCT m.ROWID), MIN(m.date), MAX(m.date) \
         FROM chat_message_join j JOIN message m ON m.ROWID = j.message_id \
         WHERE {filter} GROUP BY j.chat_id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| IngestError::db(source, e))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                (
                    u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ),
            ))
        })
        .map_err(|e| IngestError::db(source, e))?;
    rows.collect::<rusqlite::Result<ChatStats>>()
        .map_err(|e| IngestError::db(source, e))
}
