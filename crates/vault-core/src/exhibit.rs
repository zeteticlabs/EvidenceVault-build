//! Choosing messages for an exhibit (with ±N context and gap markers) and the case overview.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};

use crate::error::{Result, VaultError};
use crate::model::{ExtractionRecord, Message};
use crate::query::{DOC_EFFECTIVE_DATE, DOC_FROM, MessageFilter, placeholders};
use crate::timefmt::{parse_opt_ts, parse_ts};
use crate::timeline::ItemKind;
use crate::vault::{MESSAGE_COLUMN_COUNT, MESSAGE_COLUMNS, RawMessage, Vault};

/// Largest ±N context [`Vault::select_for_exhibit`] accepts.
pub const EXHIBIT_CONTEXT_MAX: u32 = 500;

/// What goes into an exhibit.
///
/// - The *scope* is `chat_guids`, `handle_keys`, `since` and `until` (each optional, all must
///   match).
/// - With no `tags` and no `message_guids`, every message in the scope is selected (the scope
///   must then name at least one chat, person or date).
/// - With `tags`, the messages in the scope carrying any of them are selected, plus every
///   message in `message_guids` (picked by hand, whatever the scope).
/// - `context` adds up to that many messages before and after each selected message, in its
///   own chat (context ignores the scope: it shows what was really around).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExhibitSelection {
    pub chat_guids: Vec<String>,
    pub handle_keys: Vec<String>,
    /// Sent at or after this instant.
    pub since: Option<DateTime<Utc>>,
    /// Sent before this instant.
    pub until: Option<DateTime<Utc>>,
    /// Messages carrying any of these tags.
    pub tags: Vec<String>,
    /// Messages picked one by one ("Add to exhibit").
    pub message_guids: Vec<String>,
    /// ±N messages of context around each selected message (at most
    /// [`EXHIBIT_CONTEXT_MAX`]).
    pub context: u32,
}

/// Why a message is in an exhibit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionRole {
    /// Chosen by the selection (scope, tag or by hand).
    Selected,
    /// Shown only as context around a selected message.
    Context,
}

/// One message of an exhibit, in time order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedMessage {
    pub message: Message,
    pub role: SelectionRole,
    /// The message's tags, sorted.
    pub tags: Vec<String>,
    /// Messages of the same chat left out between the previous included message of that chat
    /// and this one (0 when they are neighbours or this is the chat's first included message).
    pub omitted_before: u64,
}

/// Number of items of one kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindCount {
    pub kind: ItemKind,
    pub count: u64,
}

/// How often a tag is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagCount {
    pub tag: String,
    pub count: u64,
}

/// One custody record in the overview.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordSummary {
    pub record: ExtractionRecord,
    pub imported_at_utc: DateTime<Utc>,
}

/// Where a case stands: what is in it and over which dates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseOverview {
    pub case_name: String,
    pub messages: u64,
    pub chats: u64,
    /// People (handles) in the vault.
    pub people: u64,
    pub attachments: u64,
    /// Attachments whose original bytes the vault holds.
    pub attachments_stored: u64,
    pub documents: u64,
    /// Messages and each document kind, leaving out kinds with no items.
    pub counts_by_kind: Vec<KindCount>,
    /// Documents with no date (found or set).
    pub undated_documents: u64,
    pub first_message_utc: Option<DateTime<Utc>>,
    pub last_message_utc: Option<DateTime<Utc>>,
    /// Earliest and latest document dates (the user's dates where set).
    pub first_document_utc: Option<DateTime<Utc>>,
    pub last_document_utc: Option<DateTime<Utc>>,
    /// Every import, oldest first.
    pub records: Vec<RecordSummary>,
    /// Tags in use with how many items carry them, most used first.
    pub tags: Vec<TagCount>,
    /// Private notes written.
    pub notes: u64,
    /// Audio files (distinct SHA-256) that have a machine transcript.
    #[serde(default)]
    pub transcripts: u64,
    /// Recorded conversations in the case.
    #[serde(default)]
    pub recordings: u64,
    /// Recordings with a machine transcript.
    #[serde(default)]
    pub recordings_listened: u64,
    /// Recordings whose voices are told apart and still need her "Who is speaking?" answers.
    #[serde(default)]
    pub recordings_awaiting_names: u64,
}

