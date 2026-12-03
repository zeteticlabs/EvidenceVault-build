//! Getting WhatsApp's database, the phone's contacts and media out of an iPhone backup
//! (plain or encrypted) through `ios-backup`.

use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};

use ingest_imessage::{AttachmentSource, FetchResult};
use ios_backup::{Backup, FileEntry, well_known};
use vault_core::ExtractionRecord;

use crate::common::base_name;
use crate::error::Result;

/// Which WhatsApp app a backup holds data for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum WhatsAppApp {
    /// WhatsApp Messenger.
    WhatsApp,
    /// WhatsApp Business.
    Business,
}

impl WhatsAppApp {
    /// Both apps, Messenger first.
    pub const ALL: [WhatsAppApp; 2] = [WhatsAppApp::WhatsApp, WhatsAppApp::Business];

    /// The backup domain of the app's shared group folder.
    pub fn domain(self) -> &'static str {
        match self {
            WhatsAppApp::WhatsApp => "AppDomainGroup-group.net.whatsapp.WhatsApp.shared",
            WhatsAppApp::Business => "AppDomainGroup-group.net.whatsapp.WhatsAppSMB.shared",
        }
    }

    /// `WhatsApp` or `WhatsApp Business`.
    pub fn label(self) -> &'static str {
        match self {
            WhatsAppApp::WhatsApp => "WhatsApp",
            WhatsAppApp::Business => "WhatsApp Business",
        }
    }
}

/// Relative path of the message database inside the app's domain.
pub const CHAT_STORAGE_PATH: &str = "ChatStorage.sqlite";

/// Relative-path prefix of media inside the app's domain (`ZMEDIALOCALPATH` is relative to it).
pub const MEDIA_PREFIX: &str = "Message/";

/// The WhatsApp apps whose database is in `backup`, Messenger first.
pub fn apps_in_backup(backup: &Backup) -> Result<Vec<WhatsAppApp>> {
    let mut out = Vec::new();
    for app in WhatsAppApp::ALL {
        if backup.find(app.domain(), CHAT_STORAGE_PATH)?.is_some() {
            out.push(app);
        }
    }
    Ok(out)
}

/// WhatsApp's files copied out of a backup, ready for [`list_threads`](crate::list_threads)
/// and [`ingest`](crate::ingest).
pub struct BackupWhatsApp<'a> {
    /// Which app these files belong to.
    pub app: WhatsAppApp,
    /// The decrypted `ChatStorage.sqlite` in the work folder (its `-wal` next to it, if any).
    pub chat_storage: PathBuf,
    /// The phone's `AddressBook.sqlitedb` in the work folder, if the backup has one.
    pub address_book: Option<PathBuf>,
    /// Reads media from the backup on demand.
    pub media: BackupMedia<'a>,
}

/// Copies `ChatStorage.sqlite` (and its `-wal`, `-shm` when present) and the phone's address
/// book out of `backup` into `work_dir/whatsapp-source/`, decrypting when needed.
///
/// Every hash (plaintext, and for encrypted backups the stored ciphertext) is added to
/// `record.source_files` under its backup path, e.g.
/// `AppDomainGroup-group.net.whatsapp.WhatsApp.shared/ChatStorage.sqlite`. Returns `None` when
/// the backup has no database for `app`.
pub fn extract_from_backup<'a>(
    backup: &'a Backup,
    app: WhatsAppApp,
    work_dir: &Path,
    record: &mut ExtractionRecord,
) -> Result<Option<BackupWhatsApp<'a>>> {
    let dest = work_dir.join("whatsapp-source");
    let Some(chat_storage) = extract_db(backup, app.domain(), CHAT_STORAGE_PATH, &dest, record)?
    else {
        return Ok(None);
    };
    let (book_domain, book_path) = well_known::ADDRESS_BOOK;
    let address_book = extract_db(backup, book_domain, book_path, &dest, record)?;
    if address_book.is_none() {
        record.notes.push(
            "The backup has no contacts database; WhatsApp people are shown by the name they \
             set in WhatsApp or by number."
                .into(),
        );
    }
    Ok(Some(BackupWhatsApp {
        app,
        chat_storage,
        address_book,
        media: BackupMedia {
            backup,
            domain: app.domain(),
            notes: RefCell::new(Vec::new()),
        },
    }))
}

