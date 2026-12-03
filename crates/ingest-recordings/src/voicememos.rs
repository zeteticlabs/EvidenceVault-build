//! Voice Memos inside an iPhone backup. Paths verified against iLEAPP
//! `scripts/artifacts/voiceRecordings.py` (artifact `voice_memos`): `*/Recordings/*Recordings.db*`,
//! `*/Recordings/*.m4a`, `*/Recordings/*.qta`, entitlement `group.com.apple.VoiceMemos.shared`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use ios_backup::{Backup, FileEntry, FileKind};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value as Json};
use vault_core::HashedFile;

use crate::header::{header_duration_ms, mp4_creation_time};
use crate::scan::probe_bytes;
use crate::time::{choose, core_data_time, time_from_file_name};
use crate::{RecordedTime, Result, TimeSource};

/// The Voice Memos app group's backup domain.
pub const VOICE_MEMOS_DOMAIN: &str = "AppDomainGroup-group.com.apple.VoiceMemos.shared";
/// iOS 13 and 14 keep Voice Memos here.
const MEDIA_DOMAIN: &str = "MediaDomain";
/// Audio file extensions Voice Memos writes.
const MEMO_EXTENSIONS: &[&str] = &["m4a", "qta", "wav", "caf"];
/// Databases, in the order they are read.
const DATABASES: &[(&str, &str)] = &[
    ("CloudRecordings.db", "ZCLOUDRECORDING"),
    ("Recordings.db", "ZRECORDING"),
];

/// One Voice Memos recording found in a backup.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundVoiceMemo {
    /// Stable key inside this backup: "<domain>/<relative path>".
    pub key: String,
    pub title: String,
    pub time: RecordedTime,
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
    /// In the phone's Recently Deleted (`ZEVICTIONDATE` set): still offered, with the note
    /// "In Recently Deleted on the phone".
    pub recently_deleted: bool,
    pub entry: FileEntry,
    /// The database row as read (every column), as JSON.
    pub source_row_json: Option<String>,
}

/// Everything [`find_voice_memos`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VoiceMemosFound {
    /// Newest first; unknown times last.
    pub recordings: Vec<FoundVoiceMemo>,
    /// Rows whose sound is not in the backup.
    pub listed_not_in_backup: u64,
    /// The database files read (with `-wal` / `-shm`), for the ExtractionRecord.
    pub databases: Vec<FileEntry>,
    /// Their hashes as copied: the plaintext, and for encrypted backups also the bytes as
    /// stored in the backup folder.
    pub database_hashes: Vec<HashedFile>,
}

/// The `(domain, prefix)` pairs to look in, among the backup's domains.
fn places(domains: &[String]) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    if domains.iter().any(|d| d == VOICE_MEMOS_DOMAIN) {
        out.push((VOICE_MEMOS_DOMAIN.to_string(), "Recordings/"));
    }
    if domains.iter().any(|d| d == MEDIA_DOMAIN) {
        out.push((MEDIA_DOMAIN.to_string(), "Media/Recordings/"));
    }
    for d in domains {
        if d.contains("VoiceMemos") && d != VOICE_MEMOS_DOMAIN {
            out.push((d.clone(), "Recordings/"));
        }
    }
    out
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn extension(rel: &str) -> Option<String> {
    let name = file_name(rel);
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
}

/// An audio file Voice Memos keeps: a known extension, and inside a `.composition` folder
/// only its `.m4a`.
fn is_memo_audio(rel: &str) -> bool {
    let Some(ext) = extension(rel) else {
        return false;
    };
    if !MEMO_EXTENSIONS.contains(&ext.as_str()) {
        return false;
    }
    let in_composition = rel
        .split('/')
        .rev()
        .skip(1)
        .any(|part| part.to_ascii_lowercase().ends_with(".composition"));
    !in_composition || ext == "m4a"
}

/// One database row: every column as JSON, plus the fields used.
struct Row {
    json: Map<String, Json>,
}

impl Row {
    fn text(&self, col: &str) -> Option<String> {
        match self.json.get(col)? {
            Json::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            _ => None,
        }
    }

    fn real(&self, col: &str) -> Option<f64> {
        self.json.get(col)?.as_f64()
    }

    fn present(&self, col: &str) -> bool {
        self.json.get(col).is_some_and(|v| !v.is_null())
    }

    fn title(&self) -> Option<String> {
        ["ZCUSTOMLABEL", "ZENCRYPTEDTITLE", "ZCUSTOMLABELFORSORTING"]
            .iter()
            .find_map(|c| self.text(c))
    }

