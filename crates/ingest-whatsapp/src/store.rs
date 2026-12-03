//! Reads WhatsApp's iPhone database (`ChatStorage.sqlite`, Core Data) into plain rows.
//!
//! Column sets differ between WhatsApp versions, so every table's columns are read with
//! `PRAGMA table_info` first and a missing column reads as NULL. Only `ZWACHATSESSION`
//! (`Z_PK`, `ZCONTACTJID`) and `ZWAMESSAGE` (`Z_PK`, `ZCHATSESSION`, `ZMESSAGEDATE`) are
//! required. Values are read loosely (an integer where a real was expected is fine).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::Value;

use crate::error::{Result, WhatsAppError};

/// One `ZWACHATSESSION` row.
#[derive(Clone, Debug)]
pub(crate) struct Session {
    pub pk: i64,
    /// `ZCONTACTJID`: `15551234567@s.whatsapp.net` for a person, `...@g.us` for a group.
    pub jid: String,
    /// `ZPARTNERNAME`: WhatsApp's name for the contact, or the group's subject.
    pub partner_name: Option<String>,
    pub is_group: bool,
}

/// One `ZWAMESSAGE` row.
#[derive(Clone, Debug)]
pub(crate) struct Row {
    pub pk: i64,
    pub session: Option<i64>,
    pub from_me: bool,
    pub from_jid: Option<String>,
    pub text: Option<String>,
    /// Seconds since 2001-01-01 UTC.
    pub date: Option<f64>,
    pub kind: Option<i64>,
    pub group_member: Option<i64>,
    pub stanza: Option<String>,
    pub metadata: Option<Vec<u8>>,
    pub parent: Option<i64>,
}

/// One `ZWAMEDIAITEM` row.
#[derive(Clone, Debug, Default)]
pub(crate) struct Media {
    /// `ZMEDIALOCALPATH`, relative to the app group's `Message/` folder.
    pub local_path: Option<String>,
    /// `ZTITLE`: a caption, or a document's file name.
    pub title: Option<String>,
    pub file_size: Option<u64>,
    pub vcard_name: Option<String>,
    pub vcard_string: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// `ZMOVIEDURATION`: seconds of audio or video.
    pub duration: Option<i64>,
    /// `ZMETADATA`: a protobuf that names the quoted message of a reply.
    pub metadata: Option<Vec<u8>>,
}

/// One `ZWAGROUPMEMBER` row.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    pub jid: String,
    pub contact_name: Option<String>,
    pub session: Option<i64>,
}

/// Everything read from one database.
#[derive(Debug, Default)]
pub(crate) struct Store {
    pub sessions: Vec<Session>,
    /// Sorted by `Z_PK`.
    pub messages: Vec<Row>,
    /// Media item per message `Z_PK`.
    pub media: HashMap<i64, Media>,
    /// Group member per `Z_PK`.
    pub members: HashMap<i64, Member>,
    /// `ZWAPROFILEPUSHNAME`: the name each person set for themselves in WhatsApp.
    pub push_names: HashMap<String, String>,
}

/// Upper-case column names of `table`, empty when the table does not exist.
fn columns(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt
        .query_map([table], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names.into_iter().map(|n| n.to_ascii_uppercase()).collect())
}

/// `column` when the table has it, `NULL` otherwise.
fn pick(cols: &HashSet<String>, column: &str) -> String {
    if cols.contains(column) {
        column.to_string()
    } else {
        "NULL".to_string()
    }
}

