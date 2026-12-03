//! Message filters and the safe translation of a user's search text into an FTS5 query.

use chrono::{DateTime, Utc};
use rusqlite::types::Value;
use serde::{Deserialize, Serialize};

use crate::timefmt::fmt_ts;

/// Filters for [`crate::Vault::messages`]. Every filter that is set must match;
/// an empty list or `None` means "no filter".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageQuery {
    /// Only messages in these chats (`Chat::guid`).
    pub chat_guids: Vec<String>,
    /// Only messages sent by these handles (`Handle::key`), plus every message (the device
    /// owner's included) in a chat where one of them is a participant, so both sides of the
    /// conversation stay together.
    pub handle_keys: Vec<String>,
    /// Sent at or after this instant (inclusive).
    pub since: Option<DateTime<Utc>>,
    /// Sent before this instant (exclusive).
    pub until: Option<DateTime<Utc>>,
    /// Search text as a person types it; see [`fts5_query_from_user`]. Searches message
    /// text, subject and the sender's name and handle, and the machine transcripts of the
    /// voice notes a message carries.
    pub text: Option<String>,
    /// Return at most this many messages (after sorting).
    pub limit: Option<usize>,
}

/// Message filters shared by [`crate::Vault::messages`], the timeline and exhibit selection.
/// The messages table must be aliased `m`.
#[derive(Default)]
pub(crate) struct MessageFilter<'a> {
    pub chat_guids: &'a [String],
    pub handle_keys: &'a [String],
    pub since: Option<&'a DateTime<Utc>>,
    pub until: Option<&'a DateTime<Utc>>,
    pub text: Option<&'a str>,
    /// Messages carrying any of these tags.
    pub tags: &'a [String],
}

impl MessageFilter<'_> {
    /// Appends ` AND ...` clauses and their arguments. Returns false when the search text has
    /// nothing searchable in it, so nothing can match.
    pub(crate) fn push(&self, sql: &mut String, args: &mut Vec<Value>) -> bool {
        if !self.chat_guids.is_empty() {
            sql.push_str(&format!(
                " AND m.chat_guid IN ({})",
                placeholders(self.chat_guids.len())
            ));
            args.extend(self.chat_guids.iter().cloned().map(Value::Text));
        }
        if !self.handle_keys.is_empty() {
            let ph = placeholders(self.handle_keys.len());
            sql.push_str(&format!(
                " AND (m.sender IN ({ph}) OR m.chat_guid IN
                    (SELECT chat_guid FROM chat_participants WHERE handle_key IN ({ph})))"
            ));
            args.extend(self.handle_keys.iter().cloned().map(Value::Text));
            args.extend(self.handle_keys.iter().cloned().map(Value::Text));
        }
        if let Some(since) = self.since {
            sql.push_str(" AND m.sent_utc >= ?");
            args.push(Value::Text(fmt_ts(since)));
        }
        if let Some(until) = self.until {
            sql.push_str(" AND m.sent_utc < ?");
            args.push(Value::Text(fmt_ts(until)));
        }
        if !self.tags.is_empty() {
            sql.push_str(&format!(
                " AND m.guid IN (SELECT message_guid FROM tags WHERE tag IN ({}))",
                placeholders(self.tags.len())
            ));
            args.extend(self.tags.iter().cloned().map(Value::Text));
        }
        if let Some(text) = self.text.filter(|t| !t.trim().is_empty()) {
            let fts = fts5_query_from_user(text);
            let digits = number_fragment(text);
            match (fts, digits) {
                (Some(fts), None) => {
                    sql.push_str(" AND ");
                    push_words_match(sql, args, fts);
                }
                (fts, Some(digits)) => {
                    // A phone number or part of one: the words index holds a number as one
                    // token ("15555550123"), so "555-0123" would never match it there. Match
                    // the digits inside each person's number as well, both sides of their
                    // conversations included (as the person filter does).
                    let handles = format!(
                        "SELECT key FROM handles WHERE {} LIKE ?",
                        digits_only_sql("raw")
                    );
                    let pattern = format!("%{digits}%");
                    sql.push_str(&format!(
                        " AND (m.sender IN ({handles}) OR m.chat_guid IN \
                         (SELECT chat_guid FROM chat_participants WHERE handle_key IN ({handles}))"
                    ));
                    args.push(Value::Text(pattern.clone()));
                    args.push(Value::Text(pattern));
                    if let Some(fts) = fts {
                        sql.push_str(" OR ");
                        push_words_match(sql, args, fts);
                    }
                    sql.push(')');
                }
                (None, None) => return false,
            }
        }
        true
    }
}

