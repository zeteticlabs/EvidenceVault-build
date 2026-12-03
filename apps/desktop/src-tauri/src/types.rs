//! Every type that crosses the IPC boundary and is owned by the desktop app. The shapes match
//! `apps/desktop/ui/src/ipc-types.ts` field for field (serde snake_case fields, default
//! externally tagged enums, `Look` lowercase). Some are the UI's view of a `vault-core` type
//! (`UiTimelineQuery`, `UiCaseOverview`, ...) and are mapped in [`crate::review`].

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use vault_core::{
    Chat, DeviceInfo, Document, DocumentKind, ExtractionRecord, Handle, ImportSummary, Message,
    Sha256Hex, SourceKind,
};

use crate::error::ApiError;

// ------------------------------------------------------------------ settings and state

/// Which of the four looks the window uses. New installs start on Sky; a saved look (older
/// files say `docket`, `chambers` or `plain`) is read back unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Dark slate sidebar, white pages, sky-blue selection.
    #[default]
    Sky,
    /// Ivory paper, ink-green accent, serif headings.
    Docket,
    /// Charcoal, oxblood accent.
    Chambers,
    /// Neutral grey, system sans.
    Plain,
}

/// The person's settings (stored in the app config folder; no secrets).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Minutes of no activity before the case locks; 0 = never.
    pub auto_lock_minutes: u32,
    /// Neutral window title ("Notes") and generic labels.
    pub discreet_mode: bool,
    /// Which look the window uses.
    pub look: Look,
    /// IANA zone for times shown and typed, e.g. `America/Chicago`.
    pub default_timezone: String,
    /// ±N context messages for exhibits and the side panel.
    pub context_messages: u32,
    /// Start of "late night" for Patterns (hour 0-23, case time zone).
    pub late_night_start_hour: u8,
    /// End of "late night" for Patterns (hour 0-23; wraps midnight when before the start).
    pub late_night_end_hour: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_lock_minutes: 5,
            discreet_mode: false,
            look: Look::Sky,
            default_timezone: crate::util::system_timezone(),
            context_messages: 10,
            late_night_start_hour: 23,
            late_night_end_hour: 5,
        }
    }
}

/// A case opened before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentVault {
    /// The case folder.
    pub path: String,
    /// Its case name.
    pub case_name: String,
    /// When it was last unlocked here.
    pub last_opened_utc: DateTime<Utc>,
}

/// The case unlocked right now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenCase {
    /// The case folder.
    pub path: String,
    /// Its case name.
    pub case_name: String,
}

/// Everything the UI needs at launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppState {
    /// True until the first-launch notice has been acknowledged.
    pub first_run: bool,
    /// Cases opened before, most recent first.
    pub recent_vaults: Vec<RecentVault>,
    /// Current settings.
    pub settings: Settings,
    /// The case unlocked right now, if any.
    pub unlocked: Option<OpenCase>,
}

/// The one next step the case home suggests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NextStep {
    /// No messages yet.
    BringInMessages,
    /// Messages, but no exhibit yet.
    MakeExhibit,
    /// An exhibit exists; keep reviewing.
    ReviewTimeline,
    /// Documents are the next step of the path.
    AddDocuments,
    /// The overnight review is the next step of the path.
    PrepareOvernight,
    /// A finished review waits to be read.
    ReadReview,
}

/// Document count of one kind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiKindCount {
    /// The document kind.
    pub kind: DocumentKind,
    /// How many.
    pub count: u64,
}

/// How often a tag is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTagCount {
    /// The tag.
    pub tag: String,
    /// Items carrying it.
    pub count: u64,
}

