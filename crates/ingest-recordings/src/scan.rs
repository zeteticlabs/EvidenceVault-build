//! Files and folders she chose: which are recordings, and what their headers say.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono_tz::Tz;
use walkdir::WalkDir;

use crate::header::header_duration_ms;
use crate::time::recorded_time;
use crate::{AUDIO_EXTENSIONS, BLOB_MAX_BYTES, RecordedTime};

/// Most files taken from one choice of files and folders.
pub const MAX_FILES: usize = 2_000;
/// Files up to this size are read whole for their time and length.
const WHOLE_PROBE_BYTES: u64 = 8 * 1024 * 1024;
/// Otherwise the first 4 MiB are read (and an MP4 `moov` box wherever it sits).
const HEAD_BYTES: u64 = 4 * 1024 * 1024;
/// Largest `moov` box read from a large MP4.
const MOOV_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// A recording file found among her choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateFile {
    pub path: PathBuf,
    pub size_bytes: u64,
}

/// A chosen path that was not taken, with the reason in her words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedPath {
    pub path: PathBuf,
    pub reason: String,
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|a| a.eq_ignore_ascii_case(e)))
}

/// Recording files among `paths` (files, or folders walked recursively; hidden files and
/// folders skipped, links inside folders not followed, at most [`MAX_FILES`]). A file she
/// chose that is not a recording type, or is too large to copy, is skipped with a reason;
/// other files inside folders are passed over quietly. Each file is listed once.
pub fn scan_paths(paths: &[PathBuf]) -> (Vec<CandidateFile>, Vec<SkippedPath>) {
    let mut found = Vec::new();
    let mut skipped = Vec::new();
    let mut seen = HashSet::new();
    let mut over = false;
    let mut take =
        |path: &Path, size: u64, found: &mut Vec<CandidateFile>, skipped: &mut Vec<SkippedPath>| {
            let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !seen.insert(key) {
                return;
            }
            if size > BLOB_MAX_BYTES {
                skipped.push(SkippedPath {
                    path: path.to_path_buf(),
                    reason: "too large to copy".into(),
                });
            } else if found.len() >= MAX_FILES {
                if !over {
                    over = true;
                    skipped.push(SkippedPath {
                    path: path.to_path_buf(),
                    reason: format!(
                        "more than {MAX_FILES} recording files were chosen; the rest were not added"
                    ),
                });
                }
            } else {
                found.push(CandidateFile {
                    path: path.to_path_buf(),
                    size_bytes: size,
                });
            }
        };
    for chosen in paths {
        let meta = match std::fs::metadata(chosen) {
            Ok(m) => m,
            Err(_) => {
                skipped.push(SkippedPath {
                    path: chosen.clone(),
                    reason: "not found or not readable".into(),
                });
                continue;
            }
        };
        if meta.is_file() {
            if is_audio(chosen) {
                take(chosen, meta.len(), &mut found, &mut skipped);
            } else {
                skipped.push(SkippedPath {
                    path: chosen.clone(),
                    reason: "not a recording file the app can read".into(),
                });
            }
            continue;
        }
        if !meta.is_dir() {
            skipped.push(SkippedPath {
                path: chosen.clone(),
                reason: "not a file or folder".into(),
            });
            continue;
        }
        let mut walker = WalkDir::new(chosen)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter();
        while let Some(entry) = walker.next() {
            let Ok(entry) = entry else {
                continue;
            };
            if entry.depth() == 0 {
                continue;
            }
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            let kind = entry.file_type();
            if hidden || entry.file_name() == "__MACOSX" {
                if kind.is_dir() {
                    walker.skip_current_dir();
                }
                continue;
            }
            if !kind.is_file() || !is_audio(entry.path()) {
                continue;
            }
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            take(entry.path(), size, &mut found, &mut skipped);
        }
    }
    (found, skipped)
}

/// The bytes the header readers need: the whole file up to 8 MiB; otherwise the first 4 MiB,
/// or for an MP4 family file its `moov` box wherever it sits (it can be at the end).
pub fn probe_bytes(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    if len <= WHOLE_PROBE_BYTES {
        let mut all = Vec::with_capacity(len as usize);
        file.read_to_end(&mut all)?;
        return Ok(all);
    }
    if let Some(moov) = find_moov(&mut file, len)? {
        return Ok(moov);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut head = Vec::with_capacity(HEAD_BYTES as usize);
    file.take(HEAD_BYTES).read_to_end(&mut head)?;
    Ok(head)
}

/// Walks the top-level boxes of an MP4 family file by seeking; returns the whole `moov` box.
fn find_moov(file: &mut File, len: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut at = 0u64;
    let mut first = true;
    while at + 8 <= len {
        file.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 16];
        file.read_exact(&mut h[..8])?;
        let kind: [u8; 4] = [h[4], h[5], h[6], h[7]];
        if first
            && !matches!(
                &kind,
                b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip"
            )
        {
            return Ok(None);
        }
        first = false;
        let size = match u32::from_be_bytes([h[0], h[1], h[2], h[3]]) {
            0 => len - at,
            1 => {
                file.read_exact(&mut h[8..16])?;
                u64::from_be_bytes(h[8..16].try_into().unwrap_or_default())
            }
            n => u64::from(n),
        };
        if size < 8 || at + size > len {
            return Ok(None);
        }
        if &kind == b"moov" {
            if size > MOOV_MAX_BYTES {
                return Ok(None);
            }
            file.seek(SeekFrom::Start(at))?;
            let mut moov = vec![0u8; size as usize];
            file.read_exact(&mut moov)?;
            return Ok(Some(moov));
        }
        at += size;
    }
    Ok(None)
}

/// What a recording file on this computer says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFacts {
    pub time: RecordedTime,
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
}

/// Time and length of a file she chose (read only; large files only in part).
pub fn file_facts(path: &Path, tz: Tz) -> std::io::Result<FileFacts> {
    let meta = std::fs::metadata(path)?;
    let bytes = probe_bytes(path)?;
    let ext = path.extension().and_then(|e| e.to_str());
    Ok(FileFacts {
        time: recorded_time(path, &bytes, meta.modified().ok(), tz),
        duration_ms: header_duration_ms(&bytes, ext),
        size_bytes: meta.len(),
    })
}
