//! Opening a backup folder and reading files out of it. The backup folder is only ever
//! read: Manifest.db is copied (plain) or decrypted (encrypted) into the caller's work
//! folder before SQLite opens it, and every output path is checked to lie outside the
//! backup folder.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use secrecy::SecretString;
use sha2::{Digest, Sha256};
use vault_core::hash::hash_file;
use vault_core::model::{DeviceInfo, HashedFile, Sha256Hex, SourceKind};

use crate::crypto::decrypt_cbc_stream;
use crate::error::{BackupError, Result, io_ctx};
use crate::keybag::{ClassKeys, Keybag};
use crate::mbfile::{MbFile, parse_mbfile};
use crate::plists::{self, ManifestPlist};

/// What kind of entry a Manifest.db row describes (its `flags` column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A regular file (`flags` = 1).
    File,
    /// A folder (`flags` = 2).
    Directory,
    /// A symbolic link (`flags` = 4).
    Symlink,
    /// Any other `flags` value, kept as found.
    Other(i64),
}

impl FileKind {
    fn from_flags(flags: i64) -> FileKind {
        match flags {
            1 => FileKind::File,
            2 => FileKind::Directory,
            4 => FileKind::Symlink,
            other => FileKind::Other(other),
        }
    }
}

/// One row of Manifest.db's `Files` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// `fileID`: SHA-1 of `domain-relativePath`, also the file's name inside the backup.
    pub file_id: String,
    /// e.g. `HomeDomain`, `MediaDomain`, `AppDomain-net.whatsapp.WhatsApp`.
    pub domain: String,
    /// Path inside the domain, e.g. `Library/SMS/sms.db`.
    pub relative_path: String,
    pub kind: FileKind,
    /// Raw `flags` value.
    pub flags: i64,
    /// `Size` from the file's metadata, if recorded.
    pub size: Option<u64>,
    /// Data protection class (`ProtectionClass`), if recorded.
    pub protection_class: Option<u32>,
    /// Unix mode bits, if recorded.
    pub mode: Option<u32>,
    /// `LastModified` from the file's metadata.
    pub last_modified_utc: Option<DateTime<Utc>>,
    /// True when the metadata carries a per-file key (the bytes on disk are encrypted).
    pub has_file_key: bool,
    /// Set when the `file` metadata column was missing or could not be read.
    pub metadata_problem: Option<String>,
    /// The wrapped per-file key (useless without the unlocked keybag).
    wrapped_key: Option<Vec<u8>>,
}

impl FileEntry {
    /// `domain/relative_path`, the logical path used in hash records.
    pub fn logical_path(&self) -> String {
        format!("{}/{}", self.domain, self.relative_path)
    }
}

/// The result of extracting one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedFile {
    /// Where the plaintext was written.
    pub path: PathBuf,
    /// Hash of the plaintext, labelled `domain/relative_path`.
    pub plaintext: HashedFile,
    /// For encrypted backups: hash of the bytes as stored in the backup folder.
    pub ciphertext: Option<HashedFile>,
    /// A remark worth keeping with the record (size disagreement, empty placeholder, ...).
    pub note: Option<String>,
}

/// An opened backup. See [`Backup::open`].
pub struct Backup {
    root: PathBuf,
    root_canonical: PathBuf,
    encrypted: bool,
    info: DeviceInfo,
    class_keys: Option<ClassKeys>,
    manifest_db: PathBuf,
    conn: Connection,
    source_hashes: Vec<HashedFile>,
    warnings: Vec<String>,
}

impl std::fmt::Debug for Backup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backup")
            .field("root", &self.root)
            .field("encrypted", &self.encrypted)
            .field("info", &self.info)
            .field("manifest_db", &self.manifest_db)
            .finish_non_exhaustive()
    }
}

static WORK_COUNTER: AtomicU64 = AtomicU64::new(0);

const FILE_COLUMNS: &str = "fileID, domain, relativePath, flags, file";