/// The UI's case overview (from `vault_core::CaseOverview`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiCaseOverview {
    /// Case name.
    pub case_name: String,
    /// Messages stored.
    pub message_count: u64,
    /// Conversations stored.
    pub chat_count: u64,
    /// People stored.
    pub handle_count: u64,
    /// Attachments listed.
    pub attachment_count: u64,
    /// Documents stored.
    pub document_count: u64,
    /// Documents per kind.
    pub documents_by_kind: Vec<UiKindCount>,
    /// Earliest dated item (message or document).
    pub first_utc: Option<DateTime<Utc>>,
    /// Latest dated item.
    pub last_utc: Option<DateTime<Utc>>,
    /// Every extraction record, oldest import first.
    pub records: Vec<ExtractionRecord>,
    /// Tags in use, most used first.
    pub tags: Vec<UiTagCount>,
    /// Recorded conversations in the case.
    pub recordings: u64,
    /// Of those, listened to (a transcript is saved).
    pub recordings_listened: u64,
    /// Of those, waiting for her "Who is speaking?" choices.
    pub recordings_awaiting_names: u64,
}

/// What `case_overview()` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseHome {
    /// Counts and dates.
    pub overview: UiCaseOverview,
    /// Exhibits made from this case on this computer.
    pub exhibits_made: u64,
    /// The suggested next step (from `path.next`).
    pub next_step: NextStep,
    /// The guided path's five steps and the next one (docs/OVERNIGHT.md section 1.2).
    pub path: CasePath,
    /// The newest overnight run, if any (a stopped one shows the Continue card).
    pub overnight: Option<OvernightRunInfo>,
}

// ------------------------------------------------------------------------ sources

/// A backup found on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoundBackup {
    /// The backup folder.
    pub path: String,
    /// Device details.
    pub device: DeviceInfo,
    /// Needs the backup password.
    pub encrypted: bool,
    /// When it was made.
    pub last_backup_utc: Option<DateTime<Utc>>,
    /// Set when it looks incomplete or unreadable, in plain words.
    pub problem: Option<String>,
}

/// Whether the Mac's own Messages database can be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacMessagesState {
    /// No `chat.db` on this computer.
    NotFound,
    /// It can be read.
    Readable,
    /// macOS blocks it until Full Disk Access is granted.
    NeedsFullDiskAccess,
}

/// The Mac's own Messages database.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacMessages {
    /// `~/Library/Messages/chat.db` when it exists.
    pub path: Option<String>,
    /// Readable or not.
    pub state: MacMessagesState,
    /// Plain steps to grant Full Disk Access (empty unless needed).
    pub help_steps: Vec<String>,
}

/// What `sources_discover()` found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredSources {
    /// Backups, newest first.
    pub backups: Vec<FoundBackup>,
    /// The folder searched for backups, when one exists.
    pub backup_root: Option<String>,
    /// True when the backups folder is there but macOS would not let the app list it (no
    /// Full Disk Access): `backups` is then empty for that reason, not because there are none.
    pub backups_need_full_disk_access: bool,
    /// Plain steps to grant Full Disk Access (empty unless `backups_need_full_disk_access`).
    pub backup_help_steps: Vec<String>,
    /// The Mac's Messages database.
    pub mac_messages: MacMessages,
}

/// Which source to open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceSpec {
    /// An iPhone backup folder.
    Backup {
        /// The folder holding `Manifest.plist`.
        path: String,
    },
    /// This Mac's `~/Library/Messages/chat.db`.
    MacMessages,
    /// A loose `sms.db` / `chat.db` file.
    MessagesDb {
        /// The database file.
        path: String,
    },
}

/// An opened source, until `source_close`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSessionInfo {
    /// Session id for later calls.
    pub session: String,
    /// e.g. "Alex Example's iPhone, backed up Nov 30, 2026".
    pub label: String,
    /// Source kind for the custody record.
    pub kind: SourceKind,
    /// Device details of a backup.
    pub device: Option<DeviceInfo>,
    /// Whether it holds a Messages database (a backup may hold only WhatsApp).
    pub has_messages: bool,
    /// WhatsApp apps found in a backup ("WhatsApp", "WhatsApp Business"); their chats are
    /// listed with the Messages ones.
    pub whatsapp: Vec<String>,
    /// Voice Memos recordings found in a backup (0 = none).
    pub voice_memos: u64,
}

