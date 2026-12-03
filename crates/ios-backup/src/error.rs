//! Errors. Messages never contain the password or any key material.

use std::path::PathBuf;

/// Everything that can go wrong reading a backup.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    /// The backup is encrypted and no password was given.
    #[error("this backup is encrypted; its backup password is needed")]
    PasswordRequired,
    /// The password did not unlock the backup keybag.
    #[error("the backup password is not correct")]
    WrongPassword,
    /// A backup format this crate does not read (for example the pre-iOS 10 `Manifest.mbdb`).
    #[error("unsupported backup: {0}")]
    UnsupportedBackup(String),
    /// The backup is damaged or does not follow Apple's format.
    #[error("the backup looks damaged: {0}")]
    Corrupt(String),
    /// The entry is a folder or symlink, not a file.
    #[error("not a regular file: {0}")]
    NotAFile(String),
    /// The manifest lists the file but its bytes are not in the backup folder.
    #[error("the backup lists this file but its data is missing: {0}")]
    MissingFile(String),
    /// A destination path lies inside the backup folder, which is never written to.
    #[error("refusing to write inside the backup folder: {}", .0.display())]
    WouldWriteToSource(PathBuf),
    /// A file system error, with what was being done.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// A property list could not be read.
    #[error("could not read {}: {source}", path.display())]
    Plist {
        path: PathBuf,
        #[source]
        source: plist::Error,
    },
    /// Manifest.db could not be queried.
    #[error("Manifest.db: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Result type for this crate.
pub type Result<T, E = BackupError> = std::result::Result<T, E>;

/// Wraps an `io::Error` with a short description of what was being done.
pub(crate) fn io_ctx(context: impl Into<String>) -> impl FnOnce(std::io::Error) -> BackupError {
    let context = context.into();
    move |source| BackupError::Io { context, source }
}
