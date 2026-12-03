//! Contact names from an iPhone or Mac address book, and handle matching rules.
//!
//! Supported layouts:
//! - iOS `AddressBook.sqlitedb`: `ABPerson` + `ABMultiValue` (property 3 = phone, 4 = email).
//! - macOS `AddressBook-v22.abcddb`: `ZABCDRECORD` + `ZABCDPHONENUMBER` / `ZABCDEMAILADDRESS`.
//!
//! Phone numbers match when their digits are equal, or, when both have at least ten digits,
//! when their last ten digits are equal (so `+1 (202) 555-0101` matches `2025550101`). Emails
//! match case-insensitively.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::error::{IngestError, Result};
use crate::snapshot;

/// Contact names keyed by phone digits and lowercase email.
#[derive(Clone, Debug, Default)]
pub struct ContactBook {
    /// `(digits, name)` in address-book order.
    phones: Vec<(String, String)>,
    /// Lowercase email -> name (first entry wins).
    emails: HashMap<String, String>,
}

/// The ASCII digits of `s`, in order.
pub(crate) fn digits(s: &str) -> String {
    s.chars().filter(char::is_ascii_digit).collect()
}

/// The last ten characters of an all-digit string (or all of it when shorter).
fn last_ten(d: &str) -> &str {
    &d[d.len().saturating_sub(10)..]
}

fn phones_match(a_digits: &str, b_digits: &str) -> bool {
    if a_digits.is_empty() || b_digits.is_empty() {
        return false;
    }
    a_digits == b_digits
        || (a_digits.len() >= 10
            && b_digits.len() >= 10
            && last_ten(a_digits) == last_ten(b_digits))
}

/// True when the user's `filter` (a phone number in any format, or an email / Apple ID)
/// refers to the device handle `handle_id`.
///
/// Phones: equal digits, or equal last ten digits when both have at least ten.
/// Emails: equal ignoring case and surrounding spaces.
pub fn handle_matches(filter: &str, handle_id: &str) -> bool {
    let filter = filter.trim();
    let handle_id = handle_id.trim();
    if filter.is_empty() || handle_id.is_empty() {
        return false;
    }
    if filter.eq_ignore_ascii_case(handle_id) {
        return true;
    }
    if filter.contains('@') || handle_id.contains('@') {
        return false;
    }
    phones_match(&digits(filter), &digits(handle_id))
}

/// Joins the non-empty parts of a person's name; falls back to organization, then nickname.
fn compose_name(
    first: Option<String>,
    middle: Option<String>,
    last: Option<String>,
    organization: Option<String>,
    nickname: Option<String>,
) -> Option<String> {
    let clean = |s: Option<String>| s.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let parts: Vec<String> = [first, middle, last]
        .into_iter()
        .filter_map(clean)
        .collect();
    if !parts.is_empty() {
        return Some(parts.join(" "));
    }
    clean(organization).or_else(|| clean(nickname))
}

/// Lowercase column names of `table`, empty when the table does not exist.
pub(crate) fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let names = stmt
        .query_map([table], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names.into_iter().map(|n| n.to_ascii_lowercase()).collect())
}

/// `alias.column` when the column exists, `NULL` otherwise.
fn col_or_null(columns: &HashSet<String>, alias: &str, column: &str) -> String {
    if columns.contains(&column.to_ascii_lowercase()) {
        format!("{alias}.{column}")
    } else {
        "NULL".to_string()
    }
}

/// One `(name, value)` row read from an address book.
type NamedValue = (Option<String>, Option<String>);