/// What a WhatsApp "Export chat" file holds (`chat_export_preview`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatExportInfo {
    /// The file chosen.
    pub path: String,
    /// Its name, for the screen.
    pub file_name: String,
    /// Names, counts, dates and how the date order was decided.
    pub preview: ingest_whatsapp::ChatExportPreview,
    /// Why this is weaker evidence than a phone backup (also on the PDF cover).
    pub warning: String,
    /// The zone the export's times are read in unless she picks another: this computer's.
    pub time_zone: String,
    /// The name of a WhatsApp chat already brought in from her iPhone backup that looks like
    /// the same chat (same person, overlapping dates): bringing the export in too would show
    /// every message twice. The screen asks before going on.
    #[serde(default)]
    pub same_chat_from_backup: Option<String>,
}

/// Her choices for importing a WhatsApp chat export (`chat_export_import`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatExportChoices {
    /// The name that is hers; `None`: she is not in the chat.
    pub owner_name: Option<String>,
    /// IANA zone the phone was in; `None`: this computer's.
    pub time_zone: Option<String>,
    /// Day/month or month/day; `None`: as detected.
    pub date_order: Option<ingest_whatsapp::DateOrder>,
}

/// Which conversations to import.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSelection {
    /// Chats by GUID.
    pub chat_guids: Vec<String>,
    /// Every chat with these people.
    pub handle_keys: Vec<String>,
    /// Sent at or after.
    pub since: Option<DateTime<Utc>>,
    /// Sent before.
    pub until: Option<DateTime<Utc>>,
    /// Voice Memos to copy (`FoundRecording.key`s from `source_recordings`).
    #[serde(default)]
    pub recordings: Vec<String>,
}

// --------------------------------------------------------------------------- jobs

/// What every job command returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStarted {
    /// The job id carried by its events.
    pub job: String,
}

/// Stage of a message import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportStage {
    /// Getting ready.
    Opening,
    /// Reading names from the contacts database.
    ReadingContacts,
    /// Reading the messages.
    ReadingMessages,
    /// Copying attachments out of the source.
    CopyingAttachments,
    /// Copying Voice Memos out of the backup.
    CopyingRecordings,
    /// Encrypting into the case.
    Saving,
    /// Reading back what was saved.
    Checking,
}

/// Event `import-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProgress {
    /// Job id.
    pub job: String,
    /// What it is doing.
    pub stage: ImportStage,
    /// Done so far (0 when unknown).
    pub done: u64,
    /// Total (0 when unknown).
    pub total: u64,
    /// Extra words, if any.
    pub message: Option<String>,
}

/// Event `import-done`: exactly one of `summary` / `error` is set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportDone {
    /// Job id.
    pub job: String,
    /// What came in.
    pub summary: Option<ImportSummary>,
    /// Voice Memos copied with this import (none chosen: `None`).
    #[serde(default)]
    pub recordings: Option<RecordingImportCounts>,
    /// Why it stopped.
    pub error: Option<ApiError>,
}

/// Voice Memos copied by an import (`RecordingImportSummary` in `ipc-types.ts`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingImportCounts {
    pub added: u64,
    pub already_present: u64,
    /// Rows of the Voice Memos list whose sound is not in this backup.
    pub listed_not_in_backup: u64,
}

/// Event `docs-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsProgress {
    /// Job id.
    pub job: String,
    /// Files finished.
    pub done: u64,
    /// Files found.
    pub total: u64,
    /// File being read (name only).
    pub current: Option<String>,
    /// e.g. "Reading text from the picture".
    pub message: Option<String>,
}

