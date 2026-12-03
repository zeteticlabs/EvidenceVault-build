//! The unified timeline (messages and documents in one time order, paged by keyset) and the
//! context around one message.
//!
//! Every item has a sort key `(undated, time, source, a, b)`:
//!
//! - messages: `(0, sent_utc, 0, source_rowid, row id)`;
//! - dated documents: `(0, date, 1, 0, row id)`, the user's date when set;
//! - undated documents: `(1, "", 1, 0, row id)`, so they come last, in import order.
//!
//! The key is unique, so paging is stable even when many items share one timestamp. Cursors
//! are opaque strings that encode a key; a page starts strictly after (or before) it.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Days, NaiveDate, NaiveTime, TimeZone, Utc};
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, params_from_iter};
use serde::{Deserialize, Serialize};

use crate::documents::{DOCUMENT_COLUMNS, document_kind_labels};
use crate::error::{Result, VaultError};
use crate::model::{Document, DocumentKind, Message};
use crate::query::{DOC_EFFECTIVE_DATE, DOC_FROM, DocumentFilter, MessageFilter, placeholders};
use crate::recordings::{RECORDING_FROM, RECORDING_SHOWN, Recording};
use crate::timefmt::fmt_ts;
use crate::vault::{MESSAGE_COLUMNS, Vault};

/// Items per page when [`TimelineQuery::limit`] is 0.
pub const TIMELINE_DEFAULT_LIMIT: usize = 200;
/// Largest page [`Vault::timeline`] returns.
pub const TIMELINE_MAX_LIMIT: usize = 1000;
/// Characters of document text kept in a timeline item.
pub const TIMELINE_PREVIEW_CHARS: usize = 300;
/// Largest `n` [`Vault::context_around`] accepts.
pub const CONTEXT_MAX: usize = 1000;

/// What an item in the timeline is: a message, or a document of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Message,
    Pdf,
    Email,
    Image,
    Text,
    Markdown,
    Csv,
    Docx,
    /// Any other document.
    OtherDocument,
    /// A recorded conversation.
    Recording,
}

impl ItemKind {
    /// Every document kind, in display order.
    pub const DOCUMENT_KINDS: [ItemKind; 8] = [
        ItemKind::Pdf,
        ItemKind::Email,
        ItemKind::Image,
        ItemKind::Text,
        ItemKind::Markdown,
        ItemKind::Csv,
        ItemKind::Docx,
        ItemKind::OtherDocument,
    ];

    /// The kind of a document.
    pub fn of_document(kind: &DocumentKind) -> ItemKind {
        match kind {
            DocumentKind::Pdf => ItemKind::Pdf,
            DocumentKind::Email => ItemKind::Email,
            DocumentKind::Image => ItemKind::Image,
            DocumentKind::Text => ItemKind::Text,
            DocumentKind::Markdown => ItemKind::Markdown,
            DocumentKind::Csv => ItemKind::Csv,
            DocumentKind::Docx => ItemKind::Docx,
            DocumentKind::Other(_) => ItemKind::OtherDocument,
        }
    }

    /// Short stable label (`message`, `pdf`, `email`, ...), the same as its JSON form.
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Message => "message",
            ItemKind::Pdf => "pdf",
            ItemKind::Email => "email",
            ItemKind::Image => "image",
            ItemKind::Text => "text",
            ItemKind::Markdown => "markdown",
            ItemKind::Csv => "csv",
            ItemKind::Docx => "docx",
            ItemKind::OtherDocument => "other_document",
            ItemKind::Recording => "recording",
        }
    }

    /// The kind for a label from [`ItemKind::label`].
    pub fn from_label(label: &str) -> Option<ItemKind> {
        std::iter::once(ItemKind::Message)
            .chain(ItemKind::DOCUMENT_KINDS)
            .chain(std::iter::once(ItemKind::Recording))
            .find(|k| k.label() == label)
    }
}

/// Which way a timeline page goes from its cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageDirection {
    /// Later items: the page starts just after the cursor (or at the very start).
    #[default]
    Forward,
    /// Earlier items: the page ends just before the cursor (or at the very end).
    Backward,
}