fn read_named_values(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<NamedValue>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        Ok((
            compose_name(
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ),
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    rows.collect()
}

impl ContactBook {
    /// Reads an iOS `AddressBook.sqlitedb` or macOS `AddressBook-v22.abcddb`. The file is
    /// copied to a private scratch folder first, so the original is never opened by SQLite.
    pub fn open(path: &Path) -> Result<ContactBook> {
        Ok(Self::open_with_hashes(path, None)?.0)
    }

    /// Like [`ContactBook::open`], also returning the hashes of the bytes read.
    pub(crate) fn open_with_hashes(
        path: &Path,
        scratch_parent: Option<&Path>,
    ) -> Result<(ContactBook, snapshot::Snapshot)> {
        let snap = snapshot::take(path, scratch_parent)?;
        let conn = Connection::open_with_flags(
            &snap.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| IngestError::address_book(path, e))?;
        let book = Self::read(&conn).map_err(|e| IngestError::address_book(path, e))?;
        drop(conn);
        Ok((book, snap))
    }

    fn read(conn: &Connection) -> std::result::Result<ContactBook, String> {
        let err = |e: rusqlite::Error| e.to_string();
        let person = table_columns(conn, "ABPerson").map_err(err)?;
        let multi = table_columns(conn, "ABMultiValue").map_err(err)?;
        let record = table_columns(conn, "ZABCDRECORD").map_err(err)?;
        let mut book = ContactBook::default();

        if !person.is_empty() && !multi.is_empty() {
            // iOS layout.
            let names = [
                col_or_null(&person, "p", "First"),
                col_or_null(&person, "p", "Middle"),
                col_or_null(&person, "p", "Last"),
                col_or_null(&person, "p", "Organization"),
                col_or_null(&person, "p", "Nickname"),
            ]
            .join(", ");
            let sql = |property: i32| {
                format!(
                    "SELECT {names}, v.value FROM ABMultiValue v \
                     JOIN ABPerson p ON p.ROWID = v.record_id \
                     WHERE v.property = {property} AND v.value IS NOT NULL \
                     ORDER BY p.ROWID, v.UID"
                )
            };
            for (name, value) in read_named_values(conn, &sql(3)).map_err(err)? {
                book.add_phone(name, value);
            }
            for (name, value) in read_named_values(conn, &sql(4)).map_err(err)? {
                book.add_email(name, value);
            }
            return Ok(book);
        }

        if !record.is_empty() {
            // macOS layout.
            let names = [
                col_or_null(&record, "r", "ZFIRSTNAME"),
                col_or_null(&record, "r", "ZMIDDLENAME"),
                col_or_null(&record, "r", "ZLASTNAME"),
                col_or_null(&record, "r", "ZORGANIZATION"),
                col_or_null(&record, "r", "ZNICKNAME"),
            ]
            .join(", ");
            let phones = table_columns(conn, "ZABCDPHONENUMBER").map_err(err)?;
            if phones.contains("zfullnumber") {
                let sql = format!(
                    "SELECT {names}, n.ZFULLNUMBER FROM ZABCDPHONENUMBER n \
                     JOIN ZABCDRECORD r ON r.Z_PK = n.ZOWNER ORDER BY r.Z_PK, n.Z_PK"
                );
                for (name, value) in read_named_values(conn, &sql).map_err(err)? {
                    book.add_phone(name, value);
                }
            }
            let emails = table_columns(conn, "ZABCDEMAILADDRESS").map_err(err)?;
            if emails.contains("zaddress") {
                let sql = format!(
                    "SELECT {names}, e.ZADDRESS FROM ZABCDEMAILADDRESS e \
                     JOIN ZABCDRECORD r ON r.Z_PK = e.ZOWNER ORDER BY r.Z_PK, e.Z_PK"
                );
                for (name, value) in read_named_values(conn, &sql).map_err(err)? {
                    book.add_email(name, value);
                }
            }
            return Ok(book);
        }

        Err("not an iOS AddressBook.sqlitedb or macOS AddressBook-v22.abcddb".to_string())
    }

    fn add_phone(&mut self, name: Option<String>, value: Option<String>) {
        if let (Some(name), Some(value)) = (name, value) {
            let d = digits(&value);
            if !d.is_empty() {
                self.phones.push((d, name));
            }
        }
    }

    fn add_email(&mut self, name: Option<String>, value: Option<String>) {
        if let (Some(name), Some(value)) = (name, value) {
            let key = value.trim().to_lowercase();
            if !key.is_empty() {
                self.emails.entry(key).or_insert(name);
            }
        }
    }

    /// Number of phone numbers and emails known.
    pub fn len(&self) -> usize {
        self.phones.len() + self.emails.len()
    }

    /// True when no phone numbers or emails were found.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The contact name for a device handle (`+15550100`, `name@example.com`), if known.
    /// An exact digit match wins over a last-ten-digit match.
    pub fn name_for(&self, handle_id: &str) -> Option<&str> {
        let handle_id = handle_id.trim();
        if handle_id.contains('@') {
            return self
                .emails
                .get(&handle_id.to_lowercase())
                .map(String::as_str);
        }
        let d = digits(handle_id);
        if d.is_empty() {
            return None;
        }
        self.phones
            .iter()
            .find(|(p, _)| *p == d)
            .or_else(|| self.phones.iter().find(|(p, _)| phones_match(p, &d)))
            .map(|(_, name)| name.as_str())
    }
}