/// The UI's document import summary (from `vault_core::DocImportSummary`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiDocImportSummary {
    /// Extraction record of this import.
    pub record_id: String,
    /// Documents stored for the first time.
    pub documents_added: u64,
    /// Same bytes already in the case.
    pub documents_already_present: u64,
    /// Ids of every document in this import, in import order.
    pub document_ids: Vec<String>,
    /// Notes kept with the record.
    pub notes: Vec<String>,
}

/// A file that was not imported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFile {
    /// Its path.
    pub path: String,
    /// Why, in words.
    pub reason: String,
}

/// Event `docs-done`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocsDone {
    /// Job id.
    pub job: String,
    /// What came in (`None` on error, or when no file could be read).
    pub summary: Option<UiDocImportSummary>,
    /// The imported documents, text trimmed to a preview.
    pub documents: Vec<Document>,
    /// Files that could not be read.
    pub skipped: Vec<SkippedFile>,
    /// Why it stopped.
    pub error: Option<ApiError>,
}

/// Stage of an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportStage {
    /// Checking the case and collecting messages and documents.
    Gathering,
    /// Laying out the PDF.
    Rendering,
    /// Writing the files.
    Writing,
    /// Hashing what was written.
    Hashing,
}

/// Event `export-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportProgress {
    /// Job id.
    pub job: String,
    /// What it is doing.
    pub stage: ExportStage,
    /// Done so far.
    pub done: u64,
    /// Total.
    pub total: u64,
    /// Extra words, if any.
    pub message: Option<String>,
}

/// Kind of an exported file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFileKind {
    /// The exhibit PDF.
    Pdf,
    /// `chain-of-custody.json`.
    CustodyJson,
    /// `messages.csv`.
    Csv,
    /// A copy of one included document (`documents/D-1 name.pdf`).
    Document,
    /// `SHA256SUMS`: the fingerprint of every other file in the folder.
    Checksums,
    /// A copy of one document with the page numbers the court uses
    /// (`Exhibit A documents/EX-A-0057 D-1 name.pdf`), or an exact copy named `Not stamped - ...`
    /// when it could not be stamped.
    DocumentCopy,
    /// `Exhibit A chronology.docx`: the list of events for Word.
    ChronologyDocx,
    /// `Exhibit A chronology.xlsx`: the list of events for Excel.
    ChronologyXlsx,
    /// A recording's audio file, byte for byte (`recordings/R-1 name.m4a`).
    RecordingAudio,
}

/// One file written by an export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedFile {
    /// Full path.
    pub path: String,
    /// What it is.
    pub kind: ExportFileKind,
    /// SHA-256 of the bytes on disk.
    pub sha256: Sha256Hex,
    /// Size on disk.
    pub size_bytes: u64,
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportResult {
    /// The folder holding the files (a new folder inside the one chosen).
    pub out_dir: String,
    /// Every file in `out_dir`: the PDF first, then the custody JSON, the CSV, each original
    /// document, each stamped copy, the chronology files, and `SHA256SUMS` last.
    pub files: Vec<ExportedFile>,
    /// First Bates label.
    pub bates_first: String,
    /// Last Bates label.
    pub bates_last: String,
    /// Pages, cover included.
    pub page_count: u32,
    /// SHA-256 of the PDF.
    pub pdf_sha256: Sha256Hex,
}

/// Event `export-done`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportDone {
    /// Job id.
    pub job: String,
    /// What was written.
    pub result: Option<ExportResult>,
    /// Why it stopped.
    pub error: Option<ApiError>,
}

/// Why the case locked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LockReason {
    /// No activity for the auto-lock time.
    Idle,
    /// The person locked it.
    User,
    /// The overnight review finished and locked the case to keep it private.
    OvernightDone,
}

/// Event `locked`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Locked {
    /// Why.
    pub reason: LockReason,
}

// ------------------------------------------------------------------------- review

/// Timeline kind filter as the UI sends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimelineKind {
    /// Messages.
    Message,
    /// Documents of every kind.
    Document,
    /// Recorded conversations.
    Recording,
}

