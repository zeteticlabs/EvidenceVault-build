//! Reads iPhone backups made by Finder, Apple Devices or iTunes, plain or encrypted,
//! without ever writing to the backup folder.
//!
//! ```no_run
//! # fn main() -> ios_backup::Result<()> {
//! use std::path::Path;
//! use ios_backup::{Backup, discover, default_backup_root, well_known};
//! use secrecy::SecretString;
//!
//! let root = default_backup_root().expect("no backup folder on this computer");
//! for summary in discover(&root)? {
//!     println!("{} {:?}", summary.path.display(), summary.device.device_name);
//! }
//! let work = Path::new("/tmp/evidence-work");
//! let backup = Backup::open(&root.join("00008110-..."), Some(SecretString::from("...")), work)?;
//! if let Some(entry) = backup.find(well_known::SMS_DB.0, well_known::SMS_DB.1)? {
//!     let hashed = backup.extract(&entry, &work.join("sms.db"))?;
//!     println!("sms.db sha256 {}", hashed.sha256);
//! }
//! # Ok(()) }
//! ```
//!
//! Encrypted backups: the keybag in Manifest.plist is unlocked with the password
//! (PBKDF2-HMAC-SHA256 with DPSL/DPIC, then PBKDF2-HMAC-SHA1 with SALT/ITER, honouring the
//! counts the keybag records), class keys are unwrapped with RFC 3394 AES key wrap, the
//! `ManifestKey` decrypts Manifest.db (AES-256-CBC, zero IV) into the caller's work folder,
//! and each file is decrypted with its own key from the `file` column's MBFile archive.

mod backup;
mod crypto;
mod error;
mod keybag;
mod mbfile;
mod plists;
#[cfg(feature = "testkit")]
pub mod testkit;

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use vault_core::model::DeviceInfo;

pub use backup::{Backup, ExtractedFile, FileEntry, FileKind, file_id};
pub use error::{BackupError, Result};
pub use secrecy::SecretString;

/// Domain and relative path of files the evidence tools read.
pub mod well_known {
    /// Messages database.
    pub const SMS_DB: (&str, &str) = ("HomeDomain", "Library/SMS/sms.db");
    /// Contacts database.
    pub const ADDRESS_BOOK: (&str, &str) =
        ("HomeDomain", "Library/AddressBook/AddressBook.sqlitedb");
    /// Contact pictures database.
    pub const ADDRESS_BOOK_IMAGES: (&str, &str) = (
        "HomeDomain",
        "Library/AddressBook/AddressBookImages.sqlitedb",
    );
    /// Domain of message attachments.
    pub const SMS_ATTACHMENTS_DOMAIN: &str = "MediaDomain";
    /// Relative-path prefix of message attachments.
    pub const SMS_ATTACHMENTS_PREFIX: &str = "Library/SMS/Attachments/";
}

/// One backup found by [`discover`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupSummary {
    /// The backup folder (pass this to [`Backup::open`]).
    pub path: PathBuf,
    /// Device details from Info.plist (gaps filled from Manifest.plist).
    pub device: DeviceInfo,
    /// `IsEncrypted` from Manifest.plist.
    pub encrypted: bool,
    /// When the backup was made.
    pub last_backup_utc: Option<DateTime<Utc>>,
    /// Status.plist `SnapshotState` (`finished` for a complete backup).
    pub snapshot_state: Option<String>,
    /// Set when some of the folder's plists could not be read, or Manifest.db is missing.
    pub problem: Option<String>,
}

/// Every folder where Apple software keeps backups on this computer, existing or not.
pub fn candidate_backup_roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            out.push(PathBuf::from(home).join("Library/Application Support/MobileSync/Backup"));
        }
    } else if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            out.push(PathBuf::from(appdata).join(r"Apple Computer\MobileSync\Backup"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            // Microsoft Store iTunes and the Apple Devices app.
            out.push(PathBuf::from(profile).join(r"Apple\MobileSync\Backup"));
        }
    }
    out
}

/// The first existing backup folder for this computer (macOS
/// `~/Library/Application Support/MobileSync/Backup`; Windows
/// `%APPDATA%\Apple Computer\MobileSync\Backup` or `%USERPROFILE%\Apple\MobileSync\Backup`).
pub fn default_backup_root() -> Option<PathBuf> {
    candidate_backup_roots().into_iter().find(|p| p.is_dir())
}

/// Lists the backups in `root` (one sub-folder per backup), newest first. Folders without
/// `Manifest.plist` or `Info.plist` are skipped; unreadable ones are listed with `problem`
/// set. Reads only the three small plists of each folder.
pub fn discover(root: &Path) -> Result<Vec<BackupSummary>> {
    let entries = std::fs::read_dir(root).map_err(error::io_ctx(format!(
        "cannot list backups in {}",
        root.display()
    )))?;
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(error::io_ctx(format!("cannot list {}", root.display())))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Some(summary) = summarize(&path) {
            out.push(summary);
        }
    }
    out.sort_by(|a, b| {
        b.last_backup_utc
            .cmp(&a.last_backup_utc)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(out)
}

/// Summarizes one backup folder; `None` if it does not look like a backup at all.
pub fn summarize(path: &Path) -> Option<BackupSummary> {
    let info_path = path.join("Info.plist");
    let manifest_path = path.join("Manifest.plist");
    if !info_path.is_file() && !manifest_path.is_file() {
        return None;
    }
    let mut problems = Vec::new();
    let mut load = |p: &Path| -> Option<plist::Dictionary> {
        if !p.is_file() {
            problems.push(format!("{} is missing", file_name(p)));
            return None;
        }
        match plists::read_plist_dict(p) {
            Ok(d) => Some(d),
            Err(e) => {
                problems.push(e.to_string());
                None
            }
        }
    };
    let info = load(&info_path);
    let manifest = load(&manifest_path).map(|d| plists::parse_manifest(&d));
    let status_path = path.join("Status.plist");
    let status = if status_path.is_file() {
        load(&status_path)
    } else {
        None
    };
    if !path.join("Manifest.db").is_file() {
        problems.push(if path.join("Manifest.mbdb").is_file() {
            "uses the iOS 9 and older Manifest.mbdb format, which is not supported".into()
        } else {
            "Manifest.db is missing".into()
        });
    }
    let device = plists::device_info(info.as_ref(), manifest.as_ref(), status.as_ref());
    Some(BackupSummary {
        path: path.to_path_buf(),
        last_backup_utc: device.last_backup_utc,
        encrypted: manifest.as_ref().is_some_and(|m| m.is_encrypted),
        snapshot_state: status.as_ref().and_then(plists::snapshot_state),
        problem: (!problems.is_empty()).then(|| problems.join("; ")),
        device,
    })
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}