/// The words condition for a message (aliased `m`): its own text, subject or sender name, or
/// the machine transcript of an audio attachment it carries (the words spoken in a voice note).
fn push_words_match(sql: &mut String, args: &mut Vec<Value>, fts: String) {
    sql.push_str(
        "(m.id IN (SELECT rowid FROM message_fts WHERE message_fts MATCH ?)
          OR m.guid IN (SELECT a.message_guid FROM attachments a
                        JOIN transcripts t ON t.attachment_sha256 = a.sha256
                        WHERE t.id IN (SELECT rowid FROM transcript_fts
                                       WHERE transcript_fts MATCH ?)))",
    );
    args.push(Value::Text(fts.clone()));
    args.push(Value::Text(fts));
}

/// Least digits a search needs before it is also matched inside phone numbers.
const MIN_NUMBER_DIGITS: usize = 3;

/// The digits of `text` when it looks like a phone number or part of one: only digits and
/// the punctuation people type in numbers (`+ - ( ) .` and spaces), with at least
/// [`MIN_NUMBER_DIGITS`] digits. `"555-0123"` gives `Some("5550123")`; `"pickup 5"` gives
/// `None`.
pub(crate) fn number_fragment(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('*');
    if !text
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '(' | ')' | '.' | ' '))
    {
        return None;
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (digits.len() >= MIN_NUMBER_DIGITS).then_some(digits)
}

/// SQL that strips the number punctuation [`number_fragment`] allows from `column`.
fn digits_only_sql(column: &str) -> String {
    let mut expr = column.to_string();
    for c in ["+", "-", "(", ")", ".", " "] {
        expr = format!("replace({expr}, '{c}', '')");
    }
    expr
}

/// The date a document is placed at: the user's date if set, else the one found at import.
/// Needs `documents d LEFT JOIN document_dates dd ON dd.document_id = d.id`.
pub(crate) const DOC_EFFECTIVE_DATE: &str = "COALESCE(dd.date_utc, d.document_date_utc)";

/// `FROM` clause for document queries that honour the user's date overlay.
pub(crate) const DOC_FROM: &str =
    "documents d LEFT JOIN document_dates dd ON dd.document_id = d.id";

/// Document filters shared by [`crate::Vault::documents`] and the timeline.
#[derive(Default)]
pub(crate) struct DocumentFilter<'a> {
    /// Kind labels (`pdf`, `email`, ...); `None` means every kind.
    pub kinds: Option<Vec<&'static str>>,
    /// Dated at or after (an undated document never matches a date bound).
    pub since: Option<&'a DateTime<Utc>>,
    pub until: Option<&'a DateTime<Utc>>,
    pub text: Option<&'a str>,
    pub tags: &'a [String],
    pub exclude_undated: bool,
}

impl DocumentFilter<'_> {
    /// Appends ` AND ...` clauses and their arguments. Returns false when nothing can match.
    pub(crate) fn push(&self, sql: &mut String, args: &mut Vec<Value>) -> bool {
        if let Some(kinds) = &self.kinds {
            if kinds.is_empty() {
                return false;
            }
            sql.push_str(&format!(" AND d.kind IN ({})", placeholders(kinds.len())));
            args.extend(kinds.iter().map(|k| Value::Text((*k).to_string())));
        }
        if self.exclude_undated {
            sql.push_str(&format!(" AND {DOC_EFFECTIVE_DATE} IS NOT NULL"));
        }
        if let Some(since) = self.since {
            sql.push_str(&format!(" AND {DOC_EFFECTIVE_DATE} >= ?"));
            args.push(Value::Text(fmt_ts(since)));
        }
        if let Some(until) = self.until {
            sql.push_str(&format!(" AND {DOC_EFFECTIVE_DATE} < ?"));
            args.push(Value::Text(fmt_ts(until)));
        }
        if !self.tags.is_empty() {
            sql.push_str(&format!(
                " AND d.id IN (SELECT message_guid FROM tags WHERE tag IN ({}))",
                placeholders(self.tags.len())
            ));
            args.extend(self.tags.iter().cloned().map(Value::Text));
        }
        if let Some(text) = self.text.filter(|t| !t.trim().is_empty()) {
            match fts5_query_from_user(text) {
                Some(fts) => {
                    sql.push_str(
                        " AND d.seq IN (SELECT rowid FROM document_fts WHERE document_fts MATCH ?)",
                    );
                    args.push(Value::Text(fts));
                }
                None => return false,
            }
        }
        true
    }
}

