//! People she names herself (schema 7, docs/RECORDINGS.md contract change 2026-12-03 "A person
//! in the case").
//!
//! A case with recordings but no messages from the other parent has no handle to pick on a
//! "Who is speaking?" card. She can type the person's name instead; the vault keeps it in
//! `case_people` under a key `person-<uuid v4>` that a speaker decision names exactly as it
//! names a message handle (`SpeakerChoice::Person { handle_key }`), so the person is a
//! first-class choice everywhere: voice prints and suggestions, Patterns FLAGs, Ask's
//! attribution checks, exhibits and the custody record.
//!
//! - An overlay, not evidence: the raw `handles` table (and `raw_digest`) are never touched,
//!   and a typed person is never merged with a handle, even when she later imports messages
//!   from the same person.
//! - Every write and its audit event (`case_person_added {key, name}`, `case_person_renamed
//!   {key, previous_name, name}`, `case_person_removed {key, name}`) go in one transaction;
//!   [`Vault::verify`] replays the audit log and requires the table to match it exactly
//!   (`case_people_mismatched`).
//! - A person is told apart from a message handle by the table they are in, never by the key's
//!   shape: a message handle's key is its raw address, which can itself start with `person-`.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::audit::{self, AuditEvent};
use crate::error::{Result, VaultError};
use crate::timefmt::{fmt_ts, parse_ts};
use crate::vault::{Vault, VerifyReport};

/// Keys of people she named herself start with this (`person-<uuid v4>`).
pub const CASE_PERSON_PREFIX: &str = "person-";
/// The longest name she can type, in characters.
pub const PERSON_NAME_MAX_CHARS: usize = 80;

/// True when the key has the shape of a person she named herself (`person-...`). Only a hint:
/// a message handle's key is its raw address and can start the same way, so whether someone
/// is a person she named is decided by [`Vault::is_case_person`] (the table), never by this.
pub fn is_case_person_key(key: &str) -> bool {
    key.starts_with(CASE_PERSON_PREFIX)
}

/// One name a person she named herself had, from when (replayed from the audit log).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameSince {
    pub name: String,
    pub from_utc: DateTime<Utc>,
}

/// Invisible format characters (Unicode category Cf: zero-width spaces, direction marks and
/// isolates, the byte order mark, soft hyphens, tags). Pasted names carry them (a contact copied
/// from WhatsApp is wrapped in isolates); kept, they would make a twin of a name already in the
/// case or reorder the name in a PDF. Zero-width joiner and non-joiner are handled apart: they
/// shape letters in some scripts (Persian), so they stay inside a word.
fn is_format_char(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Zero-width non-joiner and joiner: kept inside a word, dropped at its edges.
const JOINERS: [char; 2] = ['\u{200C}', '\u{200D}'];

/// A person she named herself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasePerson {
    /// `person-<uuid v4>`.
    pub key: String,
    pub name: String,
    pub added_utc: DateTime<Utc>,
}

/// Why a typed name cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PersonNameProblem {
    /// Nothing but spaces.
    Empty,
    /// Over [`PERSON_NAME_MAX_CHARS`].
    TooLong,
    /// "Me", "You", "I": her own voice has its own button.
    ItsYou,
    /// Not a name: no letter, or words the app uses for voices ("Voice 2", "Someone else",
    /// "Not sure"), which would read like an unconfirmed voice in Ask and Patterns.
    NotAName,
}

impl PersonNameProblem {
    /// Plain words for her.
    pub fn words(self) -> &'static str {
        match self {
            PersonNameProblem::Empty => "Type the person's name.",
            PersonNameProblem::TooLong => "That name is too long. Use 80 letters or fewer.",
            PersonNameProblem::ItsYou => "For your own voice, choose Me.",
            PersonNameProblem::NotAName => "Type the person's name, for example Alex Example.",
        }
    }
}

