//! Reads WhatsApp chats into the shared evidence model in `vault-core`.
//!
//! Two sources:
//! - **iPhone backup** (strong evidence, same chain of custody as iMessage): WhatsApp's
//!   `ChatStorage.sqlite` and media in the app group domain
//!   `AppDomainGroup-group.net.whatsapp.WhatsApp.shared` (Business: `...WhatsAppSMB.shared`).
//!   [`extract_from_backup`] copies them (decrypted) out of a backup opened with `ios-backup`;
//!   [`list_threads`] and [`ingest`] then mirror `ingest-imessage`.
//! - **WhatsApp's "Export chat" file** (`.txt` or `.zip` with media; iPhone or Android layout):
//!   [`preview_chat_export`] lists the names so the user can say which one is hers, and
//!   [`ingest_chat_export`] imports it. These are weaker evidence (the text can be edited after
//!   export): the record's `source_kind` is `SourceKind::WhatsAppChatExport` and its notes say so.
//!
//! Sources are never written to: databases are copied into the work folder before SQLite opens
//! them, and chat exports are only read.

mod backup;
mod common;
mod error;
mod export;
mod ingest;
mod store;

#[cfg(feature = "testkit")]
pub mod testkit;

#[cfg(test)]
mod tests;

pub use backup::{
    BackupMedia, BackupWhatsApp, CHAT_STORAGE_PATH, MEDIA_PREFIX, WhatsAppApp, apps_in_backup,
    extract_from_backup,
};
pub use error::{Result, WhatsAppError};
pub use export::{
    CHAT_EXPORT_WARNING, ChatExportOptions, ChatExportPreview, DateOrder, EXPORT_HANDLE_PREFIX,
    ExportLayout, ExportName, ingest_chat_export, preview_chat_export,
};
pub use ingest::{
    CHAT_GUID_PREFIX, SYSTEM_SENDER_KEY, UNKNOWN_SENDER_KEY, ingest, jid_phone, list_threads,
};
// The shapes shared with `ingest-imessage`, re-exported so callers need only this crate.
pub use ingest_imessage::{
    AttachmentSource, FetchResult, FsAttachmentSource, IngestOptions, ThreadSummary,
};