/// `?, ?, ?` with `n` placeholders.
pub(crate) fn placeholders(n: usize) -> String {
    vec!["?"; n].join(", ")
}

enum Item {
    Term { text: String, prefix: bool },
    Op(&'static str),
}

/// Turns free text into an FTS5 expression that can never be a syntax error.
///
/// - Words and `"quoted phrases"` become FTS5 phrase strings (quotes inside are escaped).
/// - `AND`, `OR`, `NOT` in capitals between two terms are boolean operators; elsewhere they
///   are ordinary words.
/// - A trailing `*` on a word means prefix search (`pick*` matches `pickup`).
/// - An unclosed quote runs to the end of the input.
/// - Terms with no letters or digits are dropped (the tokenizer would ignore them anyway).
///
/// Returns `None` when nothing searchable is left; callers treat that as "matches nothing".
pub fn fts5_query_from_user(input: &str) -> Option<String> {
    let mut items = Vec::new();
    let mut chars = input.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut phrase = String::new();
            for ch in chars.by_ref() {
                if ch == '"' {
                    break;
                }
                phrase.push(ch);
            }
            items.push(Item::Term {
                text: phrase,
                prefix: false,
            });
            continue;
        }
        let mut word = String::new();
        while let Some(&ch) = chars.peek() {
            if ch.is_whitespace() || ch == '"' {
                break;
            }
            word.push(ch);
            chars.next();
        }
        match word.as_str() {
            "AND" => items.push(Item::Op("AND")),
            "OR" => items.push(Item::Op("OR")),
            "NOT" => items.push(Item::Op("NOT")),
            _ => {
                let trimmed = word.trim_end_matches('*');
                let prefix = trimmed.len() < word.len();
                items.push(Item::Term {
                    text: trimmed.to_string(),
                    prefix,
                });
            }
        }
    }

    // Keep searchable terms; operators only where a term sits on both sides.
    let mut out = String::new();
    let mut have_term = false;
    let mut pending_op: Option<&'static str> = None;
    let push_term =
        |out: &mut String, have: &mut bool, op: Option<&str>, text: &str, prefix: bool| {
            if !text.chars().any(char::is_alphanumeric) {
                return false;
            }
            if *have {
                out.push(' ');
                if let Some(op) = op {
                    out.push_str(op);
                    out.push(' ');
                }
            }
            out.push('"');
            out.push_str(&text.replace('"', "\"\""));
            out.push('"');
            if prefix {
                out.push('*');
            }
            *have = true;
            true
        };
    for item in items {
        match item {
            Item::Op(op) => {
                if have_term && pending_op.is_none() {
                    pending_op = Some(op);
                } else {
                    // Leading or doubled operator: search for the word itself.
                    push_term(&mut out, &mut have_term, pending_op, op, false);
                    pending_op = None;
                }
            }
            Item::Term { text, prefix } => {
                if push_term(&mut out, &mut have_term, pending_op, &text, prefix) {
                    pending_op = None;
                }
            }
        }
    }
    if let Some(op) = pending_op {
        // Trailing operator: search for the word itself.
        push_term(&mut out, &mut have_term, None, op, false);
    }
    have_term.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::fts5_query_from_user as q;

    #[test]
    fn words_and_phrases() {
        assert_eq!(q("pickup late").as_deref(), Some(r#""pickup" "late""#));
        assert_eq!(
            q(r#""missed pickup" friday"#).as_deref(),
            Some(r#""missed pickup" "friday""#)
        );
        assert_eq!(q(r#"say "hi"#).as_deref(), Some(r#""say" "hi""#));
    }

    #[test]
    fn operators_only_between_terms() {
        assert_eq!(q("a OR b").as_deref(), Some(r#""a" OR "b""#));
        assert_eq!(q("NOT a").as_deref(), Some(r#""NOT" "a""#));
        assert_eq!(q("a NOT").as_deref(), Some(r#""a" "NOT""#));
        assert_eq!(q("a OR OR b").as_deref(), Some(r#""a" OR "OR" "b""#));
        assert_eq!(q("a or b").as_deref(), Some(r#""a" "or" "b""#));
    }

    #[test]
    fn prefix_and_odd_characters() {
        assert_eq!(q("pick*").as_deref(), Some(r#""pick"*"#));
        assert_eq!(
            q(r#"it's 5:30 (ok) a"b"#).as_deref(),
            Some(r#""it's" "5:30" "(ok)" "a" "b""#)
        );
        assert_eq!(q("!!! ???"), None);
        assert_eq!(q("   "), None);
        assert_eq!(q("*"), None);
        assert_eq!(q(r#""""#), None);
    }
}