/// Filters and position for [`Vault::timeline`]. Every filter that is set must match.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineQuery {
    /// Search text as a person types it; searches messages (text, subject, sender) and
    /// documents (title, text, file name, email addresses).
    pub text: Option<String>,
    /// Only messages in these chats.
    pub chat_guids: Vec<String>,
    /// Only messages with these people (sent by them, or in a chat they are part of).
    pub handle_keys: Vec<String>,
    /// Only these kinds of item. Empty means messages and every kind of document, except
    /// that when `chat_guids` or `handle_keys` is set (a conversation filter), documents are
    /// left out unless `kinds` names them.
    pub kinds: Vec<ItemKind>,
    /// At or after this instant. Undated documents never match a date bound.
    pub since: Option<DateTime<Utc>>,
    /// Before this instant.
    pub until: Option<DateTime<Utc>>,
    /// Only items carrying this tag.
    pub tag: Option<String>,
    /// Where the page starts: a cursor from an earlier [`TimelinePage`],
    /// [`timeline_cursor_at`], [`timeline_cursor_undated`] or [`Vault::timeline_cursor_for`].
    /// `None` starts at the beginning (forward) or the end (backward).
    pub cursor: Option<String>,
    pub direction: PageDirection,
    /// Items per page: 0 means [`TIMELINE_DEFAULT_LIMIT`]; at most [`TIMELINE_MAX_LIMIT`].
    pub limit: usize,
    /// Also count every item matching the filters (one extra query).
    pub count_total: bool,
}

/// One timeline entry. Documents carry only a preview of their text
/// ([`TIMELINE_PREVIEW_CHARS`] characters, with `…` when cut) and no detected dates; fetch
/// the whole document with [`Vault::document`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineItem {
    Message(Message),
    Document(Document),
    Recording(Recording),
}

impl TimelineItem {
    /// The message GUID, document id or recording id.
    pub fn id(&self) -> &str {
        match self {
            TimelineItem::Message(m) => &m.guid,
            TimelineItem::Document(d) => &d.id,
            TimelineItem::Recording(r) => &r.id,
        }
    }

    /// When the item happened (`None` for an undated document or recording).
    pub fn at_utc(&self) -> Option<DateTime<Utc>> {
        match self {
            TimelineItem::Message(m) => Some(m.sent_utc),
            TimelineItem::Document(d) => d.document_date_utc,
            TimelineItem::Recording(r) => r.shown_utc(),
        }
    }
}

/// One page of the timeline, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelinePage {
    pub items: Vec<TimelineItem>,
    /// Cursor for the page before this one (use with [`PageDirection::Backward`]); `None`
    /// when nothing matching comes earlier.
    pub before: Option<String>,
    /// Cursor for the page after this one (use with [`PageDirection::Forward`]); `None` when
    /// nothing matching comes later.
    pub after: Option<String>,
    /// Tags on the page's items, by message GUID or document id (items without tags are
    /// left out).
    pub tags: BTreeMap<String, Vec<String>>,
    /// Every item matching the filters, when [`TimelineQuery::count_total`] was set.
    pub total: Option<u64>,
    /// GUIDs of the page's messages that matched the search text through the machine
    /// transcript of a voice note they carry (their own text may or may not match too). Show
    /// such a hit as "matched in a machine transcript" with [`crate::TRANSCRIPT_NOTICE`].
    #[serde(default)]
    pub transcript_matches: std::collections::BTreeSet<String>,
}

/// Messages around one message in its own chat, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextWindow {
    pub messages: Vec<Message>,
    /// Index of the message the window was asked for.
    pub target_index: usize,
    /// True when the chat has earlier messages than the window shows.
    pub more_before: bool,
    /// True when the chat has later messages than the window shows.
    pub more_after: bool,
}

/// A position in the timeline. Field order is the sort order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    undated: i64,
    ts: String,
    src: i64,
    a: i64,
    b: i64,
}

impl Key {
    fn encode(&self) -> String {
        format!(
            "c1.{}.{}.{}.{}.{}",
            self.undated,
            self.src,
            self.a,
            self.b,
            hex::encode(self.ts.as_bytes())
        )
    }