/// Paging direction as the UI sends it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiPageDirection {
    /// Later items.
    #[default]
    Forward,
    /// Earlier items.
    Backward,
}

/// The UI's timeline query (mapped onto `vault_core::TimelineQuery`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiTimelineQuery {
    /// Search text; `None` or blank = no text filter.
    pub text: Option<String>,
    /// Only these chats.
    pub chat_guids: Vec<String>,
    /// Only these people.
    pub handle_keys: Vec<String>,
    /// Only these kinds; empty = everything.
    pub kinds: Vec<TimelineKind>,
    /// At or after.
    pub since: Option<DateTime<Utc>>,
    /// Before.
    pub until: Option<DateTime<Utc>>,
    /// Only items with this tag.
    pub tag: Option<String>,
    /// Opaque cursor from an earlier page.
    pub cursor: Option<String>,
    /// Paging direction.
    pub direction: UiPageDirection,
    /// Items per page (0 = default, at most 1000).
    pub limit: u32,
}

/// One timeline item, externally tagged: `{"Message": {...}}` or `{"Document": {...}}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiTimelineItem {
    /// A message.
    Message(Message),
    /// A document (text is a 300-character preview).
    Document(Document),
    /// A recorded conversation.
    Recording(crate::recordings::RecordingSummary),
}

/// One timeline page, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTimelinePage {
    /// The items.
    pub items: Vec<UiTimelineItem>,
    /// Cursor for the next (later) page, `None` at the end.
    pub next_cursor: Option<String>,
    /// Cursor for the previous (earlier) page, `None` at the start.
    pub prev_cursor: Option<String>,
    /// Items matching the filters in total.
    pub total: u64,
    /// Recording ids whose machine transcript matched the search text.
    pub transcript_matches: Vec<String>,
}

/// Which context to show around a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContextMode {
    /// ±n messages in the same chat.
    Around {
        /// Messages each side.
        n: u32,
    },
    /// The whole local day in the same chat.
    Day {
        /// IANA zone that decides the day.
        tz: String,
    },
}

/// Messages around one message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageContext {
    /// The message asked about.
    pub anchor_guid: String,
    /// Its chat.
    pub chat: Option<Chat>,
    /// Messages oldest first, the anchor among them.
    pub messages: Vec<Message>,
    /// Their attachments.
    pub attachments: Vec<vault_core::Attachment>,
}

/// Everyone and every conversation in the case.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct People {
    /// People.
    pub handles: Vec<Handle>,
    /// Conversations.
    pub chats: Vec<Chat>,
}

/// A tag with its use count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagInfo {
    /// The tag.
    pub tag: String,
    /// Items carrying it.
    pub count: u64,
    /// One of the built-in family-law presets.
    pub preset: bool,
}

/// What `case_wipe` removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiDestroyReport {
    /// The case folder.
    pub path: String,
    /// Files removed (stored files included).
    pub files_removed: u64,
    /// Bytes removed.
    pub bytes_removed: u64,
}

// ------------------------------------------------------------------------- export

/// The UI's exhibit selection (mapped onto `vault_core::ExhibitSelection`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiExhibitSelection {
    /// Whole conversations.
    pub chat_guids: Vec<String>,
    /// Every conversation with these people.
    pub handle_keys: Vec<String>,
    /// Sent at or after.
    pub since: Option<DateTime<Utc>>,
    /// Sent before.
    pub until: Option<DateTime<Utc>>,
    /// Only messages with one of these tags (plus context).
    pub tags: Vec<String>,
    /// ±N context around each selected message.
    pub context: u32,
}

