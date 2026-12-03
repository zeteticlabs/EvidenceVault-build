//! Private, read-only snapshots of SQLite sources.
//!
//! SQLite may create `-wal` / `-shm` files next to any database it opens (even read-only, for a
//! WAL-mode file). To keep sources untouched we copy the database, plus its `-wal` file when one
//! exists, into a scratch folder and let SQLite open only the copy.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use vault_core::HashedFile;
use vault_core::hash::{hash_file, sha256_file};

use crate::error::{IngestError, Result};

/// A copy of a SQLite file (and its `-wal`, if any) in a scratch folder that is deleted on drop.
pub(crate) struct Snapshot {
    _dir: TempDir,
    /// The copied database.
    pub path: PathBuf,
    /// Hashes of the bytes that were read, labelled with the original paths.
    pub hashes: Vec<HashedFile>,
    /// True when the original changed between the copy and a second read (e.g. Messages was
    /// writing to it). The hashes always describe the bytes that were actually parsed.
    pub changed_while_reading: bool,
}

/// Path of the write-ahead log that belongs to `db`.
fn wal_path(db: &Path) -> PathBuf {
    let mut name = OsString::from(db.as_os_str());
    name.push("-wal");
    PathBuf::from(name)
}

/// Copies `source` (and `source-wal` when present and non-empty) into a new scratch folder.
/// The scratch folder is created inside `scratch_parent`, or the system temp folder when `None`.
pub(crate) fn take(source: &Path, scratch_parent: Option<&Path>) -> Result<Snapshot> {
    let meta = fs::metadata(source).map_err(|e| IngestError::io(source, e))?;
    if !meta.is_file() {
        return Err(IngestError::io(
            source,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"),
        ));
    }

    let dir = match scratch_parent {
        Some(parent) => {
            fs::create_dir_all(parent).map_err(|e| IngestError::io(parent, e))?;
            tempfile::Builder::new()
                .prefix("snapshot-")
                .tempdir_in(parent)
                .map_err(|e| IngestError::io(parent, e))?
        }
        None => tempfile::Builder::new()
            .prefix("evidence-vault-snapshot-")
            .tempdir()
            .map_err(|e| IngestError::io(std::env::temp_dir(), e))?,
    };

    let file_name = source
        .file_name()
        .map(|n| n.to_owned())
        .unwrap_or_else(|| OsString::from("source.db"));
    let copy = dir.path().join(&file_name);
    fs::copy(source, &copy).map_err(|e| IngestError::io(source, e))?;
    let mut hashes = vec![
        hash_file(&copy, source.display().to_string()).map_err(|e| IngestError::io(&copy, e))?,
    ];
    let mut originals = vec![(source.to_path_buf(), copy.clone())];

    let wal = wal_path(source);
    if fs::metadata(&wal)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
    {
        let wal_copy = wal_path(&copy);
        fs::copy(&wal, &wal_copy).map_err(|e| IngestError::io(&wal, e))?;
        hashes.push(
            hash_file(&wal_copy, wal.display().to_string())
                .map_err(|e| IngestError::io(&wal_copy, e))?,
        );
        originals.push((wal, wal_copy));
    }

    // Read the originals a second time: if they no longer match the copy, say so.
    let mut changed_while_reading = false;
    for ((original, _), hashed) in originals.iter().zip(&hashes) {
        match sha256_file(original) {
            Ok((digest, _)) if digest == hashed.sha256 => {}
            _ => changed_while_reading = true,
        }
    }

    Ok(Snapshot {
        _dir: dir,
        path: copy,
        hashes,
        changed_while_reading,
    })
}