    fn decode(cursor: &str) -> Result<Key> {
        let bad = || VaultError::InvalidInput("the timeline cursor is not valid".into());
        let mut parts = cursor.split('.');
        if parts.next() != Some("c1") {
            return Err(bad());
        }
        let mut num = || -> Result<i64> {
            parts
                .next()
                .and_then(|p| p.parse::<i64>().ok())
                .ok_or_else(bad)
        };
        let (undated, src, a, b) = (num()?, num()?, num()?, num()?);
        let ts_hex = parts.next().ok_or_else(bad)?;
        if parts.next().is_some() {
            return Err(bad());
        }
        let ts = hex::decode(ts_hex)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(bad)?;
        Ok(Key {
            undated,
            ts,
            src,
            a,
            b,
        })
    }

    fn args(&self) -> [Value; 5] {
        [
            Value::Integer(self.undated),
            Value::Text(self.ts.clone()),
            Value::Integer(self.src),
            Value::Integer(self.a),
            Value::Integer(self.b),
        ]
    }
}

/// A cursor just before the first item at or after `t`: page forward from it to start at
/// `t`, or backward to see what came before.
pub fn timeline_cursor_at(t: DateTime<Utc>) -> String {
    Key {
        undated: 0,
        ts: fmt_ts(&t),
        src: -1,
        a: i64::MIN,
        b: i64::MIN,
    }
    .encode()
}

/// A cursor just before the "no date" group at the end of the timeline.
pub fn timeline_cursor_undated() -> String {
    Key {
        undated: 1,
        ts: String::new(),
        src: -1,
        a: i64::MIN,
        b: i64::MIN,
    }
    .encode()
}

/// The `UNION ALL` of matching messages and documents as `(undated, ts, src, a, b)` rows,
/// with its arguments; `None` when nothing can match.
fn timeline_union(q: &TimelineQuery) -> Option<(String, Vec<Value>)> {
    let conversation_filter = !q.chat_guids.is_empty() || !q.handle_keys.is_empty();
    let want_messages = q.kinds.is_empty() || q.kinds.contains(&ItemKind::Message);
    let doc_kinds = document_kind_labels(&q.kinds, !conversation_filter);
    let want_documents = doc_kinds.as_ref().is_none_or(|k| !k.is_empty());
    let tags: Vec<String> = q
        .tag
        .iter()
        .filter(|t| !t.trim().is_empty())
        .map(|t| t.trim().to_string())
        .collect();

    let mut parts = Vec::new();
    let mut args = Vec::new();
    if want_messages {
        let mut sql = String::from(
            "SELECT 0 AS undated, m.sent_utc AS ts, 0 AS src, m.source_rowid AS a, m.id AS b
             FROM messages m WHERE 1 = 1",
        );
        let mut a = Vec::new();
        let filter = MessageFilter {
            chat_guids: &q.chat_guids,
            handle_keys: &q.handle_keys,
            since: q.since.as_ref(),
            until: q.until.as_ref(),
            text: q.text.as_deref(),
            tags: &tags,
        };
        if filter.push(&mut sql, &mut a) {
            parts.push(sql);
            args.extend(a);
        }
    }
    if want_documents {
        let mut sql = format!(
            "SELECT CASE WHEN {DOC_EFFECTIVE_DATE} IS NULL THEN 1 ELSE 0 END AS undated,
                    COALESCE({DOC_EFFECTIVE_DATE}, '') AS ts, 1 AS src, 0 AS a, d.seq AS b
             FROM {DOC_FROM} WHERE 1 = 1"
        );
        let mut a = Vec::new();
        let filter = DocumentFilter {
            kinds: doc_kinds,
            since: q.since.as_ref(),
            until: q.until.as_ref(),
            text: q.text.as_deref(),
            tags: &tags,
            exclude_undated: false,
        };
        if filter.push(&mut sql, &mut a) {
            parts.push(sql);
            args.extend(a);
        }
    }
    let want_recordings =
        (q.kinds.is_empty() && !conversation_filter) || q.kinds.contains(&ItemKind::Recording);
    if want_recordings && let Some((sql, a)) = recording_part(q, &tags) {
        parts.push(sql);
        args.extend(a);
    }
    if parts.is_empty() {
        return None;
    }
    Some((parts.join(" UNION ALL "), args))
}

