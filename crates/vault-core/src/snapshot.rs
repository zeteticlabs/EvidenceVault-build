//! Copying a live SQLite database out of its home before anything opens it.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::model::{HashedFile, Sha256Hex};

/// Sibling files SQLite may keep next to a database; they hold committed data that is not
/// yet in the main file (WAL) or is needed to roll back a torn write (journal).
const SIDECAR_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// Copies a SQLite database and any `-wal`, `-shm` or `-journal` siblings into `dest_dir`
/// (created if needed), keeping their file names, and hashes each file from the exact bytes
/// read. The source files are only opened for reading and nothing is created next to them,
/// so a live database (Messages' `chat.db`) is never opened in place.
///
/// Returns the path of the copied database and one [`HashedFile`] per copied file; each
/// `logical_path` is the source file's path. Copies are not atomic across files: if the
/// source is being written at the same moment, run it again or quit the writing app first.
pub fn snapshot_sqlite(src: &Path, dest_dir: &Path) -> io::Result<(PathBuf, Vec<HashedFile>)> {
    let file_name = src.file_name().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "source path has no file name")
    })?;
    if !src.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("not a file: {}", src.display()),
        ));
    }
    fs::create_dir_all(dest_dir)?;
    let src_parent = src.parent().unwrap_or_else(|| Path::new("."));
    if same_dir(src_parent, dest_dir) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination folder must not be the source's own folder",
        ));
    }

    let dest_db = dest_dir.join(file_name);
    let mut hashed = vec![copy_and_hash(src, &dest_db)?];
    for suffix in SIDECAR_SUFFIXES {
        let mut name = file_name.to_os_string();
        name.push(suffix);
        let sibling = src_parent.join(&name);
        if sibling.is_file() {
            hashed.push(copy_and_hash(&sibling, &dest_dir.join(&name))?);
        }
    }
    Ok((dest_db, hashed))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn copy_and_hash(src: &Path, dest: &Path) -> io::Result<HashedFile> {
    let mut input = File::open(src)?;
    let mut output = File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        total += n as u64;
    }
    output.sync_all()?;
    Ok(HashedFile {
        logical_path: src.display().to_string(),
        sha256: Sha256Hex(hex::encode(hasher.finalize())),
        size_bytes: total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::{sha256_bytes, sha256_file};

    #[test]
    fn copies_db_and_sidecars_without_touching_source() {
        let src_dir = tempfile::tempdir().expect("tempdir");
        let dest_dir = tempfile::tempdir().expect("tempdir");
        let db = src_dir.path().join("chat.db");
        fs::write(&db, b"main bytes").expect("write");
        fs::write(src_dir.path().join("chat.db-wal"), b"wal bytes").expect("write");

        let (copy, hashed) = snapshot_sqlite(&db, &dest_dir.path().join("work")).expect("snapshot");
        assert_eq!(copy, dest_dir.path().join("work").join("chat.db"));
        assert_eq!(hashed.len(), 2);
        assert_eq!(hashed[0].sha256, sha256_bytes(b"main bytes"));
        assert_eq!(hashed[0].size_bytes, 10);
        assert_eq!(hashed[0].logical_path, db.display().to_string());
        assert_eq!(hashed[1].sha256, sha256_bytes(b"wal bytes"));
        assert_eq!(sha256_file(&copy).expect("hash").0, hashed[0].sha256);
        assert!(dest_dir.path().join("work").join("chat.db-wal").is_file());
        assert!(!dest_dir.path().join("work").join("chat.db-shm").exists());

        let mut names: Vec<_> = fs::read_dir(src_dir.path())
            .expect("list")
            .map(|e| e.expect("entry").file_name())
            .collect();
        names.sort();
        assert_eq!(names, vec!["chat.db", "chat.db-wal"]);
    }

    #[test]
    fn refuses_same_folder_and_missing_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("sms.db");
        fs::write(&db, b"x").expect("write");
        assert!(snapshot_sqlite(&db, dir.path()).is_err());
        assert!(snapshot_sqlite(&dir.path().join("nope.db"), &dir.path().join("w")).is_err());
    }
}