    /// The last path component of `ZPATH`, lower-cased.
    fn file_key(&self) -> Option<String> {
        let path = self.text("ZPATH")?;
        let name = path.rsplit(['/', '\\']).next()?.trim();
        (!name.is_empty()).then(|| name.to_lowercase())
    }

    fn date(&self) -> Option<DateTime<Utc>> {
        self.real("ZDATE")
            .filter(|s| *s > 0.0)
            .and_then(core_data_time)
    }
}

/// Reads every row of `table` in the database copy at `path`, only the columns that exist.
fn read_rows(path: &Path, table: &str) -> Result<Vec<Row>> {
    // Our copy (with its -wal), opened writable so SQLite can apply the -wal; the backup is never touched.
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let exists: bool = conn.query_row(
        "SELECT count(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |r| r.get(0),
    )?;
    if !exists {
        return Ok(Vec::new());
    }
    let mut cols = Vec::new();
    {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
        let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
        for n in names {
            cols.push(n?);
        }
    }
    if cols.is_empty() {
        return Ok(Vec::new());
    }
    let list = cols
        .iter()
        .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = conn.prepare(&format!("SELECT {list} FROM \"{table}\""))?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut json = Map::new();
        for (i, c) in cols.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null => Json::Null,
                ValueRef::Integer(n) => Json::from(n),
                ValueRef::Real(f) => serde_json::Number::from_f64(f)
                    .map(Json::Number)
                    .unwrap_or(Json::Null),
                ValueRef::Text(t) => Json::String(String::from_utf8_lossy(t).into_owned()),
                ValueRef::Blob(b) => {
                    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
                    serde_json::json!({ "blob_hex": hex })
                }
            };
            json.insert(c.clone(), v);
        }
        out.push(Row { json });
    }
    Ok(out)
}

/// The header bytes of a backup file: read in place for a plain backup, else decrypted to a
/// scratch copy in `work_dir` that is removed again.
fn memo_header(backup: &Backup, entry: &FileEntry, scratch: &Path) -> Option<Vec<u8>> {
    if !backup.is_encrypted() {
        let id = &entry.file_id;
        let path = backup.path().join(id.get(..2)?).join(id);
        if let Ok(b) = probe_bytes(&path) {
            return Some(b);
        }
    }
    let tmp = scratch.join(format!("probe-{}", entry.file_id));
    let out = backup
        .extract(entry, &tmp)
        .ok()
        .and_then(|_| probe_bytes(&tmp).ok());
    let _ = fs::remove_file(&tmp);
    out
}