/// Runs `SELECT <columns> FROM <table>` with missing columns read as NULL.
fn select(
    conn: &Connection,
    table: &str,
    cols: &HashSet<String>,
    wanted: &[&str],
    order: &str,
) -> rusqlite::Result<Vec<Vec<Value>>> {
    let list: Vec<String> = wanted.iter().map(|c| pick(cols, c)).collect();
    let sql = format!("SELECT {} FROM {table} {order}", list.join(", "));
    let mut stmt = conn.prepare(&sql)?;
    let n = wanted.len();
    let rows = stmt.query_map([], |row| {
        (0..n)
            .map(|i| row.get::<_, Value>(i))
            .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    rows.collect()
}

fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        // Whole numbers only; Core Data sometimes stores integers in REAL columns.
        Value::Real(r) if r.fract() == 0.0 && r.abs() < 9.0e15 => Some(*r as i64),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
}

fn real(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(r) if r.is_finite() => Some(*r),
        Value::Text(t) => t.trim().parse().ok().filter(|r: &f64| r.is_finite()),
        _ => None,
    }
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::Text(t) => Some(t.clone()),
        Value::Blob(b) => Some(String::from_utf8_lossy(b).into_owned()),
        Value::Integer(i) => Some(i.to_string()),
        _ => None,
    }
}

/// Text that is not blank.
fn nonblank(v: &Value) -> Option<String> {
    text(v).filter(|t| !t.trim().is_empty())
}

fn blob(v: &Value) -> Option<Vec<u8>> {
    match v {
        Value::Blob(b) => Some(b.clone()),
        Value::Text(t) => Some(t.as_bytes().to_vec()),
        _ => None,
    }
}

