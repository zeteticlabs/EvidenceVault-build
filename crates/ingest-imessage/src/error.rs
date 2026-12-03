//! Error type for this crate.

use std::path::PathBuf;

/// Everything that can stop an ingest or a thread listing.
///
/// Problems with single rows or single attachments do not stop an ingest; they are written to
/// the extraction record's `notes` instead.
#[derive(Debug, thiserror::Error)]
pub enum IngestError {
    /// A file or folder could not be read, copied or created.
    #[error("cannot access {path}: {source}")]
    Io {
        /// The path that failed.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The messages database could not be opened or queried.
    #[error("messages database {path}: {message}")]
    Database {
        /// The database the user pointed at (not the private copy).
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// The address book could not be opened or has an unknown layout.
    #[error("address book {path}: {message}")]
    AddressBook {
        /// The address book the user pointed at.
        path: PathBuf,
        /// What went wrong.
        message: String,
    },
    /// A chat GUID asked for in [`IngestOptions`](crate::IngestOptions) is not in the database.
    #[error("no chat with GUID {0} in this database")]
    UnknownChat(String),
}

impl IngestError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        IngestError::Io {
            path: path.into(),
            source,
        }
    }

    pub(crate) fn db(path: impl Into<PathBuf>, message: impl std::fmt::Display) -> Self {
        IngestError::Database {
            path: path.into(),
            message: message.to_string(),
        }
    }

    pub(crate) fn address_book(path: impl Into<PathBuf>, message: impl std::fmt::Display) -> Self {
        IngestError::AddressBook {
            path: path.into(),
            message: message.to_string(),
        }
    }
}

/// Result alias used across this crate.
pub type Result<T, E = IngestError> = std::result::Result<T, E>;