/// The name as stored: spaces trimmed, runs of spaces (and any control character) made one,
/// invisible format characters dropped (joiners kept only inside a word).
pub fn tidy_person_name(name: &str) -> String {
    name.split(|c: char| c.is_whitespace() || c.is_control())
        .map(|w| {
            let kept: String = w
                .chars()
                .filter(|&c| JOINERS.contains(&c) || !is_format_char(c))
                .collect();
            kept.trim_matches(JOINERS.as_slice()).to_string()
        })
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The tidied name, or why it cannot be used.
pub fn check_person_name(name: &str) -> std::result::Result<String, PersonNameProblem> {
    let tidy = tidy_person_name(name);
    if tidy.is_empty() {
        return Err(PersonNameProblem::Empty);
    }
    if tidy.chars().count() > PERSON_NAME_MAX_CHARS {
        return Err(PersonNameProblem::TooLong);
    }
    let lower = tidy.to_lowercase();
    if matches!(lower.as_str(), "me" | "you" | "i" | "myself" | "me myself") {
        return Err(PersonNameProblem::ItsYou);
    }
    let first = lower.split(' ').next().unwrap_or("");
    if !tidy.chars().any(char::is_alphabetic)
        || first == "voice"
        || first == "voices"
        || lower.starts_with("someone")
        || lower.starts_with("not sure")
        || lower == "unknown"
        || tidy.contains(['[', ']'])
    {
        return Err(PersonNameProblem::NotAName);
    }
    Ok(tidy)
}

/// True when two names are the same person's name as she would read them (case and spaces
/// ignored).
pub fn same_person_name(a: &str, b: &str) -> bool {
    let a = tidy_person_name(a).to_lowercase();
    !a.is_empty() && a == tidy_person_name(b).to_lowercase()
}

fn invalid(p: PersonNameProblem) -> VaultError {
    VaultError::InvalidInput(p.words().to_string())
}

impl Vault {
    /// People she named herself, by name.
    pub fn case_people(&self) -> Result<Vec<CasePerson>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, name, added_utc FROM case_people ORDER BY name, key")?;
        let rows: Vec<(String, String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter()
            .map(|(key, name, at)| {
                Ok(CasePerson {
                    key,
                    name,
                    added_utc: parse_ts(&at)?,
                })
            })
            .collect()
    }

    /// Every person a speaker decision can name, key -> the name she sees: message handles
    /// (their contact name, else the phone number or address) and the people she named
    /// herself.
    pub fn person_names(&self) -> Result<BTreeMap<String, String>> {
        let mut out: BTreeMap<String, String> = self
            .handles()?
            .into_iter()
            .map(|h| {
                let name = h
                    .display_name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or(h.raw);
                (h.key, name)
            })
            .collect();
        for p in self.case_people()? {
            out.insert(p.key, p.name);
        }
        Ok(out)
    }

    /// The name of someone already in the case under this name (a handle's contact name or a
    /// person she named), other than `except`.
    fn person_with_name(&self, name: &str, except: Option<&str>) -> Result<Option<String>> {
        Ok(self.person_with_name_key(name, except)?.map(|(_, n)| n))
    }

    /// [`Vault::person_with_name`] with the person's key.
    fn person_with_name_key(
        &self,
        name: &str,
        except: Option<&str>,
    ) -> Result<Option<(String, String)>> {
        Ok(self
            .person_names()?
            .into_iter()
            .find(|(k, n)| Some(k.as_str()) != except && same_person_name(n, name)))
    }

    /// Adds a person she named herself. Refused (`InvalidInput`, plain words) for an empty,
    /// too long or reserved name, and for a name someone in the case already has (the window
    /// offers that person instead of a twin). Audited `case_person_added {key, name}`.
    pub fn add_case_person(&mut self, name: &str) -> Result<CasePerson> {
        let name = check_person_name(name).map_err(invalid)?;
        if let Some(existing) = self.person_with_name(&name, None)? {
            return Err(VaultError::InvalidInput(format!(
                "{existing} is already in this case."
            )));
        }
        let person = CasePerson {
            key: format!("{CASE_PERSON_PREFIX}{}", uuid::Uuid::new_v4()),
            name,
            added_utc: Utc::now(),
        };
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO case_people (key, name, added_utc) VALUES (?1, ?2, ?3)",
            params![person.key, person.name, fmt_ts(&person.added_utc)],
        )?;
        audit::append(
            &tx,
            "case_person_added",
            &json!({ "key": person.key, "name": person.name }),
        )?;
        tx.commit()?;
        Ok(person)
    }

    /// Fixes the name of a person she named herself (a typo). Only her own people can be
    /// renamed (a handle's name comes from her messages). Refused like [`Vault::add_case_person`]
    /// for a bad name or a name someone else in the case has. The same name again changes
    /// nothing. Audited `case_person_renamed {key, previous_name, name}`.
    pub fn rename_case_person(&mut self, key: &str, name: &str) -> Result<CasePerson> {
        let name = check_person_name(name).map_err(invalid)?;
        let current: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT name, added_utc FROM case_people WHERE key = ?1",
                [key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((previous, added)) = current else {
            return Err(VaultError::NotFound(format!("person {key}")));
        };
        let added_utc = parse_ts(&added)?;
        if previous == name {
            return Ok(CasePerson {
                key: key.to_string(),
                name,
                added_utc,
            });
        }
        if let Some((other, existing)) = self.person_with_name_key(&name, Some(key))? {
            let next = if self.is_case_person(&other)? {
                format!(
                    "To use {existing} for this voice, press Change and choose {existing} instead."
                )
            } else {
                format!(
                    "That {existing} is from your messages. To use them for this voice, press \
                     Change and choose {existing} instead."
                )
            };
            return Err(VaultError::InvalidInput(format!(
                "{existing} is already in this case. {next}"
            )));
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE case_people SET name = ?2 WHERE key = ?1",
            params![key, name],
        )?;
        audit::append(
            &tx,
            "case_person_renamed",
            &json!({ "key": key, "previous_name": previous, "name": name }),
        )?;
        tx.commit()?;
        Ok(CasePerson {
            key: key.to_string(),
            name,
            added_utc,
        })
    }

    /// Removes a person she named herself whom nothing names any more: Undo right after
    /// "Add <name>" (a misspelled name must not stay on every card). Refused while any speaker
    /// decision or voice print names them. Audited `case_person_removed {key, name}`;
    /// [`Vault::verify`] replays it.
    pub fn remove_case_person(&mut self, key: &str) -> Result<()> {
        let name: Option<String> = self
            .conn
            .query_row("SELECT name FROM case_people WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(name) = name else {
            return Err(VaultError::NotFound(format!("person {key}")));
        };
        if self.case_person_in_use(key)? {
            return Err(VaultError::InvalidInput(format!(
                "{name} is named on a recording, so they stay in this case."
            )));
        }
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM case_people WHERE key = ?1", [key])?;
        audit::append(
            &tx,
            "case_person_removed",
            &json!({ "key": key, "name": name }),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// True while a speaker decision or a voice print names `key`.
    fn case_person_in_use(&self, key: &str) -> Result<bool> {
        Ok(self.person_recording_counts()?.contains_key(key)
            || self
                .conn
                .query_row(
                    "SELECT 1 FROM voice_prints WHERE who_key = 'handle:' || ?1 LIMIT 1",
                    [key],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
    }

    /// For each person (message handle or typed) a speaker decision names: on how many
    /// recordings. "Fix the name" says how many recordings a new name changes.
    pub fn person_recording_counts(&self) -> Result<BTreeMap<String, u64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT recording_id, choice_json FROM speaker_decisions")?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        for (rec, choice) in rows {
            if let Ok(crate::SpeakerChoice::Person { handle_key }) = serde_json::from_str(&choice) {
                seen.insert((handle_key, rec));
            }
        }
        let mut out: BTreeMap<String, u64> = BTreeMap::new();
        for (key, _) in seen {
            *out.entry(key).or_insert(0) += 1;
        }
        Ok(out)
    }

    /// True when `key` is a person she named herself (in `case_people`), whatever its shape.
    pub fn is_case_person(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM case_people WHERE key = ?1",
                [key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// The names each person she named herself has had, oldest first, replayed from the audit
    /// log (`case_person_added` / `case_person_renamed`). Only people still in the case. The
    /// exhibit prints the name she confirmed when a voice was decided before a rename.
    pub fn case_people_history(&self) -> Result<BTreeMap<String, Vec<NameSince>>> {
        let current: BTreeSet<String> = self.case_people()?.into_iter().map(|p| p.key).collect();
        let mut out: BTreeMap<String, Vec<NameSince>> = BTreeMap::new();
        for e in audit::all(&self.conn)? {
            match e.action.as_str() {
                "case_person_added" | "case_person_renamed" => {}
                "case_person_removed" => {
                    if let Ok(d) = serde_json::from_str::<Json>(&e.detail_json)
                        && let Some(k) = d.get("key").and_then(Json::as_str)
                    {
                        out.remove(k);
                    }
                    continue;
                }
                _ => continue,
            }
            let Ok(d) = serde_json::from_str::<Json>(&e.detail_json) else {
                continue;
            };
            if let (Some(k), Some(n)) = (
                d.get("key").and_then(Json::as_str),
                d.get("name").and_then(Json::as_str),
            ) && current.contains(k)
            {
                out.entry(k.to_string()).or_default().push(NameSince {
                    name: n.to_string(),
                    from_utc: e.at_utc,
                });
            }
        }
        Ok(out)
    }

    /// True when `key` is a message handle or a person she named (by the tables, never by
    /// the key's shape: a handle's raw address can start with `person-`).
    pub(crate) fn person_known(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM handles WHERE key = ?1
                 UNION ALL SELECT 1 FROM case_people WHERE key = ?1 LIMIT 1",
                [key],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }
}

/// The people part of [`Vault::verify`]: `case_people` must equal the audit log's replay.
pub(crate) fn verify_people(
    conn: &Connection,
    events: &[AuditEvent],
    report: &mut VerifyReport,
) -> Result<()> {
    let mut replayed: BTreeMap<String, String> = BTreeMap::new();
    for e in events {
        let removed = e.action == "case_person_removed";
        if e.action != "case_person_added" && e.action != "case_person_renamed" && !removed {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Json>(&e.detail_json) else {
            continue;
        };
        if removed {
            if let Some(k) = d.get("key").and_then(Json::as_str) {
                replayed.remove(k);
            }
            continue;
        }
        if let (Some(k), Some(n)) = (
            d.get("key").and_then(Json::as_str),
            d.get("name").and_then(Json::as_str),
        ) {
            replayed.insert(k.to_string(), n.to_string());
        }
    }
    let mut stmt = conn.prepare("SELECT key, name FROM case_people")?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    report.case_people_checked = u64::try_from(rows.len()).unwrap_or(0);
    let mut bad: BTreeSet<String> = BTreeSet::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (key, name) in &rows {
        if replayed.get(key) != Some(name) {
            bad.insert(key.clone());
        }
        seen.insert(key);
    }
    for key in replayed.keys() {
        if !seen.contains(key.as_str()) {
            bad.insert(key.clone());
        }
    }
    report.case_people_mismatched = bad.into_iter().collect();
    Ok(())
}
