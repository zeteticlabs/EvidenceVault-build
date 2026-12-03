//! The shared data model. Every ingest crate produces these types, the vault stores them,
//! and the export engine renders them. All timestamps are UTC; local time is applied only
//! when rendering, with an explicit IANA time zone.
//!
//! This file is the contract between crates: change it only with care, and keep every
//! field that carries forensic meaning (raw handles, GUIDs, source row ids, hashes).

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Lowercase hex SHA-256 digest (64 chars).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sha256Hex(pub String);

impl std::fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A file that was hashed: what it is called in its source, its digest and size.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HashedFile {
    /// Where the file lives in its source, e.g. `HomeDomain/Library/SMS/sms.db`
    /// or an absolute path on this computer.
    pub logical_path: String,
    pub sha256: Sha256Hex,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Service {
    IMessage,
    Sms,
    Rcs,
    /// WhatsApp (from an iPhone backup's `ChatStorage.sqlite` or a WhatsApp chat export file).
    WhatsApp,
    Other(String),
}

/// A sender or participant as stored on the device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handle {
    /// Stable key inside one extraction: the device's handle id exactly as stored
    /// (`+15551234567`, `name@icloud.com`). Messages and chats refer to handles by this key.
    pub key: String,
    /// The raw id exactly as stored on the device (same as `key` today; kept separate so a
    /// future normalization of `key` never loses the original).
    pub raw: String,
    /// Contact name resolved from the device address book, if any.
    pub display_name: Option<String>,
    pub service: Option<Service>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    /// `chat.guid` from sms.db / chat.db.
    pub guid: String,
    /// Group name set by participants, if any.
    pub display_name: Option<String>,
    /// `Handle::key` of every participant other than the device owner.
    pub participants: Vec<String>,
    pub is_group: bool,
    pub service: Service,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TapbackKind {
    Love,
    Like,
    Dislike,
    Laugh,
    Emphasize,
    Question,
    Emoji(String),
    Sticker,
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tapback {
    /// `Handle::key` of who reacted; `None` means the device owner.
    pub from: Option<String>,
    pub kind: TapbackKind,
    /// True when this row records the reaction being taken back.
    pub removed: bool,
    pub at_utc: DateTime<Utc>,
}

/// One earlier version of an edited message, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditVersion {
    pub text: Option<String>,
    pub at_utc: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `message.guid`.
    pub guid: String,
    /// `message.ROWID` in the source database: a forensic pointer back to the raw row.
    pub source_rowid: i64,
    pub chat_guid: Option<String>,
    /// `Handle::key` of the sender; `None` when `is_from_me`.
    pub sender: Option<String>,
    pub is_from_me: bool,
    pub service: Service,
    pub sent_utc: DateTime<Utc>,
    pub delivered_utc: Option<DateTime<Utc>>,
    pub read_utc: Option<DateTime<Utc>>,
    /// When the message was last edited, if ever.
    pub edited_utc: Option<DateTime<Utc>>,
    /// The text as it reads now (decoded from `text` or `attributedBody`).
    pub text: Option<String>,
    pub subject: Option<String>,
    /// Earlier versions when the message was edited (iOS 16+); empty if never edited.
    pub edit_history: Vec<EditVersion>,
    /// True when the sender unsent (retracted) the whole message.
    pub unsent: bool,
    /// Number of message parts that were unsent when only some were.
    pub unsent_parts: u32,
    /// When the message was unsent, if the source records it (sms.db keeps it in
    /// `date_edited` on fully unsent rows).
    #[serde(default)]
    pub unsent_utc: Option<DateTime<Utc>>,
    /// True when the owner deleted the message but it is still recoverable from
    /// "Recently Deleted" (`chat_recoverable_message_join`).
    #[serde(default)]
    pub recently_deleted: bool,
    /// When it was moved to Recently Deleted, if recorded.
    #[serde(default)]
    pub deleted_utc: Option<DateTime<Utc>>,
    /// GUID of the message this one replies to inline (thread originator), if any.
    pub reply_to_guid: Option<String>,
    pub tapbacks: Vec<Tapback>,
    /// `Attachment::guid` of every attachment, in order.
    pub attachment_guids: Vec<String>,
}

/// A converted copy of an attachment that a PDF can show (JPEG or PNG).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rendition {
    pub path: PathBuf,
    pub mime_type: String,
    pub sha256: Sha256Hex,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// `attachment.guid`.
    pub guid: String,
    pub message_guid: String,
    /// Path as recorded on the device, e.g. `~/Library/SMS/Attachments/ab/11/<id>/IMG_0001.HEIC`.
    pub device_path: Option<String>,
    pub transfer_name: Option<String>,
    pub mime_type: Option<String>,
    pub uti: Option<String>,
    pub size_bytes: Option<u64>,
    /// SHA-256 of the original bytes, when they were found and extracted.
    pub sha256: Option<Sha256Hex>,
    /// Where the extracted original bytes sit on this computer (a work folder), if found.
    pub local_path: Option<PathBuf>,
    /// JPEG/PNG copy for rendering, if the original is an image that needed converting.
    pub rendition: Option<Rendition>,
    /// True when the database names the attachment but its file is not in the source.
    pub missing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    /// A Finder / Apple Devices / iTunes backup folder.
    IosBackup { encrypted: bool },
    /// `~/Library/Messages/chat.db` on a Mac.
    MacMessagesDb,
    /// A loose sms.db / chat.db file the user pointed at.
    RawMessagesDb,
    /// Documents the user added by hand (drag and drop or a file picker).
    ImportedFiles,
    /// A chat file made by WhatsApp's own "Export chat" (`.txt`, or `.zip` with media). The text
    /// was written by WhatsApp but can be edited after export, so it is weaker evidence than a
    /// phone backup.
    WhatsAppChatExport,
    /// Recording files the user picked (audio files or folders on this computer).
    RecordingFiles,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_name: Option<String>,
    /// e.g. `iPhone16,2`.
    pub product_type: Option<String>,
    /// e.g. `18.1`.
    pub ios_version: Option<String>,
    pub build_version: Option<String>,
    pub serial_number: Option<String>,
    pub udid: Option<String>,
    pub phone_number: Option<String>,
    pub last_backup_utc: Option<DateTime<Utc>>,
}