/// Every Voice Memos recording in `backup`: rows of `CloudRecordings.db` (and of
/// `Recordings.db` for files that one does not list) matched to audio files by file name,
/// plus audio files no row lists. Databases are copied into `work_dir` and read there.
/// Times: `ZDATE`, then the MP4 header, then the file name, else unknown; a source that
/// disagrees makes the time need a check.
pub fn find_voice_memos(backup: &Backup, work_dir: &Path, tz: Tz) -> Result<VoiceMemosFound> {
    let domains = backup.domains()?;
    let scratch = work_dir.join("voice-memos");
    fs::create_dir_all(&scratch)?;
    let mut found = VoiceMemosFound::default();

    // Audio files, by lower-cased file name (first place wins).
    let mut audio: Vec<FileEntry> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<Row> = Vec::new();
    let mut listed: HashSet<String> = HashSet::new();
    for (pi, (domain, prefix)) in places(&domains).into_iter().enumerate() {
        let entries = backup.list(&domain, prefix)?;
        for e in &entries {
            if e.kind == FileKind::File && is_memo_audio(&e.relative_path) {
                let key = file_name(&e.relative_path).to_lowercase();
                by_name.entry(key).or_insert(audio.len());
                audio.push(e.clone());
            }
        }
        // In each place: CloudRecordings.db first; Recordings.db only for files it lacks.
        let mut cloud_read = false;
        let mut cloud_keys: HashSet<String> = HashSet::new();
        for (db_name, table) in DATABASES {
            let is_cloud = *db_name == DATABASES[0].0;
            let rel = format!("{prefix}{db_name}");
            let Some(db) = entries.iter().find(|e| e.relative_path == rel) else {
                continue;
            };
            let dir = scratch.join(format!("db-{pi}"));
            fs::create_dir_all(&dir)?;
            let dest = dir.join(db_name);
            let got = backup.extract_detailed(db, &dest)?;
            found.database_hashes.push(got.plaintext);
            found.database_hashes.extend(got.ciphertext);
            found.databases.push(db.clone());
            for suffix in ["-wal", "-shm"] {
                let side = format!("{rel}{suffix}");
                if let Some(s) = entries.iter().find(|e| e.relative_path == side) {
                    let got =
                        backup.extract_detailed(s, &dir.join(format!("{db_name}{suffix}")))?;
                    found.database_hashes.push(got.plaintext);
                    found.database_hashes.extend(got.ciphertext);
                    found.databases.push(s.clone());
                }
            }
            for row in read_rows(&dest, table)? {
                let key = row.file_key();
                if is_cloud {
                    cloud_keys.extend(key.clone());
                } else if cloud_read {
                    // Recordings.db beside CloudRecordings.db: only files the latter lacks.
                    match &key {
                        Some(k) if !cloud_keys.contains(k) => {}
                        _ => continue,
                    }
                }
                if let Some(k) = &key
                    && !listed.insert(k.clone())
                {
                    continue; // Already listed in another place.
                }
                rows.push(row);
            }
            cloud_read |= is_cloud;
        }
    }

    let mut used: HashSet<usize> = HashSet::new();
    let mut memos = Vec::new();
    for row in rows {
        let Some(i) = row.file_key().and_then(|k| by_name.get(&k).copied()) else {
            found.listed_not_in_backup += 1;
            continue;
        };
        if !used.insert(i) {
            continue;
        }
        let entry = audio[i].clone();
        let header = memo_header(backup, &entry, &scratch);
        let mut times = Vec::new();
        if let Some(t) = row.date() {
            times.push((TimeSource::VoiceMemosDb, t));
        }
        if let Some(t) = header.as_deref().and_then(mp4_creation_time) {
            times.push((TimeSource::Mp4Header, t));
        }
        if let Some(t) = time_from_file_name(file_name(&entry.relative_path), tz) {
            times.push((TimeSource::FileName, t));
        }
        let duration_ms = row
            .real("ZDURATION")
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| (d * 1000.0).round() as u64)
            .or_else(|| {
                header
                    .as_deref()
                    .and_then(|b| header_duration_ms(b, extension(&entry.relative_path).as_deref()))
            });
        memos.push(FoundVoiceMemo {
            key: entry.logical_path(),
            title: row
                .title()
                .unwrap_or_else(|| stem(file_name(&entry.relative_path))),
            time: choose(&times, None, tz),
            duration_ms,
            size_bytes: entry.size.unwrap_or(0),
            recently_deleted: row.present("ZEVICTIONDATE"),
            source_row_json: Some(Json::Object(row.json).to_string()),
            entry,
        });
    }
    // Audio files no row lists.
    for (i, entry) in audio.iter().enumerate() {
        let name = file_name(&entry.relative_path).to_lowercase();
        if used.contains(&i) || by_name.get(&name) != Some(&i) {
            continue;
        }
        let header = memo_header(backup, entry, &scratch);
        let mut times = Vec::new();
        if let Some(t) = header.as_deref().and_then(mp4_creation_time) {
            times.push((TimeSource::Mp4Header, t));
        }
        if let Some(t) = time_from_file_name(file_name(&entry.relative_path), tz) {
            times.push((TimeSource::FileName, t));
        }
        memos.push(FoundVoiceMemo {
            key: entry.logical_path(),
            title: stem(file_name(&entry.relative_path)),
            time: choose(&times, None, tz),
            duration_ms: header
                .as_deref()
                .and_then(|b| header_duration_ms(b, extension(&entry.relative_path).as_deref())),
            size_bytes: entry.size.unwrap_or(0),
            recently_deleted: false,
            source_row_json: None,
            entry: entry.clone(),
        });
    }
    // Newest first, unknown times last; ties by key.
    memos.sort_by(|a, b| {
        b.time
            .utc
            .is_some()
            .cmp(&a.time.utc.is_some())
            .then(b.time.utc.cmp(&a.time.utc))
            .then(a.key.cmp(&b.key))
    });
    found.recordings = memos;
    let _ = fs::remove_dir(&scratch);
    Ok(found)
}

fn stem(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s.to_string(),
        _ => name.to_string(),
    }
}

/// Copies (or decrypts) one found recording to `dest` and returns its plaintext hash,
/// labelled with its backup path.
pub fn extract_voice_memo(
    backup: &Backup,
    memo: &FoundVoiceMemo,
    dest: &Path,
) -> Result<HashedFile> {
    Ok(backup.extract(&memo.entry, dest)?)
}