/// What to put in an exhibit and how to label it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportSpec {
    /// Which messages.
    pub selection: UiExhibitSelection,
    /// Which documents.
    pub document_ids: Vec<String>,
    /// e.g. `A`; the Bates prefix becomes `EX-A-`.
    pub exhibit_label: String,
    /// First Bates number.
    pub bates_start: u32,
    /// IANA zone for every printed time.
    pub timezone: String,
    /// Full-size pictures at the end.
    pub include_image_appendix: bool,
    /// Optional title.
    pub title: Option<String>,
    /// Folder to write into (`None` for a preview).
    pub out_dir: Option<String>,
    /// Copies of the documents with the page numbers the court uses (missing: on).
    #[serde(default = "crate::util::default_true")]
    pub stamped_copies: bool,
    /// "A list of events for Word" (`Exhibit A chronology.docx`).
    #[serde(default)]
    pub chronology_docx: bool,
    /// "A list of events for Excel" (`Exhibit A chronology.xlsx`).
    #[serde(default)]
    pub chronology_xlsx: bool,
    /// Put her private notes in the list of events (the other side will see them).
    #[serde(default)]
    pub chronology_private_notes: bool,
    /// Print tag names next to each message (and on the cover, the spreadsheet, the custody
    /// record and the list of events). Off unless she turns it on: a tag such as a Patterns
    /// category is her own label, and her lawyer may not want it on a filed exhibit.
    #[serde(default)]
    pub print_tag_names: bool,
    /// Recordings to include (`recordings_list` ids).
    #[serde(default)]
    pub recording_ids: Vec<String>,
    /// Copy each chosen recording's audio file into the exhibit folder (missing: on).
    #[serde(default = "crate::util::default_true")]
    pub include_recording_audio: bool,
    /// Print each recording's own title and file name (off unless she turns it on). A Voice
    /// Memos title can be the place it was recorded and a file name her own words; off, the
    /// exhibit says "Recorded conversation" and names the audio `R-1.m4a`. The custody record
    /// keeps the title and file name either way.
    #[serde(default)]
    pub print_recording_titles: bool,
}

/// Counts shown before an export runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPreview {
    /// Messages picked by the selection.
    pub selected_messages: u64,
    /// Messages added as context.
    pub context_messages: u64,
    /// Places where messages are left out.
    pub gaps: u64,
    /// Documents listed.
    pub documents: u64,
    /// Attachments of the included messages.
    pub attachments: u64,
    /// Earliest included item.
    pub first_utc: Option<DateTime<Utc>>,
    /// Latest included item.
    pub last_utc: Option<DateTime<Utc>>,
    /// e.g. `EX-A-`.
    pub bates_prefix: String,
    /// Plain-words warnings.
    pub warnings: Vec<String>,
    /// Recordings included.
    pub recordings: u64,
    /// Bytes of their audio files copied into the folder (0 when not included).
    pub recording_audio_bytes: u64,
}

/// Paths as strings for the UI.
pub(crate) fn path_string(p: &std::path::Path) -> String {
    p.display().to_string()
}

/// A string path from the UI.
pub(crate) fn ui_path(p: &str) -> PathBuf {
    PathBuf::from(p)
}

/// What `vault_verify()` returns: vault-core's report plus its verdict, so the UI never has to
/// re-derive "is everything fine" from the fields (and cannot miss one added later).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiVerifyReport {
    /// Every field of [`vault_core::VerifyReport`], flattened.
    #[serde(flatten)]
    pub report: vault_core::VerifyReport,
    /// [`vault_core::VerifyReport::is_ok`]: true only when everything checked out.
    pub ok: bool,
}

impl UiVerifyReport {
    /// Wraps a report with its verdict.
    pub fn new(report: vault_core::VerifyReport) -> Self {
        let ok = report.is_ok();
        UiVerifyReport { report, ok }
    }

    /// The verdict.
    pub fn is_ok(&self) -> bool {
        self.ok
    }
}

// ------------------------------------------------------------------ guided path and overnight

pub use case_review::{
    AnswerSource as ReviewAnswerSource, CandidateState, CheckKind, DurationRange, LookFirst,
    MorningReview, OvernightCounts, PatternCandidate, PatternCategory, PatternCategoryId,
    PatternDecision, PatternMetrics, PatternMetricsQuery, PersonMonth, PersonRef, ReviewAnswer,
    ReviewCheck, ReviewMonth, ReviewNote, ReviewPatterns, ReviewSection, ReviewSummary,
    ReviewVoiceNotes, SpeedProfile, SpeedSource, VoiceNoteItem,
};