/// Chain-of-custody record for one extraction run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionRecord {
    /// Random UUID for this run.
    pub id: String,
    pub tool_name: String,
    pub tool_version: String,
    pub extracted_at_utc: DateTime<Utc>,
    pub source_kind: SourceKind,
    /// The backup folder or database path the user chose.
    pub source_path: String,
    pub device: Option<DeviceInfo>,
    /// Hashes of the raw source files as read (Manifest.db, Manifest.plist, Info.plist,
    /// sms.db, AddressBook.sqlitedb, ...). For encrypted backups, both the on-disk
    /// ciphertext and the decrypted plaintext are listed, each with its own logical path.
    pub source_files: Vec<HashedFile>,
    /// Operating system and host details, e.g. `macOS 27.2 arm64`.
    pub host: Option<String>,
    /// What the user selected (contacts, chats, date range), in words.
    pub selection: Option<String>,
    /// Warnings worth keeping with the record (missing attachments, skipped rows, ...).
    pub notes: Vec<String>,
}

/// Everything one message extraction produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageExtraction {
    pub record: ExtractionRecord,
    pub handles: Vec<Handle>,
    pub chats: Vec<Chat>,
    /// Sorted by `sent_utc`, then `source_rowid`.
    pub messages: Vec<Message>,
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DocumentKind {
    Pdf,
    /// One email from an `.eml` file or one message inside an `.mbox`.
    Email,
    /// A photo or screenshot (JPEG, PNG, HEIC, ...).
    Image,
    Text,
    Markdown,
    Csv,
    Docx,
    Other(String),
}

/// How a document's searchable text was obtained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextMethod {
    /// Text that was already in the file (PDF text layer, email body, DOCX, plain text).
    Embedded,
    /// Text recognized from pixels, with the engine named (e.g. `Apple Vision`).
    Ocr { engine: String },
    /// No text could be obtained.
    None,
}

/// Where a document's date came from, strongest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DateSource {
    EmailHeader,
    PdfMetadata,
    /// Photo metadata (EXIF `DateTimeOriginal`).
    Exif,
    /// The first clear date found in the text.
    DetectedInText,
    /// The file's modified time on this computer (weakest).
    FileModified,
    /// Set by the user in the app.
    UserSet,
}

/// A date found inside a document's text, with the words around it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedDate {
    /// Calendar date as written (no time zone).
    pub date: chrono::NaiveDate,
    /// Up to ~80 characters of surrounding text.
    pub snippet: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailMeta {
    pub from: Option<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: Option<String>,
    pub message_id: Option<String>,
    /// Attachment file names listed in the email (their bytes are not split out in Phase 2).
    pub attachment_names: Vec<String>,
}

/// A document the user added: PDF, email, image, text, CSV or DOCX.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    /// Random UUID.
    pub id: String,
    /// SHA-256 of the original file bytes (for an mbox message: of that message's raw bytes).
    pub sha256: Sha256Hex,
    pub size_bytes: u64,
    /// File name as the user had it.
    pub original_name: String,
    /// Full path it was imported from (for an mbox message: `path#index`).
    pub original_path: String,
    pub kind: DocumentKind,
    pub mime_type: Option<String>,
    /// Email subject, PDF title, or the file name without extension.
    pub title: String,
    /// Searchable text (may be long).
    pub text: Option<String>,
    pub text_method: TextMethod,
    /// The date the document speaks for, if one could be found.
    pub document_date_utc: Option<DateTime<Utc>>,
    pub date_source: Option<DateSource>,
    pub detected_dates: Vec<DetectedDate>,
    pub email: Option<EmailMeta>,
    pub page_count: Option<u32>,
    /// Where the original bytes sit on this computer for the vault to store (a work folder
    /// or the original file, which is only ever read).
    pub local_path: Option<PathBuf>,
    /// Warnings (OCR failed, encrypted PDF, unknown date, ...).
    pub notes: Vec<String>,
}

/// Everything one document import produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentImport {
    pub record: ExtractionRecord,
    pub documents: Vec<Document>,
}
