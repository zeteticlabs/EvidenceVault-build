//! Handles and chats of one messages database, loaded once and mapped to the model.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use imessage_database::tables::chat_handle::ChatToHandle;
use rusqlite::Connection;
use vault_core::{Chat, Handle};

use crate::contacts::{ContactBook, table_columns};
use crate::convert;
use crate::error::{IngestError, Result};

/// `chat.style` value Messages uses for group chats (1:1 chats use 45).
const GROUP_STYLE: i64 = 43;

/// One row of the `handle` table.
#[derive(Clone, Debug)]
pub(crate) struct DbHandle {
    pub id: String,
    pub service: Option<String>,
}

/// One row of the `chat` table plus its participants.
#[derive(Clone, Debug)]
pub(crate) struct DbChat {
    pub rowid: i32,
    pub guid: String,
    pub chat_identifier: Option<String>,
    pub display_name: Option<String>,
    pub service_name: Option<String>,
    pub style: Option<i64>,
    /// `handle.ROWID`s from `chat_handle_join`, ascending.
    pub participants: Vec<i32>,
}

/// Every handle and chat in the database.
pub(crate) struct Catalog {
    pub handles: HashMap<i32, DbHandle>,
    /// Ordered by `chat.ROWID`.
    pub chats: Vec<DbChat>,
}

impl Catalog {
    /// Loads handles, chats and chat participants. `source` is only used in error messages.
    pub fn load(conn: &Connection, source: &Path) -> Result<Catalog> {
        let db_err = |e: &dyn std::fmt::Display| IngestError::db(source, e);

        let handle_cols = table_columns(conn, "handle").map_err(|e| db_err(&e))?;
        let service_col = if handle_cols.contains("service") {
            "service"
        } else {
            "NULL"
        };
        let mut stmt = conn
            .prepare(&format!("SELECT ROWID, id, {service_col} FROM handle"))
            .map_err(|e| db_err(&e))?;
        let handles = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i32>(0)?,
                    DbHandle {
                        id: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        service: row.get(2)?,
                    },
                ))
            })
            .map_err(|e| db_err(&e))?
            .collect::<rusqlite::Result<HashMap<_, _>>>()
            .map_err(|e| db_err(&e))?;

        let chat_cols = table_columns(conn, "chat").map_err(|e| db_err(&e))?;
        let pick = |name: &str| {
            if chat_cols.contains(name) {
                name.to_string()
            } else {
                "NULL".to_string()
            }
        };
        let sql = format!(
            "SELECT ROWID, guid, {}, {}, {}, {} FROM chat ORDER BY ROWID",
            pick("chat_identifier"),
            pick("display_name"),
            pick("service_name"),
            pick("style"),
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| db_err(&e))?;
        let mut chats = stmt
            .query_map([], |row| {
                Ok(DbChat {
                    rowid: row.get(0)?,
                    guid: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    chat_identifier: row.get(2)?,
                    display_name: row.get(3)?,
                    service_name: row.get(4)?,
                    style: row.get(5)?,
                    participants: Vec::new(),
                })
            })
            .map_err(|e| db_err(&e))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| db_err(&e))?;

        let participants = ChatToHandle::participants_by_chat(conn).map_err(|e| db_err(&e))?;
        for chat in &mut chats {
            if let Some(set) = participants.get(&chat.rowid) {
                chat.participants = set.iter().copied().collect();
            }
        }

        Ok(Catalog { handles, chats })
    }

    /// The chat with this `ROWID`.
    pub fn chat(&self, rowid: i32) -> Option<&DbChat> {
        self.chats.iter().find(|c| c.rowid == rowid)
    }

    /// The handle id (model key) for a `handle.ROWID`; `None` for 0 / unknown rows / empty ids.
    pub fn handle_key(&self, rowid: i32) -> Option<&str> {
        self.handles
            .get(&rowid)
            .map(|h| h.id.as_str())
            .filter(|id| !id.is_empty())
    }

    /// Participant keys of a chat, de-duplicated (one person may have an iMessage and an SMS
    /// handle row with the same id), in `handle.ROWID` order.
    pub fn participant_keys(&self, chat: &DbChat) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for rowid in &chat.participants {
            if let Some(key) = self.handle_key(*rowid)
                && !keys.iter().any(|k| k == key)
            {
                keys.push(key.to_string());
            }
        }
        keys
    }

    /// Builds the model [`Handle`] for `key`, with its contact name when the book has one.
    /// The service is set only when every handle row with this id agrees on it.
    pub fn model_handle(&self, key: &str, contacts: Option<&ContactBook>) -> Handle {
        let services: BTreeSet<&str> = self
            .handles
            .values()
            .filter(|h| h.id == key)
            .map(|h| h.service.as_deref().unwrap_or_default())
            .collect();
        let service = match services.iter().collect::<Vec<_>>().as_slice() {
            [only] if !only.is_empty() => Some(convert::service(Some(only))),
            _ => None,
        };
        // A sender the database does not identify gets a reserved key but no raw id: nothing
        // was stored on the device, and an invented id must never look like a real one.
        let raw = if key.starts_with(crate::ingest::UNKNOWN_SENDER_KEY_PREFIX) {
            String::new()
        } else {
            key.to_string()
        };
        Handle {
            key: key.to_string(),
            raw,
            display_name: contacts.and_then(|c| c.name_for(key)).map(str::to_string),
            service,
        }
    }

    /// Builds the model [`Chat`].
    pub fn model_chat(&self, chat: &DbChat) -> Chat {
        let participants = self.participant_keys(chat);
        let is_group = match chat.style {
            Some(style) => style == GROUP_STYLE,
            None => participants.len() > 1,
        };
        Chat {
            guid: chat.guid.clone(),
            display_name: chat
                .display_name
                .clone()
                .filter(|name| !name.trim().is_empty()),
            participants,
            is_group,
            service: convert::service(chat.service_name.as_deref()),
        }
    }
}