/// One step of the guided path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathStepId {
    Messages,
    Documents,
    Overnight,
    Review,
    Exhibit,
}

/// Where a path step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathStepState {
    Done,
    Skipped,
    Todo,
}

/// A path step with its state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathStep {
    pub id: PathStepId,
    /// 1-5.
    pub number: u32,
    pub state: PathStepState,
    pub detail: Option<String>,
}

/// The guided path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasePath {
    pub steps: Vec<PathStep>,
    /// The first step neither done nor skipped.
    pub next: Option<PathStepId>,
}

/// The six stages of the overnight review.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum OvernightStageId {
    Prepare,
    Documents,
    VoiceNotes,
    Questions,
    Months,
    Assemble,
}

impl OvernightStageId {
    /// In order.
    pub const ALL: [OvernightStageId; 6] = [
        OvernightStageId::Prepare,
        OvernightStageId::Documents,
        OvernightStageId::VoiceNotes,
        OvernightStageId::Questions,
        OvernightStageId::Months,
        OvernightStageId::Assemble,
    ];

    /// 1-6.
    pub fn number(self) -> u32 {
        self as u32 + 1
    }

    /// Her words (section 2.2 "Step label").
    pub fn label(self) -> &'static str {
        match self {
            OvernightStageId::Prepare => "Get the AI helper files ready",
            OvernightStageId::Documents => "Read text from document pictures",
            OvernightStageId::VoiceNotes => "Listen to voice notes",
            OvernightStageId::Questions => "Answer 8 questions about your case",
            OvernightStageId::Months => "Read your messages month by month",
            OvernightStageId::Assemble => "Put together your morning review",
        }
    }

    /// The name stored in the vault.
    pub fn as_str(self) -> &'static str {
        match self {
            OvernightStageId::Prepare => "Prepare",
            OvernightStageId::Documents => "Documents",
            OvernightStageId::VoiceNotes => "VoiceNotes",
            OvernightStageId::Questions => "Questions",
            OvernightStageId::Months => "Months",
            OvernightStageId::Assemble => "Assemble",
        }
    }

    /// From the stored name.
    pub fn parse(s: &str) -> Option<OvernightStageId> {
        OvernightStageId::ALL.into_iter().find(|i| i.as_str() == s)
    }
}

/// Where a stage stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageState {
    Done,
    Now,
    Later,
    Skipped,
    Failed,
}

/// One stage as the job card shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OvernightStage {
    pub id: OvernightStageId,
    pub number: u32,
    pub label: String,
    pub state: StageState,
    pub units_done: u64,
    pub units_total: u64,
    pub note: Option<String>,
}

/// What the before card asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NeedId {
    Power,
    Disk,
    LidOpen,
    NoShutdown,
    /// Only when files must be downloaded first.
    Internet,
    /// Close the web browser and other apps (ticked from free memory when it can be read).
    OtherApps,
    /// Windows wants to restart for an update: restart first.
    Restart,
}

/// Whether the app could tick a need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NeedState {
    Ok,
    NotYet,
    Unknown,
}

/// One need on the before card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OvernightNeed {
    pub id: NeedId,
    pub label: String,
    pub state: NeedState,
    pub hint: Option<String>,
}

/// Which AI helper file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelKind {
    Assistant,
    Speech,
}

/// A model the run needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelFileNeed {
    pub kind: ModelKind,
    pub id: String,
    pub name: String,
    pub bytes: u64,
    pub present: bool,
}

/// The state of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Running,
    Paused,
    Stopped,
    Finished,
    Failed,
}