impl Vault {
    /// The messages of an exhibit in time order, each marked selected or context, with the
    /// gaps between them counted per chat. See [`ExhibitSelection`].
    pub fn select_for_exhibit(&self, sel: &ExhibitSelection) -> Result<Vec<SelectedMessage>> {
        if sel.context > EXHIBIT_CONTEXT_MAX {
            return Err(VaultError::InvalidInput(format!(
                "context is limited to {EXHIBIT_CONTEXT_MAX} messages each side"
            )));
        }
        let has_scope = !sel.chat_guids.is_empty()
            || !sel.handle_keys.is_empty()
            || sel.since.is_some()
            || sel.until.is_some();
        let tags: Vec<String> = sel
            .tags
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        if !has_scope && tags.is_empty() && sel.message_guids.is_empty() {
            return Err(VaultError::InvalidInput(
                "choose conversations, people, dates, tags or messages for the exhibit".into(),
            ));
        }

        // Selected messages: (chat_key, row id).
        let mut selected: Vec<(String, i64)> = Vec::new();
        if has_scope || !tags.is_empty() {
            let mut sql = String::from("SELECT m.chat_key, m.id FROM messages m WHERE 1 = 1");
            let mut args: Vec<Value> = Vec::new();
            let filter = MessageFilter {
                chat_guids: &sel.chat_guids,
                handle_keys: &sel.handle_keys,
                since: sel.since.as_ref(),
                until: sel.until.as_ref(),
                text: None,
                tags: &tags,
            };
            filter.push(&mut sql, &mut args);
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(args), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for row in rows {
                selected.push(row?);
            }
        }
        for chunk in sel.message_guids.chunks(500) {
            let sql = format!(
                "SELECT chat_key, id FROM messages WHERE guid IN ({})",
                placeholders(chunk.len())
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?;
            for row in rows {
                selected.push(row?);
            }
        }
        let selected_ids: HashSet<i64> = selected.iter().map(|(_, id)| *id).collect();

        // Each involved chat in order, to find context and count gaps.
        let chats: HashSet<&str> = selected.iter().map(|(c, _)| c.as_str()).collect();
        let n = usize::try_from(sel.context).unwrap_or(usize::MAX);
        let mut included: Vec<(i64, u64)> = Vec::new(); // (row id, omitted_before)
        let mut stmt = self.conn.prepare(
            "SELECT id FROM messages WHERE chat_key = ?1
             ORDER BY sent_utc, source_rowid, id",
        )?;
        for chat in chats {
            let order = stmt
                .query_map([chat], |r| r.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut keep = vec![false; order.len()];
            for (pos, id) in order.iter().enumerate() {
                if selected_ids.contains(id) {
                    let lo = pos.saturating_sub(n);
                    let hi = pos.saturating_add(n).min(order.len() - 1);
                    for k in &mut keep[lo..=hi] {
                        *k = true;
                    }
                }
            }
            let mut last: Option<usize> = None;
            for (pos, id) in order.iter().enumerate() {
                if keep[pos] {
                    let gap = last.map_or(0, |l| (pos - l - 1) as u64);
                    included.push((*id, gap));
                    last = Some(pos);
                }
            }
        }

        // Load them, then put everything in time order.
        let mut out: Vec<(String, String, i64, i64, SelectedMessage)> = Vec::new();
        let gaps: HashMap<i64, u64> = included.iter().copied().collect();
        let ids: Vec<i64> = included.iter().map(|(id, _)| *id).collect();
        for chunk in ids.chunks(500) {
            let sql = format!(
                "SELECT {MESSAGE_COLUMNS}, m.id FROM messages m WHERE m.id IN ({})",
                placeholders(chunk.len())
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk), |r| {
                Ok((
                    RawMessage::from_row(r)?,
                    r.get::<_, i64>(MESSAGE_COLUMN_COUNT)?,
                ))
            })?;
            for row in rows {
                let (raw, id) = row?;
                let message = raw.into_message()?;
                out.push((
                    crate::timefmt::fmt_ts(&message.sent_utc),
                    message.guid.clone(),
                    message.source_rowid,
                    id,
                    SelectedMessage {
                        role: if selected_ids.contains(&id) {
                            SelectionRole::Selected
                        } else {
                            SelectionRole::Context
                        },
                        tags: Vec::new(),
                        omitted_before: gaps.get(&id).copied().unwrap_or(0),
                        message,
                    },
                ));
            }
        }
        out.sort_by(|a, b| (&a.0, a.2, a.3).cmp(&(&b.0, b.2, b.3)));
        let mut tags = self.tags_by_item(out.iter().map(|o| o.1.as_str()))?;
        Ok(out
            .into_iter()
            .map(|(_, guid, _, _, mut s)| {
                s.tags = tags.remove(&guid).unwrap_or_default();
                s
            })
            .collect())
    }

    /// Counts, date ranges, imports and tags for the case home screen.
    pub fn overview(&self) -> Result<CaseOverview> {
        let count = |sql: &str| -> Result<u64> {
            let n: i64 = self.conn.query_row(sql, [], |r| r.get(0))?;
            Ok(u64::try_from(n).unwrap_or(0))
        };
        let mut o = CaseOverview {
            case_name: self.case_name().to_string(),
            messages: count("SELECT COUNT(*) FROM messages")?,
            chats: count("SELECT COUNT(*) FROM chats")?,
            people: count("SELECT COUNT(*) FROM handles")?,
            attachments: count("SELECT COUNT(*) FROM attachments")?,
            attachments_stored: count(
                "SELECT COUNT(*) FROM attachments WHERE bytes_status = 'stored'",
            )?,
            documents: count("SELECT COUNT(*) FROM documents")?,
            undated_documents: count(&format!(
                "SELECT COUNT(*) FROM {DOC_FROM} WHERE {DOC_EFFECTIVE_DATE} IS NULL"
            ))?,
            notes: count("SELECT COUNT(*) FROM notes")?,
            transcripts: count("SELECT COUNT(DISTINCT attachment_sha256) FROM transcripts")?,
            ..CaseOverview::default()
        };
        (
            o.recordings,
            o.recordings_listened,
            o.recordings_awaiting_names,
        ) = crate::recordings::recording_counts(self)?;

        let (first, last): (Option<String>, Option<String>) = self.conn.query_row(
            "SELECT MIN(sent_utc), MAX(sent_utc) FROM messages",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        o.first_message_utc = parse_opt_ts(first)?;
        o.last_message_utc = parse_opt_ts(last)?;
        let (first, last): (Option<String>, Option<String>) = self.conn.query_row(
            &format!("SELECT MIN({DOC_EFFECTIVE_DATE}), MAX({DOC_EFFECTIVE_DATE}) FROM {DOC_FROM}"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        o.first_document_utc = parse_opt_ts(first)?;
        o.last_document_utc = parse_opt_ts(last)?;

        if o.messages > 0 {
            o.counts_by_kind.push(KindCount {
                kind: ItemKind::Message,
                count: o.messages,
            });
        }
        let mut by_kind: BTreeMap<ItemKind, u64> = BTreeMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT kind, COUNT(*) FROM documents GROUP BY kind")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (label, n) = row?;
            let kind = ItemKind::from_label(&label)
                .ok_or_else(|| VaultError::Corrupt(format!("unknown document kind {label:?}")))?;
            *by_kind.entry(kind).or_default() += u64::try_from(n).unwrap_or(0);
        }
        o.counts_by_kind.extend(
            by_kind
                .into_iter()
                .map(|(kind, count)| KindCount { kind, count }),
        );
        if o.recordings > 0 {
            o.counts_by_kind.push(KindCount {
                kind: ItemKind::Recording,
                count: o.recordings,
            });
        }

        let mut stmt = self.conn.prepare(
            "SELECT record_json, imported_at_utc FROM extraction_records ORDER BY rowid",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (json, at) = row?;
            o.records.push(RecordSummary {
                record: serde_json::from_str(&json)?,
                imported_at_utc: parse_ts(&at)?,
            });
        }

        let mut stmt = self
            .conn
            .prepare("SELECT tag, COUNT(*) AS n FROM tags GROUP BY tag ORDER BY n DESC, tag")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        for row in rows {
            let (tag, n) = row?;
            o.tags.push(TagCount {
                tag,
                count: u64::try_from(n).unwrap_or(0),
            });
        }
        Ok(o)
    }
}