impl Store {
    /// Reads every table this crate uses. `source` names the database in errors.
    pub(crate) fn load(conn: &Connection, source: &Path) -> Result<Store> {
        let err = |e: rusqlite::Error| WhatsAppError::db(source, e);
        let session_cols = columns(conn, "ZWACHATSESSION").map_err(err)?;
        let message_cols = columns(conn, "ZWAMESSAGE").map_err(err)?;
        let required = [
            (&session_cols, "ZWACHATSESSION", "Z_PK"),
            (&session_cols, "ZWACHATSESSION", "ZCONTACTJID"),
            (&message_cols, "ZWAMESSAGE", "Z_PK"),
            (&message_cols, "ZWAMESSAGE", "ZCHATSESSION"),
            (&message_cols, "ZWAMESSAGE", "ZMESSAGEDATE"),
        ];
        for (cols, table, column) in required {
            if !cols.contains(column) {
                return Err(WhatsAppError::db(
                    source,
                    format!(
                        "this is not a WhatsApp ChatStorage.sqlite (table {table} has no \
                         {column} column)"
                    ),
                ));
            }
        }

        let mut store = Store::default();
        // (message Z_PK, media Z_PK) from `ZWAMESSAGE.ZMEDIAITEM`.
        let mut links: Vec<(i64, i64)> = Vec::new();
        for r in select(
            conn,
            "ZWACHATSESSION",
            &session_cols,
            &[
                "Z_PK",
                "ZCONTACTJID",
                "ZPARTNERNAME",
                "ZSESSIONTYPE",
                "ZGROUPINFO",
            ],
            "ORDER BY Z_PK",
        )
        .map_err(err)?
        {
            let (Some(pk), Some(jid)) = (int(&r[0]), nonblank(&r[1])) else {
                continue;
            };
            let is_group =
                jid.ends_with("@g.us") || int(&r[3]) == Some(1) || !matches!(r[4], Value::Null);
            store.sessions.push(Session {
                pk,
                jid,
                partner_name: nonblank(&r[2]),
                is_group,
            });
        }

        for r in select(
            conn,
            "ZWAMESSAGE",
            &message_cols,
            &[
                "Z_PK",
                "ZCHATSESSION",
                "ZISFROMME",
                "ZFROMJID",
                "ZTEXT",
                "ZMESSAGEDATE",
                "ZMESSAGETYPE",
                "ZGROUPMEMBER",
                "ZMEDIAITEM",
                "ZSTANZAID",
                "ZMETADATA",
                "ZPARENTMESSAGE",
            ],
            "ORDER BY Z_PK",
        )
        .map_err(err)?
        {
            let Some(pk) = int(&r[0]) else { continue };
            store.messages.push(Row {
                pk,
                session: int(&r[1]),
                from_me: int(&r[2]).unwrap_or(0) != 0,
                from_jid: nonblank(&r[3]),
                text: text(&r[4]).filter(|t| !t.is_empty()),
                date: real(&r[5]),
                kind: int(&r[6]),
                group_member: int(&r[7]),
                stanza: nonblank(&r[9]),
                metadata: blob(&r[10]),
                parent: int(&r[11]),
            });
            // Older layouts point from the message to its media item.
            if let Some(media_pk) = int(&r[8]) {
                links.push((pk, media_pk));
            }
        }

        let media_cols = columns(conn, "ZWAMEDIAITEM").map_err(err)?;
        if media_cols.contains("Z_PK") {
            let rows = select(
                conn,
                "ZWAMEDIAITEM",
                &media_cols,
                &[
                    "Z_PK",
                    "ZMESSAGE",
                    "ZMEDIALOCALPATH",
                    "ZTITLE",
                    "ZFILESIZE",
                    "ZVCARDNAME",
                    "ZVCARDSTRING",
                    "ZLATITUDE",
                    "ZLONGITUDE",
                    "ZMOVIEDURATION",
                    "ZMETADATA",
                ],
                "ORDER BY Z_PK",
            )
            .map_err(err)?;
            let mut by_pk: HashMap<i64, (Option<i64>, Media)> = HashMap::new();
            for r in rows {
                let Some(pk) = int(&r[0]) else { continue };
                let media = Media {
                    local_path: nonblank(&r[2]),
                    title: nonblank(&r[3]),
                    file_size: int(&r[4]).and_then(|n| u64::try_from(n).ok()),
                    vcard_name: nonblank(&r[5]),
                    vcard_string: nonblank(&r[6]),
                    latitude: real(&r[7]),
                    longitude: real(&r[8]),
                    duration: int(&r[9]),
                    metadata: blob(&r[10]),
                };
                by_pk.insert(pk, (int(&r[1]), media));
            }
            // Newer layouts point from the media item to its message: that link wins.
            for (message_pk, media) in by_pk.values() {
                if let Some(message_pk) = message_pk {
                    store.media.insert(*message_pk, media.clone());
                }
            }
            for (message_pk, media_pk) in links {
                if let Some((_, media)) = by_pk.get(&media_pk) {
                    store
                        .media
                        .entry(message_pk)
                        .or_insert_with(|| media.clone());
                }
            }
        }

        let member_cols = columns(conn, "ZWAGROUPMEMBER").map_err(err)?;
        if member_cols.contains("Z_PK") && member_cols.contains("ZMEMBERJID") {
            for r in select(
                conn,
                "ZWAGROUPMEMBER",
                &member_cols,
                &["Z_PK", "ZMEMBERJID", "ZCONTACTNAME", "ZCHATSESSION"],
                "ORDER BY Z_PK",
            )
            .map_err(err)?
            {
                let (Some(pk), Some(jid)) = (int(&r[0]), nonblank(&r[1])) else {
                    continue;
                };
                store.members.insert(
                    pk,
                    Member {
                        jid,
                        contact_name: nonblank(&r[2]),
                        session: int(&r[3]),
                    },
                );
            }
        }

        let push_cols = columns(conn, "ZWAPROFILEPUSHNAME").map_err(err)?;
        if push_cols.contains("ZJID") && push_cols.contains("ZPUSHNAME") {
            for r in select(
                conn,
                "ZWAPROFILEPUSHNAME",
                &push_cols,
                &["ZJID", "ZPUSHNAME"],
                "",
            )
            .map_err(err)?
            {
                if let (Some(jid), Some(name)) = (nonblank(&r[0]), nonblank(&r[1])) {
                    store.push_names.entry(jid).or_insert(name);
                }
            }
        }
        Ok(store)
    }
}