impl RunState {
    /// The name stored in the vault.
    pub fn as_str(self) -> &'static str {
        match self {
            RunState::Running => "Running",
            RunState::Paused => "Paused",
            RunState::Stopped => "Stopped",
            RunState::Finished => "Finished",
            RunState::Failed => "Failed",
        }
    }

    /// From the stored name (unknown names read as `Stopped`).
    pub fn parse(s: &str) -> RunState {
        match s {
            "Running" => RunState::Running,
            "Paused" => RunState::Paused,
            "Finished" => RunState::Finished,
            "Failed" => RunState::Failed,
            _ => RunState::Stopped,
        }
    }
}

/// A run, for Case home and the overnight screen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OvernightRunInfo {
    pub run_id: String,
    /// `Running` only while a live job runs; a run left running reads `Stopped`.
    pub state: RunState,
    pub stop_reason: Option<String>,
    pub started_utc: DateTime<Utc>,
    pub updated_utc: DateTime<Utc>,
    pub finished_utc: Option<DateTime<Utc>>,
    pub stage: OvernightStageId,
    pub stage_number: u32,
    pub stage_label: String,
}

/// `overnight_plan()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OvernightPlan {
    pub counts: OvernightCounts,
    pub stages: Vec<OvernightStage>,
    pub estimate: DurationRange,
    pub speed: SpeedProfile,
    pub needs: Vec<OvernightNeed>,
    pub downloads: Vec<ModelFileNeed>,
    pub download_bytes: u64,
    pub assistant_available: bool,
    pub unavailable_reason: Option<String>,
    pub notice_needed: bool,
    pub unfinished: Option<OvernightRunInfo>,
    pub last_finished: Option<OvernightRunInfo>,
}

/// `power_status()`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerStatus {
    /// `None`: cannot tell (a desktop PC without a battery reports `true`).
    pub on_ac_power: Option<bool>,
    pub battery_percent: Option<u32>,
    /// Free space on the disk that holds the case folder.
    pub free_disk_bytes: Option<u64>,
    pub keep_awake_supported: bool,
    /// Free space on the disk that holds the AI helper files (the app's own folder, usually
    /// drive C:), when it was read.
    pub models_free_disk_bytes: Option<u64>,
    /// Memory free for the AI helper right now (Windows), when it can be read.
    pub available_memory_bytes: Option<u64>,
    /// Windows is waiting to restart for an update (Windows only; `None` elsewhere).
    pub restart_pending: Option<bool>,
    /// The laptop uses Modern Standby, where closing the lid or the screen going dark can put
    /// it to sleep even while the app asks it to stay awake (Windows only).
    pub modern_standby: Option<bool>,
}

/// Event `overnight-progress`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OvernightProgress {
    pub job: String,
    pub run_id: String,
    pub stage: OvernightStageId,
    pub activity: String,
    pub stages: Vec<OvernightStage>,
    pub time_left: Option<DurationRange>,
    /// 0..1 of the estimated work; never smaller than in the previous event.
    pub fraction: f64,
    pub lock_note: String,
    pub warning: Option<String>,
}

/// How a run's job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OvernightOutcome {
    Finished,
    Paused,
    Failed,
}

/// Event `overnight-done`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OvernightDone {
    pub job: String,
    pub run_id: String,
    pub outcome: OvernightOutcome,
    pub changes: Vec<String>,
    pub stop_reason: Option<String>,
    pub error: Option<ApiError>,
    /// True when the case locks right after this event.
    pub locks_now: bool,
}

/// `overnight_status()`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OvernightStatus {
    pub job: Option<String>,
    pub progress: Option<OvernightProgress>,
    pub run: Option<OvernightRunInfo>,
}

/// Event `speed-test-progress`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeedTestProgress {
    pub job: String,
    pub activity: String,
    pub done: u32,
    pub total: u32,
}

/// Event `speed-test-done`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeedTestDone {
    pub job: String,
    pub profile: Option<SpeedProfile>,
    pub error: Option<ApiError>,
}