impl Backup {
    /// Opens the backup folder at `path` (the folder holding `Manifest.plist`).
    ///
    /// For an encrypted backup `password` is required: the keybag is unlocked with it
    /// (`PasswordRequired` without one, `WrongPassword` if it does not unlock) and
    /// Manifest.db is decrypted into `work_dir`. For a plain backup Manifest.db is copied
    /// into `work_dir` so SQLite never touches the original. `work_dir` is created if
    /// needed; the caller removes it when done.
    pub fn open(path: &Path, password: Option<SecretString>, work_dir: &Path) -> Result<Backup> {
        let root = path.to_path_buf();
        let root_canonical = fs::canonicalize(&root).map_err(io_ctx(format!(
            "cannot open backup folder {}",
            root.display()
        )))?;
        let manifest_plist_path = root.join("Manifest.plist");
        let manifest_db_path = root.join("Manifest.db");
        if !manifest_plist_path.is_file() {
            return Err(BackupError::UnsupportedBackup(format!(
                "{} has no Manifest.plist",
                root.display()
            )));
        }
        if !manifest_db_path.is_file() {
            let why = if root.join("Manifest.mbdb").is_file() {
                "it uses the iOS 9 and older Manifest.mbdb format"
            } else {
                "it has no Manifest.db"
            };
            return Err(BackupError::UnsupportedBackup(format!(
                "{}: {why}",
                root.display()
            )));
        }

        let mut source_hashes = Vec::new();
        let mut warnings = Vec::new();
        let mut read_optional = |name: &str| -> Result<Option<plist::Dictionary>> {
            let p = root.join(name);
            if !p.is_file() {
                return Ok(None);
            }
            source_hashes.push(hash_file(&p, name).map_err(io_ctx(format!("hashing {name}")))?);
            Ok(Some(plists::read_plist_dict(&p)?))
        };
        let info_dict = read_optional("Info.plist")?;
        let manifest_dict = read_optional("Manifest.plist")?
            .ok_or_else(|| BackupError::UnsupportedBackup("Manifest.plist vanished".into()))?;
        let status_dict = read_optional("Status.plist")?;
        let manifest = plists::parse_manifest(&manifest_dict);
        let info = plists::device_info(info_dict.as_ref(), Some(&manifest), status_dict.as_ref());
        if info_dict.is_none() {
            warnings.push("Info.plist is missing; device details come from Manifest.plist".into());
        }
        if let Some(state) = status_dict.as_ref().and_then(plists::snapshot_state)
            && state != "finished"
        {
            warnings.push(format!(
                "Status.plist says the backup snapshot is \"{state}\", not \"finished\""
            ));
        }

        let class_keys = if manifest.is_encrypted {
            let password = password.ok_or(BackupError::PasswordRequired)?;
            let keybag_bytes = manifest.keybag.as_deref().ok_or_else(|| {
                BackupError::Corrupt("encrypted backup has no BackupKeyBag".into())
            })?;
            let keybag = Keybag::parse(keybag_bytes)?;
            Some(keybag.unlock(&password)?)
        } else {
            None
        };

        ensure_outside(&root_canonical, work_dir)?;
        fs::create_dir_all(work_dir).map_err(io_ctx(format!(
            "cannot create work folder {}",
            work_dir.display()
        )))?;
        let unique = format!(
            "{}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default(),
            WORK_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let work_db = work_dir.join(format!("Manifest-{unique}.db"));

        let decrypted_manifest = match (&class_keys, &manifest) {
            (
                Some(keys),
                ManifestPlist {
                    manifest_key: Some(mk),
                    ..
                },
            ) => {
                let outcome = decrypt_manifest_db(keys, mk, &manifest_db_path, &work_db)?;
                source_hashes.push(outcome.0);
                Some(outcome.1)
            }
            _ => {
                if class_keys.is_some() {
                    warnings.push(
                        "encrypted backup without a ManifestKey; Manifest.db read as stored (iOS 10.0/10.1)"
                            .into(),
                    );
                }
                source_hashes.push(copy_hashed(&manifest_db_path, &work_db, "Manifest.db")?);
                None
            }
        };
        let wal = root.join("Manifest.db-wal");
        if decrypted_manifest.is_none() && wal.is_file() {
            let work_wal = work_dir.join(format!("Manifest-{unique}.db-wal"));
            source_hashes.push(copy_hashed(&wal, &work_wal, "Manifest.db-wal")?);
            warnings.push("Manifest.db-wal was present and was copied with Manifest.db".into());
        }
        if let Some(plain) = decrypted_manifest {
            source_hashes.push(plain);
        }

        let conn = Connection::open_with_flags(
            &work_db,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let probe: rusqlite::Result<i64> =
            conn.query_row("SELECT count(*) FROM Files", [], |r| r.get(0));
        if let Err(e) = probe {
            return Err(BackupError::Corrupt(format!(
                "Manifest.db{} has no readable Files table ({e})",
                if manifest.is_encrypted {
                    " (after decryption)"
                } else {
                    ""
                }
            )));
        }

        Ok(Backup {
            root,
            root_canonical,
            encrypted: manifest.is_encrypted,
            info,
            class_keys,
            manifest_db: work_db,
            conn,
            source_hashes,
            warnings,
        })
    }

    /// The backup folder.
    pub fn path(&self) -> &Path {
        &self.root
    }

    /// True for an encrypted backup.
    pub fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// `SourceKind` for the extraction record.
    pub fn source_kind(&self) -> SourceKind {
        SourceKind::IosBackup {
            encrypted: self.encrypted,
        }
    }

    /// Device details from Info.plist (gaps filled from Manifest.plist / Status.plist).
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Hashes of the backup's own files as read: Info.plist, Manifest.plist, Status.plist,
    /// Manifest.db as on disk, and for encrypted backups `Manifest.db (decrypted)`.
    pub fn source_hashes(&self) -> Vec<HashedFile> {
        self.source_hashes.clone()
    }

    /// Things noticed while opening that belong in the extraction record's notes.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The (decrypted) copy of Manifest.db in the work folder.
    pub fn manifest_db_path(&self) -> &Path {
        &self.manifest_db
    }

    /// Number of rows in the `Files` table.
    pub fn entry_count(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM Files", [], |r| r.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Every distinct domain, sorted.
    pub fn domains(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT domain FROM Files WHERE domain IS NOT NULL ORDER BY domain",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Looks up one entry by domain and exact relative path.
    pub fn find(&self, domain: &str, relative_path: &str) -> Result<Option<FileEntry>> {
        let sql =
            format!("SELECT {FILE_COLUMNS} FROM Files WHERE domain = ?1 AND relativePath = ?2");
        let entry = self
            .conn
            .query_row(&sql, params![domain, relative_path], row_to_entry)
            .optional()?;
        Ok(entry)
    }

    /// Every entry of `domain` whose relative path starts with `path_prefix` (a plain,
    /// case-sensitive string prefix; pass `""` for the whole domain), sorted by path.
    pub fn list(&self, domain: &str, path_prefix: &str) -> Result<Vec<FileEntry>> {
        let sql = format!(
            "SELECT {FILE_COLUMNS} FROM Files WHERE domain = ?1 \
             AND substr(relativePath, 1, length(?2)) = ?2 ORDER BY relativePath"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![domain, path_prefix], row_to_entry)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Finds the entry for a path as the phone records it, such as an attachment's
    /// `~/Library/SMS/Attachments/ab/11/<id>/IMG_0001.HEIC` or
    /// `/var/mobile/Library/SMS/Attachments/...`. SMS attachments live in `MediaDomain`;
    /// other `Library/...` paths are tried in `HomeDomain` first.
    pub fn find_device_path(&self, device_path: &str) -> Result<Option<FileEntry>> {
        let rest = ["~/", "/private/var/mobile/", "/var/mobile/"]
            .iter()
            .find_map(|p| device_path.strip_prefix(p))
            .unwrap_or(device_path)
            .trim_start_matches('/');
        let domains: &[&str] = if rest.starts_with("Library/SMS/") {
            &["MediaDomain", "HomeDomain"]
        } else if rest.starts_with("Media/") {
            &["CameraRollDomain", "MediaDomain"]
        } else {
            &["HomeDomain", "MediaDomain"]
        };
        for domain in domains {
            if let Some(entry) = self.find(domain, rest)? {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    /// Copies (plain) or decrypts (encrypted) one file to the file path `dest` and returns
    /// the SHA-256 of the plaintext. Parent folders of `dest` are created. `dest` must not
    /// lie inside the backup folder. See [`Backup::extract_detailed`] for the ciphertext
    /// hash and notes.
    pub fn extract(&self, entry: &FileEntry, dest: &Path) -> Result<HashedFile> {
        Ok(self.extract_detailed(entry, dest)?.plaintext)
    }

    /// Like [`Backup::extract`], also returning the hash of the encrypted bytes as stored
    /// (for encrypted backups) and any note about the file's size.
    pub fn extract_detailed(&self, entry: &FileEntry, dest: &Path) -> Result<ExtractedFile> {
        if entry.kind != FileKind::File {
            return Err(BackupError::NotAFile(entry.logical_path()));
        }
        ensure_outside(&self.root_canonical, dest)?;
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(io_ctx(format!("cannot create {}", parent.display())))?;
        }
        let result = self.extract_inner(entry, dest);
        if result.is_err() {
            let _ = fs::remove_file(dest);
        }
        result
    }

    fn extract_inner(&self, entry: &FileEntry, dest: &Path) -> Result<ExtractedFile> {
        let logical = entry.logical_path();
        let stored = self.stored_path(&entry.file_id)?;

        if let (Some(keys), Some(wrapped)) = (&self.class_keys, &entry.wrapped_key) {
            let class = entry.protection_class.ok_or_else(|| {
                BackupError::Corrupt(format!("{logical} has a file key but no protection class"))
            })?;
            let file_key = keys.unwrap_for_class(class, wrapped)?;
            let stored = stored.ok_or_else(|| BackupError::MissingFile(logical.clone()))?;
            let mut input = BufReader::new(
                File::open(&stored).map_err(io_ctx(format!("cannot read {logical} in backup")))?,
            );
            let mut output = BufWriter::new(
                File::create(dest).map_err(io_ctx(format!("cannot create {}", dest.display())))?,
            );
            let outcome =
                decrypt_cbc_stream(&file_key, &mut input, &mut output, entry.size, &logical)?;
            let stored_name = format!("{}/{}", &entry.file_id[..2], entry.file_id);
            return Ok(ExtractedFile {
                path: dest.to_path_buf(),
                plaintext: HashedFile {
                    logical_path: logical.clone(),
                    sha256: Sha256Hex(outcome.plain_sha256),
                    size_bytes: outcome.plain_len,
                },
                ciphertext: Some(HashedFile {
                    logical_path: format!("{logical} (encrypted, stored as {stored_name})"),
                    sha256: Sha256Hex(outcome.cipher_sha256),
                    size_bytes: outcome.cipher_len,
                }),
                note: outcome.note,
            });
        }

        if self.encrypted
            && let Some(problem) = &entry.metadata_problem
        {
            return Err(BackupError::Corrupt(format!("{logical}: {problem}")));
        }

        let mut note = None;
        let plaintext = match stored {
            Some(stored) => {
                if self.encrypted {
                    note = Some("no per-file key in the manifest; copied as stored".to_string());
                }
                let hashed = copy_hashed(&stored, dest, &logical)?;
                if note.is_none()
                    && let Some(size) = entry.size
                    && size != hashed.size_bytes
                {
                    note = Some(format!(
                        "copied {} bytes; the manifest records {size} bytes",
                        hashed.size_bytes
                    ));
                }
                hashed
            }
            None if entry.size.unwrap_or(0) == 0 => {
                // iOS does not store empty files; write the empty file the manifest describes.
                File::create(dest).map_err(io_ctx(format!("cannot create {}", dest.display())))?;
                note = Some("empty file (no data stored in the backup)".to_string());
                hash_file(dest, logical.clone()).map_err(io_ctx("hashing extracted file"))?
            }
            None => return Err(BackupError::MissingFile(logical)),
        };
        Ok(ExtractedFile {
            path: dest.to_path_buf(),
            plaintext,
            ciphertext: None,
            note,
        })
    }

    /// Where a file's bytes sit in the backup folder: `<first 2 chars>/<fileID>`, or the
    /// older flat `<fileID>` layout. `None` when neither exists.
    fn stored_path(&self, file_id: &str) -> Result<Option<PathBuf>> {
        let valid = file_id.len() == 40 && file_id.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid {
            return Err(BackupError::Corrupt(format!(
                "Manifest.db has an invalid fileID {file_id:?}"
            )));
        }
        let nested = self.root.join(&file_id[..2]).join(file_id);
        if nested.is_file() {
            return Ok(Some(nested));
        }
        let flat = self.root.join(file_id);
        Ok(flat.is_file().then_some(flat))
    }
}

/// `fileID` for a domain and relative path: SHA-1 of `domain-relativePath`, lowercase hex.
pub fn file_id(domain: &str, relative_path: &str) -> String {
    use sha1::Digest as _;
    let mut h = sha1::Sha1::new();
    h.update(domain.as_bytes());
    h.update(b"-");
    h.update(relative_path.as_bytes());
    hex::encode(h.finalize())
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileEntry> {
    let file_id: String = row.get(0)?;
    let domain: Option<String> = row.get(1)?;
    let relative_path: Option<String> = row.get(2)?;
    let flags: Option<i64> = row.get(3)?;
    let blob: Option<Vec<u8>> = row.get(4)?;
    let flags = flags.unwrap_or(0);
    let (meta, problem) = match blob.as_deref() {
        Some(b) => match parse_mbfile(b) {
            Ok(m) => (m, None),
            Err(e) => (MbFile::default(), Some(e)),
        },
        None => (MbFile::default(), Some("no file metadata".to_string())),
    };
    Ok(FileEntry {
        file_id,
        domain: domain.unwrap_or_default(),
        relative_path: relative_path.unwrap_or_default(),
        kind: FileKind::from_flags(flags),
        flags,
        size: meta.size,
        protection_class: meta.protection_class,
        mode: meta.mode,
        last_modified_utc: meta
            .last_modified
            .and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)),
        has_file_key: meta.wrapped_key.is_some(),
        metadata_problem: problem,
        wrapped_key: meta.wrapped_key,
    })
}

/// Decrypts the on-disk Manifest.db into `work_db`; returns (ciphertext hash, plaintext hash).
fn decrypt_manifest_db(
    keys: &ClassKeys,
    manifest_key: &[u8],
    src: &Path,
    work_db: &Path,
) -> Result<(HashedFile, HashedFile)> {
    if manifest_key.len() != 44 {
        return Err(BackupError::Corrupt(format!(
            "ManifestKey is {} bytes, expected 44",
            manifest_key.len()
        )));
    }
    let class = u32::from_le_bytes([
        manifest_key[0],
        manifest_key[1],
        manifest_key[2],
        manifest_key[3],
    ]);
    let key = keys.unwrap_for_class(class, &manifest_key[4..])?;
    let mut input = BufReader::new(File::open(src).map_err(io_ctx("cannot read Manifest.db"))?);
    let mut output = BufWriter::new(
        File::create(work_db).map_err(io_ctx(format!("cannot create {}", work_db.display())))?,
    );
    let outcome = decrypt_cbc_stream(&key, &mut input, &mut output, None, "Manifest.db")?;
    Ok((
        HashedFile {
            logical_path: "Manifest.db".into(),
            sha256: Sha256Hex(outcome.cipher_sha256),
            size_bytes: outcome.cipher_len,
        },
        HashedFile {
            logical_path: "Manifest.db (decrypted)".into(),
            sha256: Sha256Hex(outcome.plain_sha256),
            size_bytes: outcome.plain_len,
        },
    ))
}

/// Streams `src` to `dest`, hashing as it goes; the hash is labelled `logical`.
fn copy_hashed(src: &Path, dest: &Path, logical: &str) -> Result<HashedFile> {
    let mut input =
        BufReader::new(File::open(src).map_err(io_ctx(format!("cannot read {logical}")))?);
    let mut output = BufWriter::new(
        File::create(dest).map_err(io_ctx(format!("cannot create {}", dest.display())))?,
    );
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = input
            .read(&mut buf)
            .map_err(io_ctx(format!("cannot read {logical}")))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output
            .write_all(&buf[..n])
            .map_err(io_ctx(format!("cannot write {}", dest.display())))?;
        total += n as u64;
    }
    output
        .flush()
        .map_err(io_ctx(format!("cannot write {}", dest.display())))?;
    Ok(HashedFile {
        logical_path: logical.to_string(),
        sha256: Sha256Hex(hex::encode(hasher.finalize())),
        size_bytes: total,
    })
}

/// Refuses `target` paths that contain `..` or resolve inside the backup folder.
fn ensure_outside(root_canonical: &Path, target: &Path) -> Result<()> {
    if target
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(BackupError::WouldWriteToSource(target.to_path_buf()));
    }
    let absolute = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(io_ctx("cannot read the current folder"))?
            .join(target)
    };
    let existing = absolute
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(Path::new("/"));
    let canonical = fs::canonicalize(existing)
        .map_err(io_ctx(format!("cannot resolve {}", existing.display())))?;
    if canonical.starts_with(root_canonical) {
        return Err(BackupError::WouldWriteToSource(target.to_path_buf()));
    }
    Ok(())
}