/// Recordings as `(undated, ts, 2, 0, rowid)` rows (her time when set, else as read); `None`
/// when nothing can match. Text matches the title, the file name or the recording's machine
/// transcript.
fn recording_part(q: &TimelineQuery, tags: &[String]) -> Option<(String, Vec<Value>)> {
    let mut sql = format!(
        "SELECT CASE WHEN {RECORDING_SHOWN} IS NULL THEN 1 ELSE 0 END AS undated,
                COALESCE({RECORDING_SHOWN}, '') AS ts, 2 AS src, 0 AS a, r.rowid AS b
         FROM {RECORDING_FROM} WHERE 1 = 1"
    );
    let mut args = Vec::new();
    if let Some(since) = &q.since {
        sql.push_str(&format!(" AND {RECORDING_SHOWN} >= ?"));
        args.push(Value::Text(fmt_ts(since)));
    }
    if let Some(until) = &q.until {
        sql.push_str(&format!(" AND {RECORDING_SHOWN} < ?"));
        args.push(Value::Text(fmt_ts(until)));
    }
    if !tags.is_empty() {
        sql.push_str(&format!(
            " AND r.id IN (SELECT message_guid FROM tags WHERE tag IN ({}))",
            placeholders(tags.len())
        ));
        args.extend(tags.iter().cloned().map(Value::Text));
    }
    if let Some(text) = q.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let like = format!("%{}%", text.to_lowercase());
        let fts = crate::query::fts5_query_from_user(text)?;
        sql.push_str(
            " AND (instr(lower(r.title), lower(?)) > 0 OR lower(r.file_name) LIKE ?
               OR r.sha256 IN (SELECT t.attachment_sha256 FROM transcripts t
                  WHERE t.id IN (SELECT rowid FROM transcript_fts
                                 WHERE transcript_fts MATCH ?)))",
        );
        args.push(Value::Text(text.to_string()));
        args.push(Value::Text(like));
        args.push(Value::Text(fts));
    }
    Some((sql, args))
}

