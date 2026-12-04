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
//!   {key, previous_name, name}`) go in one transaction; [`Vault::verify`] replays the audit
//!   log and requires the table to match it exactly (`case_people_mismatched`).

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

/// True for the key of a person she named herself (not a message handle).
pub fn is_case_person_key(key: &str) -> bool {
    key.starts_with(CASE_PERSON_PREFIX)
}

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

/// The name as stored: spaces trimmed, runs of spaces (and any control character) made one.
pub fn tidy_person_name(name: &str) -> String {
    name.split(|c: char| c.is_whitespace() || c.is_control())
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
        Ok(self
            .person_names()?
            .into_iter()
            .find(|(k, n)| Some(k.as_str()) != except && same_person_name(n, name))
            .map(|(_, n)| n))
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
        if let Some(existing) = self.person_with_name(&name, Some(key))? {
            return Err(VaultError::InvalidInput(format!(
                "{existing} is already in this case."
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

    /// True when `key` is a message handle or a person she named.
    pub(crate) fn person_known(&self, key: &str) -> Result<bool> {
        let sql = if is_case_person_key(key) {
            "SELECT 1 FROM case_people WHERE key = ?1"
        } else {
            "SELECT 1 FROM handles WHERE key = ?1"
        };
        Ok(self
            .conn
            .query_row(sql, [key], |_| Ok(()))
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
        if e.action != "case_person_added" && e.action != "case_person_renamed" {
            continue;
        }
        let Ok(d) = serde_json::from_str::<Json>(&e.detail_json) else {
            continue;
        };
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
