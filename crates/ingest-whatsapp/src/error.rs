//! Error type for this crate.

use std::path::PathBuf;

/// Everything that can stop a WhatsApp listing or import.
///
/// Problems with single rows or single media files do not stop an import; they are written to
/// the extraction record's `notes` instead.
#[derive(Debug, thiserror::Error)]
pub enum WhatsAppError {
    /// A file or folder could not be read, copied or created.
    #[error("cannot access {path}: {source}")]
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The WhatsApp database could not be opened or queried, or is not a WhatsApp database.
    #[error("WhatsApp database {path}: {message}")]
    Database {
        /// The database the caller pointed at (not the private copy).
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// The address book could not be read.
    #[error(transparent)]
    AddressBook(#[from] ingest_imessage::IngestError),
    /// The iPhone backup could not be read.
    #[error(transparent)]
    Backup(#[from] ios_backup::BackupError),
    /// A WhatsApp chat export file could not be read.
    #[error("WhatsApp chat export {path}: {message}")]
    Export {
        /// The file the caller pointed at.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// The name given as the device owner's does not appear in the chat export.
    #[error("the name \"{owner}\" does not appear in this chat; names found: {found}")]
    UnknownOwner {
        /// The name the caller passed.
        owner: String,
        /// The names that do appear, comma separated.
        found: String,
    },
    /// A chat GUID asked for is not in the source.
    #[error("no chat with GUID {0} in this source")]
    UnknownChat(String),
}

impl WhatsAppError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        WhatsAppError::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn db(path: impl Into<PathBuf>, message: impl std::fmt::Display) -> Self {
        WhatsAppError::Database {
            path: path.into(),
            message: message.to_string(),
        }
    }

    pub(crate) fn export(path: impl Into<PathBuf>, message: impl std::fmt::Display) -> Self {
        WhatsAppError::Export {
            path: path.into(),
            message: message.to_string(),
        }
    }
}

/// Result alias used across this crate.
pub type Result<T, E = WhatsAppError> = std::result::Result<T, E>;