impl Vault {
    /// One page of messages and documents in time order (undated documents last). See
    /// [`TimelineQuery`] for the filters and [`TimelinePage`] for moving between pages.
    pub fn timeline(&self, q: &TimelineQuery) -> Result<TimelinePage> {
        let limit = match q.limit {
            0 => TIMELINE_DEFAULT_LIMIT,
            n => n.min(TIMELINE_MAX_LIMIT),
        };
        let cursor = q.cursor.as_deref().map(Key::decode).transpose()?;
        let Some((union, union_args)) = timeline_union(q) else {
            return Ok(TimelinePage {
                total: q.count_total.then_some(0),
                ..TimelinePage::default()
            });
        };
        let forward = q.direction == PageDirection::Forward;

        // The page's keys.
        let mut sql = format!("SELECT undated, ts, src, a, b FROM ({union}) WHERE 1 = 1");
        let mut args = union_args.clone();
        if let Some(c) = &cursor {
            sql.push_str(if forward {
                " AND (undated, ts, src, a, b) > (?, ?, ?, ?, ?)"
            } else {
                " AND (undated, ts, src, a, b) < (?, ?, ?, ?, ?)"
            });
            args.extend(c.args());
        }
        sql.push_str(if forward {
            " ORDER BY undated, ts, src, a, b LIMIT ?"
        } else {
            " ORDER BY undated DESC, ts DESC, src DESC, a DESC, b DESC LIMIT ?"
        });
        args.push(Value::Integer(i64::try_from(limit + 1).unwrap_or(i64::MAX)));
        let mut keys: Vec<Key> = {
            let mut stmt = self.conn.prepare(&sql)?;
            stmt.query_map(params_from_iter(args), |r| {
                Ok(Key {
                    undated: r.get(0)?,
                    ts: r.get(1)?,
                    src: r.get(2)?,
                    a: r.get(3)?,
                    b: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let more_in_direction = keys.len() > limit;
        keys.truncate(limit);
        if !forward {
            keys.reverse();
        }

        // Is there anything on the other side?
        let exists = |cmp: &str, key: &Key| -> Result<bool> {
            let sql = format!(
                "SELECT 1 FROM ({union}) WHERE (undated, ts, src, a, b) {cmp} (?, ?, ?, ?, ?) LIMIT 1"
            );
            let mut args = union_args.clone();
            args.extend(key.args());
            Ok(self
                .conn
                .query_row(&sql, params_from_iter(args), |_| Ok(()))
                .optional()?
                .is_some())
        };
        let (before, after) = match (keys.first(), keys.last()) {
            (Some(first), Some(last)) => {
                let has_before = if forward {
                    exists("<", first)?
                } else {
                    more_in_direction
                };
                let has_after = if forward {
                    more_in_direction
                } else {
                    exists(">", last)?
                };
                (
                    has_before.then(|| first.encode()),
                    has_after.then(|| last.encode()),
                )
            }
            _ => match &cursor {
                // An empty page: the cursor itself is where the other side continues.
                Some(c) if forward && exists("<", c)? => (Some(c.encode()), None),
                Some(c) if !forward && exists(">", c)? => (None, Some(c.encode())),
                _ => (None, None),
            },
        };

        let total = if q.count_total {
            let sql = format!("SELECT COUNT(*) FROM ({union})");
            let n: i64 = self
                .conn
                .query_row(&sql, params_from_iter(union_args), |r| r.get(0))?;
            Some(u64::try_from(n).unwrap_or(0))
        } else {
            None
        };

        let items = self.load_items(&keys)?;
        let tags = self.tags_by_item(items.iter().map(TimelineItem::id))?;
        let transcript_matches = match q.text.as_deref() {
            Some(text) if !text.trim().is_empty() => {
                let matched = crate::transcripts::transcript_matched_guids(&self.conn, text)?;
                let recordings = crate::recordings::recording_transcript_matches(&self.conn, text)?;
                items
                    .iter()
                    .filter_map(|i| match i {
                        TimelineItem::Message(m) if matched.contains(&m.guid) => {
                            Some(m.guid.clone())
                        }
                        TimelineItem::Recording(r) if recordings.contains(&r.id) => {
                            Some(r.id.clone())
                        }
                        _ => None,
                    })
                    .collect()
            }
            _ => Default::default(),
        };
        Ok(TimelinePage {
            items,
            before,
            after,
            tags,
            total,
            transcript_matches,
        })
    }

    /// A cursor just before one message (by GUID) or document (by id): page forward from it
    /// and the item comes first. `None` when no such item is stored.
    pub fn timeline_cursor_for(&self, id: &str) -> Result<Option<String>> {
        let message: Option<(String, i64, i64)> = self
            .conn
            .query_row(
                "SELECT sent_utc, source_rowid, id FROM messages WHERE guid = ?1
                 ORDER BY id LIMIT 1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((ts, a, b)) = message {
            return Ok(Some(
                Key {
                    undated: 0,
                    ts,
                    src: 0,
                    a,
                    b: b.saturating_sub(1),
                }
                .encode(),
            ));
        }
        let document: Option<(Option<String>, i64)> = self
            .conn
            .query_row(
                &format!("SELECT {DOC_EFFECTIVE_DATE}, d.seq FROM {DOC_FROM} WHERE d.id = ?1"),
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((date, seq)) = document {
            return Ok(Some(
                Key {
                    undated: i64::from(date.is_none()),
                    ts: date.unwrap_or_default(),
                    src: 1,
                    a: 0,
                    b: seq.saturating_sub(1),
                }
                .encode(),
            ));
        }
        let recording: Option<(Option<String>, i64)> = self
            .conn
            .query_row(
                &format!("SELECT {RECORDING_SHOWN}, r.rowid FROM {RECORDING_FROM} WHERE r.id = ?1"),
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(recording.map(|(date, rowid)| {
            Key {
                undated: i64::from(date.is_none()),
                ts: date.unwrap_or_default(),
                src: 2,
                a: 0,
                b: rowid.saturating_sub(1),
            }
            .encode()
        }))
    }

    /// Up to `n` messages before and `n` after one message, in the same chat (at most
    /// [`CONTEXT_MAX`] each way). [`VaultError::NotFound`] for an unknown GUID.
    pub fn context_around(&self, guid: &str, n: usize) -> Result<ContextWindow> {
        let n = n.min(CONTEXT_MAX);
        let target = self.message_position(guid)?;
        let limit = i64::try_from(n + 1).unwrap_or(i64::MAX);
        let side = |cmp: &str, order: &str| -> Result<Vec<Message>> {
            let sql = format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages m
                 WHERE m.chat_key = ?1 AND (m.sent_utc, m.source_rowid, m.id) {cmp} (?2, ?3, ?4)
                 ORDER BY m.sent_utc {order}, m.source_rowid {order}, m.id {order} LIMIT ?5"
            );
            self.query_messages(
                &sql,
                rusqlite::params![target.chat_key, target.ts, target.rowid, target.id, limit],
            )
        };
        let mut before = side("<", "DESC")?;
        let more_before = before.len() > n;
        before.truncate(n);
        before.reverse();
        let mut after = side(">", "ASC")?;
        let more_after = after.len() > n;
        after.truncate(n);

        let target_index = before.len();
        let mut messages = before;
        messages.push(target.message);
        messages.extend(after);
        Ok(ContextWindow {
            messages,
            target_index,
            more_before,
            more_after,
        })
    }

    /// Every message in the same chat on the same local calendar day (in `tz`) as one
    /// message. [`VaultError::NotFound`] for an unknown GUID.
    pub fn day_of<Tz: TimeZone>(&self, guid: &str, tz: &Tz) -> Result<ContextWindow> {
        let target = self.message_position(guid)?;
        let day = target.message.sent_utc.with_timezone(tz).date_naive();
        let start = local_day_start_utc(tz, day)?;
        let next = day
            .checked_add_days(Days::new(1))
            .ok_or_else(|| VaultError::InvalidInput("date out of range".into()))?;
        let end = local_day_start_utc(tz, next)?;
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages m
             WHERE m.chat_key = ?1 AND m.sent_utc >= ?2 AND m.sent_utc < ?3
             ORDER BY m.sent_utc, m.source_rowid, m.id"
        );
        let messages = self.query_messages(
            &sql,
            rusqlite::params![target.chat_key, fmt_ts(&start), fmt_ts(&end)],
        )?;
        let target_index = messages
            .iter()
            .position(|m| m.guid == target.message.guid)
            .ok_or_else(|| VaultError::Corrupt("message not found in its own day".into()))?;
        let count_outside = |sql: &str, at: &DateTime<Utc>| -> Result<bool> {
            Ok(self
                .conn
                .query_row(sql, rusqlite::params![target.chat_key, fmt_ts(at)], |_| {
                    Ok(())
                })
                .optional()?
                .is_some())
        };
        Ok(ContextWindow {
            more_before: count_outside(
                "SELECT 1 FROM messages WHERE chat_key = ?1 AND sent_utc < ?2 LIMIT 1",
                &start,
            )?,
            more_after: count_outside(
                "SELECT 1 FROM messages WHERE chat_key = ?1 AND sent_utc >= ?2 LIMIT 1",
                &end,
            )?,
            messages,
            target_index,
        })
    }

    /// Where a message sits in its chat (the earliest stored copy of its GUID).
    fn message_position(&self, guid: &str) -> Result<MessagePosition> {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS}, m.chat_key, m.id FROM messages m
             WHERE m.guid = ?1 ORDER BY m.id LIMIT 1"
        );
        let n = crate::vault::MESSAGE_COLUMN_COUNT;
        let row = self
            .conn
            .query_row(&sql, [guid], |r| {
                Ok((
                    crate::vault::RawMessage::from_row(r)?,
                    r.get::<_, String>(n)?,
                    r.get::<_, i64>(n + 1)?,
                ))
            })
            .optional()?;
        let (raw, chat_key, id) =
            row.ok_or_else(|| VaultError::NotFound(format!("message {guid}")))?;
        let message = raw.into_message()?;
        Ok(MessagePosition {
            chat_key,
            ts: fmt_ts(&message.sent_utc),
            rowid: message.source_rowid,
            id,
            message,
        })
    }

    /// Loads the items behind timeline keys, in key order.
    fn load_items(&self, keys: &[Key]) -> Result<Vec<TimelineItem>> {
        let message_ids: Vec<i64> = keys.iter().filter(|k| k.src == 0).map(|k| k.b).collect();
        let doc_seqs: Vec<i64> = keys.iter().filter(|k| k.src == 1).map(|k| k.b).collect();
        let mut messages: HashMap<i64, Message> = HashMap::new();
        if !message_ids.is_empty() {
            let sql = format!(
                "SELECT {MESSAGE_COLUMNS}, m.id FROM messages m WHERE m.id IN ({})",
                placeholders(message_ids.len())
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let n = crate::vault::MESSAGE_COLUMN_COUNT;
            let rows = stmt.query_map(params_from_iter(&message_ids), |r| {
                Ok((crate::vault::RawMessage::from_row(r)?, r.get::<_, i64>(n)?))
            })?;
            for row in rows {
                let (raw, id) = row?;
                messages.insert(id, raw.into_message()?);
            }
        }
        let mut documents: HashMap<i64, Document> = HashMap::new();
        if !doc_seqs.is_empty() {
            let sql = format!(
                "SELECT {DOCUMENT_COLUMNS}, d.seq FROM {DOC_FROM} WHERE d.seq IN ({})",
                placeholders(doc_seqs.len())
            );
            for (seq, doc) in self.query_documents_with_seq(&sql, params_from_iter(&doc_seqs))? {
                documents.insert(seq, doc);
            }
        }
        let rec_rows: Vec<i64> = keys.iter().filter(|k| k.src == 2).map(|k| k.b).collect();
        let mut recordings: HashMap<i64, Recording> = HashMap::new();
        if !rec_rows.is_empty() {
            let sql = format!(
                "SELECT {}, r.rowid FROM {RECORDING_FROM} WHERE r.rowid IN ({})",
                crate::recordings::RECORDING_COLUMNS,
                placeholders(rec_rows.len())
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let n = crate::recordings::RECORDING_COLUMN_COUNT;
            let rows = stmt.query_map(params_from_iter(&rec_rows), |r| {
                Ok((
                    crate::recordings::recording_from_row(r)?,
                    r.get::<_, i64>(n)?,
                ))
            })?;
            for row in rows {
                let (raw, rowid) = row?;
                recordings.insert(rowid, raw.into_recording()?);
            }
        }
        let mut out = Vec::with_capacity(keys.len());
        for k in keys {
            let item = match k.src {
                0 => messages.remove(&k.b).map(TimelineItem::Message),
                1 => documents
                    .remove(&k.b)
                    .map(|d| TimelineItem::Document(preview(d))),
                _ => recordings.remove(&k.b).map(TimelineItem::Recording),
            };
            out.push(item.ok_or_else(|| {
                VaultError::Corrupt("a timeline item vanished while it was read".into())
            })?);
        }
        Ok(out)
    }

    /// Tags on these items (message GUIDs or document ids), sorted, skipping untagged ones.
    pub(crate) fn tags_by_item<'a>(
        &self,
        ids: impl Iterator<Item = &'a str>,
    ) -> Result<BTreeMap<String, Vec<String>>> {
        let ids: Vec<&str> = ids.collect();
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for chunk in ids.chunks(500) {
            let sql = format!(
                "SELECT message_guid, tag FROM tags WHERE message_guid IN ({})
                 ORDER BY message_guid, tag",
                placeholders(chunk.len())
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, tag) = row?;
                out.entry(id).or_default().push(tag);
            }
        }
        Ok(out)
    }
}

struct MessagePosition {
    chat_key: String,
    ts: String,
    rowid: i64,
    id: i64,
    message: Message,
}

/// A document as a timeline item: text cut to a preview, no detected dates.
fn preview(mut d: Document) -> Document {
    if let Some(text) = &d.text
        && text.chars().count() > TIMELINE_PREVIEW_CHARS
    {
        let mut cut: String = text.chars().take(TIMELINE_PREVIEW_CHARS).collect();
        cut.push('…');
        d.text = Some(cut);
    }
    d.detected_dates.clear();
    d
}

/// The UTC instant a local calendar day starts in `tz`. Where midnight does not exist (a
/// daylight-saving jump at midnight) the day starts at the first local time that does.
pub(crate) fn local_day_start_utc<Tz: TimeZone>(tz: &Tz, day: NaiveDate) -> Result<DateTime<Utc>> {
    for minutes in (0..=180).step_by(15) {
        let time = NaiveTime::from_num_seconds_from_midnight_opt(minutes * 60, 0)
            .ok_or_else(|| VaultError::InvalidInput("bad time of day".into()))?;
        if let Some(t) = tz.from_local_datetime(&day.and_time(time)).earliest() {
            return Ok(t.with_timezone(&Utc));
        }
    }
    Err(VaultError::InvalidInput(format!(
        "{day} has no start of day in this time zone"
    )))
}
