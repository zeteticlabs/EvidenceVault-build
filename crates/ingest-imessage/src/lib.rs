//! Reads an iMessage / SMS database (`sms.db` from an iPhone backup, or `chat.db` from a Mac)
//! into the shared evidence model in `vault-core`.
//!
//! Parsing of message rows, `attributedBody` (typedstream), tapbacks, edit history and unsent
//! markers is done by the `imessage-database` crate; this crate maps its output onto
//! [`vault_core::MessageExtraction`], resolves contact names from an address book, and copies
//! attachments into a work folder through an [`AttachmentSource`].
//!
//! Sources are never written to: every database (messages and address book) is copied into a
//! private scratch folder first, and SQLite only ever opens the copy, so no `-wal` / `-shm` file
//! can appear next to the original.
//!
//! The two entry points are [`list_threads`] (for a contact / thread picker) and [`ingest`].

mod catalog;
mod contacts;
mod convert;
mod error;
#[cfg(windows)]
mod heic_windows;
mod ingest;
mod snapshot;
mod source;
mod threads;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

#[cfg(test)]
mod tests;

pub use contacts::{ContactBook, handle_matches};
pub use error::{IngestError, Result};
pub use ingest::{IngestOptions, UNKNOWN_SENDER_KEY_PREFIX, ingest};
pub use source::{AttachmentSource, FetchResult, FsAttachmentSource};
pub use threads::{ThreadSummary, list_threads, list_threads_in};