/// Extracts one SQLite file and its sidecars, recording every hash.
fn extract_db(
    backup: &Backup,
    domain: &str,
    relative: &str,
    dest_dir: &Path,
    record: &mut ExtractionRecord,
) -> Result<Option<PathBuf>> {
    let Some(entry) = backup.find(domain, relative)? else {
        return Ok(None);
    };
    let name = base_name(relative).unwrap_or("database.sqlite").to_string();
    let db_path = dest_dir.join(&name);
    let mut extract = |entry: &FileEntry, dest: &Path| -> Result<()> {
        let ex = backup.extract_detailed(entry, dest)?;
        record.source_files.push(ex.plaintext);
        record.source_files.extend(ex.ciphertext);
        if let Some(note) = ex.note {
            record
                .notes
                .push(format!("{}: {note}", entry.logical_path()));
        }
        Ok(())
    };
    extract(&entry, &db_path)?;
    for suffix in ["-wal", "-shm"] {
        if let Some(side) = backup.find(domain, &format!("{relative}{suffix}"))? {
            extract(&side, &dest_dir.join(format!("{name}{suffix}")))?;
        }
    }
    Ok(Some(db_path))
}

/// Media files read from the backup (decrypted when needed) as [`ingest`](crate::ingest)
/// asks for them.
pub struct BackupMedia<'a> {
    backup: &'a Backup,
    domain: &'static str,
    notes: RefCell<Vec<String>>,
}

impl<'a> BackupMedia<'a> {
    /// Reads `app`'s media from `backup` (for callers that keep the database paths from
    /// [`extract_from_backup`] but need the media reader again later).
    pub fn new(backup: &'a Backup, app: WhatsAppApp) -> Self {
        BackupMedia {
            backup,
            domain: app.domain(),
            notes: RefCell::new(Vec::new()),
        }
    }

    /// Remarks collected while reading media (size disagreements and the like); add them to
    /// the record after the ingest.
    pub fn take_notes(&self) -> Vec<String> {
        self.notes.take()
    }

    /// Backup-relative paths a stored `ZMEDIALOCALPATH` may live at, most likely first.
    fn candidates(device_path: &str) -> Vec<String> {
        let path = device_path.trim().trim_start_matches('/');
        if let Some((_, rest)) = path.split_once("/Message/") {
            return vec![format!("{MEDIA_PREFIX}{rest}")];
        }
        let mut out = Vec::new();
        if path.starts_with(MEDIA_PREFIX) {
            out.push(path.to_string());
        } else {
            out.push(format!("{MEDIA_PREFIX}{path}"));
            out.push(path.to_string());
        }
        out.dedup();
        out
    }
}

impl AttachmentSource for BackupMedia<'_> {
    fn fetch(&self, device_path: &str, dest_dir: &Path) -> FetchResult {
        if Path::new(device_path)
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(format!("refusing media path with '..': {device_path}").into());
        }
        for relative in Self::candidates(device_path) {
            let Some(entry) = self.backup.find(self.domain, &relative)? else {
                continue;
            };
            let name = base_name(&entry.relative_path).unwrap_or("media");
            let ex = self.backup.extract_detailed(&entry, &dest_dir.join(name))?;
            if let Some(note) = ex.note {
                self.notes
                    .borrow_mut()
                    .push(format!("{}: {note}", entry.logical_path()));
            }
            return Ok(Some((ex.path, ex.plaintext)));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn media_candidates() {
        assert_eq!(
            BackupMedia::candidates("Media/1@s.whatsapp.net/a/b/x.jpg"),
            vec![
                "Message/Media/1@s.whatsapp.net/a/b/x.jpg",
                "Media/1@s.whatsapp.net/a/b/x.jpg"
            ]
        );
        assert_eq!(
            BackupMedia::candidates("/var/mobile/Containers/Shared/AppGroup/X/Message/Media/x.jpg"),
            vec!["Message/Media/x.jpg"]
        );
    }
}
