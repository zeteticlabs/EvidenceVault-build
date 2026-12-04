/**
 * Every type that crosses the IPC boundary between the UI and the Rust backend.
 *
 * Rules (the desktop backend matches these exactly):
 * - Field names are the Rust serde names verbatim (snake_case).
 * - Enums use serde's default externally-tagged JSON: unit variants are strings
 *   (`"Sms"`), newtype variants are `{ "Other": "..." }`, struct variants are
 *   `{ "Ocr": { "engine": "..." } }`. The one exception is `Look`, which is lowercase
 *   (`#[serde(rename_all = "lowercase")]`).
 * - `DateTime<Utc>` is an RFC 3339 string (`"2025-03-04T15:42:00Z"`), `NaiveDate` is
 *   `"YYYY-MM-DD"`, `PathBuf` is a string, `Option<T>` is `T | null`, `u64`/`i64` are numbers.
 * - Each type names its Rust counterpart. `vault_core::model::*` types already exist;
 *   `vault_core::*` (non-model) and `desktop::*` types are defined by the Phase 2 crates to
 *   match the shapes here.
 */

/** Rust: `chrono::DateTime<Utc>` (RFC 3339, always UTC). */
export type UtcString = string;
/** Rust: `chrono::NaiveDate` (`YYYY-MM-DD`). */
export type NaiveDateString = string;

// ---------------------------------------------------------------------------
// Shared model: crates/vault-core/src/model.rs
// ---------------------------------------------------------------------------

/** Rust: `vault_core::model::Sha256Hex` (serde transparent). */
export type Sha256Hex = string;

/** Rust: `vault_core::model::HashedFile`. */
export interface HashedFile {
  logical_path: string;
  sha256: Sha256Hex;
  size_bytes: number;
}

/** Rust: `vault_core::model::Service`. */
export type Service = "IMessage" | "Sms" | "Rcs" | "WhatsApp" | { Other: string };

/** Rust: `vault_core::model::Handle`. */
export interface Handle {
  key: string;
  raw: string;
  display_name: string | null;
  service: Service | null;
}

/** Rust: `vault_core::model::Chat`. */
export interface Chat {
  guid: string;
  display_name: string | null;
  participants: string[];
  is_group: boolean;
  service: Service;
}

/** Rust: `vault_core::model::TapbackKind`. */
export type TapbackKind =
  | "Love"
  | "Like"
  | "Dislike"
  | "Laugh"
  | "Emphasize"
  | "Question"
  | { Emoji: string }
  | "Sticker"
  | { Other: string };

/** Rust: `vault_core::model::Tapback`. */
export interface Tapback {
  from: string | null;
  kind: TapbackKind;
  removed: boolean;
  at_utc: UtcString;
}

/** Rust: `vault_core::model::EditVersion`. */
export interface EditVersion {
  text: string | null;
  at_utc: UtcString | null;
}

/** Rust: `vault_core::model::Message`. */
export interface Message {
  guid: string;
  source_rowid: number;
  chat_guid: string | null;
  sender: string | null;
  is_from_me: boolean;
  service: Service;
  sent_utc: UtcString;
  delivered_utc: UtcString | null;
  read_utc: UtcString | null;
  edited_utc: UtcString | null;
  text: string | null;
  subject: string | null;
  edit_history: EditVersion[];
  unsent: boolean;
  unsent_parts: number;
  unsent_utc: UtcString | null;
  recently_deleted: boolean;
  deleted_utc: UtcString | null;
  reply_to_guid: string | null;
  tapbacks: Tapback[];
  attachment_guids: string[];
}

/** Rust: `vault_core::model::Rendition`. */
export interface Rendition {
  path: string;
  mime_type: string;
  sha256: Sha256Hex;
}

/** Rust: `vault_core::model::Attachment`. */
export interface Attachment {
  guid: string;
  message_guid: string;
  device_path: string | null;
  transfer_name: string | null;
  mime_type: string | null;
  uti: string | null;
  size_bytes: number | null;
  sha256: Sha256Hex | null;
  local_path: string | null;
  rendition: Rendition | null;
  missing: boolean;
}

/** Rust: `vault_core::model::SourceKind`. */
export type SourceKind =
  | { IosBackup: { encrypted: boolean } }
  | "MacMessagesDb"
  | "RawMessagesDb"
  | "ImportedFiles"
  /** WhatsApp's own "Export chat" file: weaker evidence (it can be edited after export). */
  | "WhatsAppChatExport"
  /** Recording files she added (RECORDINGS.md 2.2). */
  | "RecordingFiles";

/** Rust: `vault_core::model::DeviceInfo`. */
export interface DeviceInfo {
  device_name: string | null;
  product_type: string | null;
  ios_version: string | null;
  build_version: string | null;
  serial_number: string | null;
  udid: string | null;
  phone_number: string | null;
  last_backup_utc: UtcString | null;
}

/** Rust: `vault_core::model::ExtractionRecord`. */
export interface ExtractionRecord {
  id: string;
  tool_name: string;
  tool_version: string;
  extracted_at_utc: UtcString;
  source_kind: SourceKind;
  source_path: string;
  device: DeviceInfo | null;
  source_files: HashedFile[];
  host: string | null;
  selection: string | null;
  notes: string[];
}

/** Rust: `vault_core::model::DocumentKind`. */
export type DocumentKind =
  | "Pdf"
  | "Email"
  | "Image"
  | "Text"
  | "Markdown"
  | "Csv"
  | "Docx"
  | { Other: string };

/** Rust: `vault_core::model::TextMethod`. */
export type TextMethod = "Embedded" | { Ocr: { engine: string } } | "None";

/** Rust: `vault_core::model::DateSource`. */
export type DateSource =
  | "EmailHeader"
  | "PdfMetadata"
  | "Exif"
  | "DetectedInText"
  | "FileModified"
  | "UserSet";

/** Rust: `vault_core::model::DetectedDate`. */
export interface DetectedDate {
  date: NaiveDateString;
  snippet: string;
}

/** Rust: `vault_core::model::EmailMeta`. */
export interface EmailMeta {
  from: string | null;
  to: string[];
  cc: string[];
  subject: string | null;
  message_id: string | null;
  attachment_names: string[];
}

/** Rust: `vault_core::model::Document`. In timeline pages `text` is a 300-char preview. */
export interface Document {
  id: string;
  sha256: Sha256Hex;
  size_bytes: number;
  original_name: string;
  original_path: string;
  kind: DocumentKind;
  mime_type: string | null;
  title: string;
  text: string | null;
  text_method: TextMethod;
  document_date_utc: UtcString | null;
  date_source: DateSource | null;
  detected_dates: DetectedDate[];
  email: EmailMeta | null;
  page_count: number | null;
  local_path: string | null;
  notes: string[];
}

// ---------------------------------------------------------------------------
// vault-core (non-model) types
// ---------------------------------------------------------------------------

/** Rust: `vault_core::ImportSummary` (crates/vault-core/src/vault.rs). */
export interface ImportSummary {
  record_id: string;
  record_added: boolean;
  handles_added: number;
  chats_added: number;
  messages_added: number;
  messages_already_present: number;
  messages_changed: number;
  attachments_added: number;
  attachments_already_present: number;
  blobs_stored: number;
  attachments_missing: number;
  hash_mismatches: number;
  notes: string[];
}

/** Rust: `vault_core::Note` (crates/vault-core/src/vault.rs). `message_guid` may be a document id. */
export interface Note {
  id: number;
  message_guid: string;
  body: string;
  created_at_utc: UtcString;
}

/**
 * Rust: `desktop::UiVerifyReport`: `vault_core::VerifyReport` (crates/vault-core/src/vault.rs)
 * flattened, plus `ok`, its own verdict (`VerifyReport::is_ok`). The UI trusts `ok`.
 */
export interface VerifyReport {
  /** True only when every check passed. */
  ok: boolean;
  blobs_checked: number;
  blobs_ok: number;
  blobs_bad: Sha256Hex[];
  blobs_missing: Sha256Hex[];
  audit_entries: number;
  audit_chain_ok: boolean;
  audit_first_bad_seq: number | null;
  messages_checked: number;
  messages_altered: string[];
  attachments_without_bytes: string[];
  /** Documents re-built from their stored rows and hashed again. */
  documents_checked: number;
  /** Ids of documents whose stored row no longer matches its fingerprint. */
  documents_altered: string[];
  /** Ids of documents whose stored copy is missing. */
  documents_without_bytes: string[];
  raw_digest_matches: boolean | null;
  /** Transcripts re-hashed from their stored rows. */
  transcripts_checked?: number;
  /** `<audio sha256>/<model id>` of transcripts that no longer match their fingerprint. */
  transcripts_altered?: string[];
  transcript_digest_matches?: boolean | null;
  /** Overnight-review rows (answers, month notes, pattern candidates, document texts) re-hashed. */
  review_rows_checked?: number;
  /** `<table>/<key>` of review rows that no longer match their fingerprint. */
  review_rows_altered?: string[];
  review_digest_matches?: boolean | null;
}

/** Rust: `vault_core::DocImportSummary` (new in Phase 2). */
export interface DocImportSummary {
  record_id: string;
  /** Documents stored for the first time. */
  documents_added: number;
  /** Same bytes already in the vault (kept once; the new record still lists them). */
  documents_already_present: number;
  /** Ids of every document in this import, new or already present, in import order. */
  document_ids: string[];
  notes: string[];
}

/** Rust: `vault_core::TimelineKind` (new in Phase 2). Empty filter list = everything. */
export type TimelineKind = "Message" | "Document" | "Recording";

/** Rust: `vault_core::PageDirection` (new in Phase 2). */
export type PageDirection = "Forward" | "Backward";

/** Rust: `vault_core::TimelineQuery` (new in Phase 2). */
export interface TimelineQuery {
  /** Full-text search (FTS5 over message text and document text); null = no text filter. */
  text: string | null;
  chat_guids: string[];
  handle_keys: string[];
  kinds: TimelineKind[];
  since: UtcString | null;
  until: UtcString | null;
  tag: string | null;
  /** Opaque cursor from a previous page; null = start (Forward) or end (Backward). */
  cursor: string | null;
  direction: PageDirection;
  limit: number;
}

/** Rust: `vault_core::TimelineItem` (new in Phase 2). Externally tagged. */
export type TimelineItem = { Message: Message } | { Document: Document } | { Recording: RecordingSummary };

/** Rust: `vault_core::TimelinePage` (new in Phase 2). Items are always oldest first. */
export interface TimelinePage {
  items: TimelineItem[];
  /** Cursor for the next (later) page, null at the end. */
  next_cursor: string | null;
  /** Cursor for the previous (earlier) page, null at the start. */
  prev_cursor: string | null;
  /** How many items match the filters in total. */
  total: number;
  /** Recording ids whose machine transcript matched the search text (RECORDINGS.md 3). */
  transcript_matches?: string[];
}

/** Rust: `vault_core::KindCount` (new in Phase 2). */
export interface KindCount {
  kind: DocumentKind;
  count: number;
}

/** Rust: `vault_core::TagCount` (new in Phase 2). */
export interface TagCount {
  tag: string;
  count: number;
}

/** Rust: `vault_core::CaseOverview` (new in Phase 2). */
export interface CaseOverview {
  case_name: string;
  message_count: number;
  chat_count: number;
  handle_count: number;
  attachment_count: number;
  document_count: number;
  documents_by_kind: KindCount[];
  /** Earliest and latest dated item (message or document). */
  first_utc: UtcString | null;
  last_utc: UtcString | null;
  records: ExtractionRecord[];
  tags: TagCount[];
  /** Recordings in the case (RECORDINGS.md 6.1; 0 for a case that has none). */
  recordings?: number;
  recordings_listened?: number;
  recordings_awaiting_names?: number;
}

/** Rust: `vault_core::ExhibitSelection` (new in Phase 2). */
export interface ExhibitSelection {
  chat_guids: string[];
  handle_keys: string[];
  since: UtcString | null;
  until: UtcString | null;
  /** When non-empty, only messages carrying one of these tags are selected (plus context). */
  tags: string[];
  /** ±N messages of context around each selected message (same chat). 0 = none. */
  context: number;
}

/** Rust: `vault_core::DestroyReport` (new in Phase 2): what `Vault::destroy` removed. */
export interface DestroyReport {
  path: string;
  files_removed: number;
  bytes_removed: number;
}

// ---------------------------------------------------------------------------
// ingest-imessage
// ---------------------------------------------------------------------------

/** Rust: `ingest_imessage::ThreadSummary` (crates/ingest-imessage/src/threads.rs). */
export interface ThreadSummary {
  chat_guid: string;
  chat_identifier: string | null;
  display_name: string | null;
  is_group: boolean;
  service: Service;
  participants: Handle[];
  message_count: number;
  first_utc: UtcString | null;
  last_utc: UtcString | null;
}

// ---------------------------------------------------------------------------
// Desktop app (apps/desktop/src-tauri): `desktop::*`
// ---------------------------------------------------------------------------

/** Rust: `desktop::ApiError`. Every command rejects with this. `message` is plain language. */
export interface ApiError {
  code: ErrorCode;
  message: string;
}

/** Rust: `desktop::ErrorCode` (serde default: PascalCase strings). */
export type ErrorCode =
  | "WrongPassphrase"
  | "WrongPassword"
  | "PasswordRequired"
  | "NoCaseOpen"
  | "NotFound"
  | "AlreadyExists"
  | "NeedsFullDiskAccess"
  | "Unsupported"
  | "Busy"
  | "Cancelled"
  | "InvalidInput"
  | "Io"
  | "Internal"
  // Recorded conversations (RECORDINGS.md 6.2, PascalCase like the others; see its Contract changes)
  | "TooLong"
  | "SpeakersMissing"
  | "ModelMissing"
  | "UnsupportedAudio"
  | "Decode"
  | "Locked";

/** Rust: `desktop::Look` (`#[serde(rename_all = "lowercase")]`). */
export type Look = "sky" | "docket" | "chambers" | "plain";

/** Rust: `desktop::Settings`. */
export interface Settings {
  /** Minutes of no activity before the case locks; 0 = never. Default 5. */
  auto_lock_minutes: number;
  discreet_mode: boolean;
  look: Look;
  /** IANA zone, e.g. `America/Chicago`. */
  default_timezone: string;
  /** ±N context messages for exhibits and the side panel. Default 10. */
  context_messages: number;
  /** Start of "late night" for Patterns counts, local hour 0-23. Default 23 (11 PM). */
  late_night_start_hour: number;
  /** End of "late night", local hour 0-23 (the window wraps midnight). Default 5 (5 AM). */
  late_night_end_hour: number;
}

/** Rust: `desktop::RecentVault`. */
export interface RecentVault {
  path: string;
  case_name: string;
  last_opened_utc: UtcString;
}

/** Rust: `desktop::OpenCase`: the case that is unlocked right now. */
export interface OpenCase {
  path: string;
  case_name: string;
}

/** Rust: `desktop::AppState`. */
export interface AppState {
  /** True until `acknowledge_disclaimer` has been called once. */
  first_run: boolean;
  recent_vaults: RecentVault[];
  settings: Settings;
  unlocked: OpenCase | null;
}

/** Rust: `desktop::NextStep`. Mapped from `CasePath.next` (`null` -> `ReviewTimeline`). */
export type NextStep =
  | "BringInMessages"
  | "AddDocuments"
  | "PrepareOvernight"
  | "ReadReview"
  | "MakeExhibit"
  | "ReviewTimeline";

/** Rust: `desktop::CaseHome`: what `case_overview()` returns. */
export interface CaseHome {
  overview: CaseOverview;
  /** Exhibits made from this case so far (from the audit log). */
  exhibits_made: number;
  next_step: NextStep;
  /** The numbered path (docs/OVERNIGHT.md section 1.2). */
  path: CasePath;
  /** The newest overnight run, if any (Case home shows a Continue card for an unfinished one). */
  overnight: OvernightRunInfo | null;
}

/** Rust: `desktop::FoundBackup` (from `ios_backup::BackupSummary`). */
export interface FoundBackup {
  path: string;
  device: DeviceInfo;
  encrypted: boolean;
  last_backup_utc: UtcString | null;
  /** Set when the backup looks incomplete or unreadable, in plain words. */
  problem: string | null;
}

/** Rust: `desktop::MacMessagesState`. */
export type MacMessagesState = "NotFound" | "Readable" | "NeedsFullDiskAccess";

/** Rust: `desktop::MacMessages`. */
export interface MacMessages {
  /** `~/Library/Messages/chat.db` when it exists. */
  path: string | null;
  state: MacMessagesState;
  /** Plain steps to grant Full Disk Access (empty unless needed). */
  help_steps: string[];
}

/** Rust: `desktop::DiscoveredSources`. */
export interface DiscoveredSources {
  backups: FoundBackup[];
  /** Folder that was searched for backups, if any exists on this computer. */
  backup_root: string | null;
  /** The backups folder is there but macOS won't let the app look inside (Full Disk Access). */
  backups_need_full_disk_access: boolean;
  /** Plain steps to grant Full Disk Access (empty unless needed). */
  backup_help_steps: string[];
  mac_messages: MacMessages;
}

/** Rust: `desktop::SourceSpec`. */
export type SourceSpec =
  | { Backup: { path: string } }
  | "MacMessages"
  | { MessagesDb: { path: string } };

/** Rust: `desktop::SourceSession`: an opened source, until `source_close`. */
export interface SourceSession {
  session: string;
  /** e.g. "Alex's iPhone, backed up Oct 2, 2026" or "Messages on this Mac". */
  label: string;
  kind: SourceKind;
  device: DeviceInfo | null;
  /** False for a backup that holds WhatsApp but no Messages database. */
  has_messages: boolean;
  /** WhatsApp apps found in a backup ("WhatsApp", "WhatsApp Business"); their chats are listed with the Messages ones. */
  whatsapp: string[];
  /** Voice Memos recordings found in a backup (0 = none). */
  voice_memos?: number;
}

/** Rust: `ingest_whatsapp::ExportName`. */
export interface ExportName {
  /** Exactly as the export writes it. */
  name: string;
  message_count: number;
}

/** Rust: `ingest_whatsapp::ChatExportPreview`. */
export interface ChatExportPreview {
  layout: "Iphone" | "Android";
  date_order: "MonthFirst" | "DayFirst" | "YearFirst";
  /** How the date order was decided, in words. */
  date_order_note: string;
  /** Sender names, most messages first. */
  names: ExportName[];
  message_count: number;
  /** First and last message time as written (no time zone). */
  first_local: NaiveDateString | null;
  last_local: NaiveDateString | null;
  chat_name: string | null;
  /** Files other than the chat text inside a .zip. */
  media_files: number;
  /** True when no date settles day/month against month/day: she should confirm the order. */
  date_order_guessed: boolean;
  /** For a guessed order: the first date as written and both readings (YYYY-MM-DD). */
  date_example: { written: string; month_first: string; day_first: string } | null;
  /** Lines WhatsApp marked as special in words the app does not know (kept as text). */
  unrecognized_lines: number;
}

/** Rust: `ingest_whatsapp::DateOrder`. */
export type DateOrder = ChatExportPreview["date_order"];

/** Rust: `desktop::ChatExportInfo` (`chat_export_preview`). */
export interface ChatExportInfo {
  path: string;
  file_name: string;
  preview: ChatExportPreview;
  /** Why this is weaker than a phone backup (also on the exhibit cover). */
  warning: string;
  /** This computer's time zone: the default for reading the export's times. */
  time_zone: string;
  /** Display name of a chat already brought in from the iPhone backup that looks like this
   *  same chat (same person, overlapping dates); null when there is none. */
  same_chat_from_backup?: string | null;
}

/** Rust: `desktop::ImportSelection`. Empty chats and handles means nothing is imported. */
export interface ImportSelection {
  chat_guids: string[];
  handle_keys: string[];
  since: UtcString | null;
  until: UtcString | null;
  /** `FoundRecording.key`s of the Voice Memos to copy (RECORDINGS.md 6.1). */
  recordings?: string[];
}

/** Rust: `desktop::ImportStage`. */
export type ImportStage =
  | "Opening"
  | "ReadingContacts"
  | "ReadingMessages"
  | "CopyingAttachments"
  | "CopyingRecordings"
  | "Saving"
  | "Checking";

/** Rust: `desktop::ImportProgress` (event `import-progress`). */
export interface ImportProgress {
  job: string;
  stage: ImportStage;
  done: number;
  total: number;
  message: string | null;
}

/** Rust: `desktop::ImportDone` (event `import-done`). Exactly one of summary / error is set. */
export interface ImportDone {
  job: string;
  summary: ImportSummary | null;
  error: ApiError | null;
  /** Voice Memos copied with this import (RECORDINGS.md 6.1). */
  recordings?: RecordingImportSummary | null;
}

/** Rust: `desktop::DocsProgress` (event `docs-progress`). */
export interface DocsProgress {
  job: string;
  /** Files finished so far. */
  done: number;
  total: number;
  /** The file being read now (file name only). */
  current: string | null;
  /** e.g. "Reading text from the picture". */
  message: string | null;
}

/** Rust: `desktop::DocsDone` (event `docs-done`). */
export interface DocsDone {
  job: string;
  summary: DocImportSummary | null;
  /** The imported documents, text trimmed to a preview. */
  documents: Document[];
  /** Files that could not be read, with the reason in words. */
  skipped: SkippedFile[];
  error: ApiError | null;
}

/** Rust: `desktop::SkippedFile`. */
export interface SkippedFile {
  path: string;
  reason: string;
}

/** Rust: `desktop::ContextMode`. */
export type ContextMode = { Around: { n: number } } | { Day: { tz: string } };

/** Rust: `desktop::MessageContext`. Messages oldest first, the anchor among them. */
export interface MessageContext {
  anchor_guid: string;
  chat: Chat | null;
  messages: Message[];
  /** Attachments of the messages above (originals' names, hashes, missing flags). */
  attachments: Attachment[];
}

/** Rust: `desktop::People`: everyone and every conversation in the open case. */
export interface People {
  handles: Handle[];
  chats: Chat[];
}

/** Rust: `desktop::TagInfo`. */
export interface TagInfo {
  tag: string;
  count: number;
  /** True for the built-in family-law presets (SPEC 5.3). */
  preset: boolean;
}

/** Rust: `desktop::ExportSpec`. */
export interface ExportSpec {
  selection: ExhibitSelection;
  document_ids: string[];
  /** e.g. "A". Bates prefix becomes `EX-A-`. */
  exhibit_label: string;
  bates_start: number;
  /** IANA zone used for every printed time. */
  timezone: string;
  include_image_appendix: boolean;
  title: string | null;
  /** Folder to write into; null for `export_preview`. */
  out_dir: string | null;
  /** Copies of the chosen documents with the page numbers the court uses. UI default true. */
  stamped_copies: boolean;
  /** A list of events for Word (.docx). UI default true. */
  chronology_docx: boolean;
  /** A list of events for Excel (.xlsx). UI default true. */
  chronology_xlsx: boolean;
  /** Include her private notes in the list of events. UI default false (the other side will see them). */
  chronology_private_notes: boolean;
  /** Print tag names next to each message and in the other files. UI default false: a tag is her own label (ask her lawyer). */
  print_tag_names: boolean;
  /** Recordings to include (RECORDINGS.md 5.3). */
  recording_ids?: string[];
  /** Copy each chosen recording's audio file into the exhibit. UI default true. */
  include_recording_audio?: boolean;
  /** Print each recording's own title and file name (missing: off). */
  print_recording_titles?: boolean;
}

/** Rust: `desktop::ExportPreview`. */
export interface ExportPreview {
  /** Messages picked by the selection. */
  selected_messages: number;
  /** Messages added as ±N context. */
  context_messages: number;
  /** Places where messages between two included ones are left out. */
  gaps: number;
  documents: number;
  attachments: number;
  first_utc: UtcString | null;
  last_utc: UtcString | null;
  bates_prefix: string;
  /** Plain-words warnings (e.g. "12 pictures were missing from the backup"). */
  warnings: string[];
  /** Recordings included (RECORDINGS.md 5.3). */
  recordings?: number;
  recording_audio_bytes?: number;
}

/** Rust: `desktop::ExportFileKind`. */
export type ExportFileKind =
  | "Pdf"
  | "CustodyJson"
  | "Csv"
  | "Document"
  | "Checksums"
  | "DocumentCopy"
  | "ChronologyDocx"
  | "ChronologyXlsx"
  | "RecordingAudio";

/** Rust: `desktop::ExportedFile`. */
export interface ExportedFile {
  path: string;
  kind: ExportFileKind;
  sha256: Sha256Hex;
  size_bytes: number;
}

/** Rust: `desktop::ExportResult`. */
export interface ExportResult {
  /** The new folder holding every file below. */
  out_dir: string;
  /** Every file in `out_dir`: PDF, custody record, CSV, document copies, SHA256SUMS. */
  files: ExportedFile[];
  bates_first: string;
  bates_last: string;
  page_count: number;
  pdf_sha256: Sha256Hex;
}

/** Rust: `desktop::ExportStage`. */
export type ExportStage = "Gathering" | "Rendering" | "Writing" | "Hashing";

/** Rust: `desktop::ExportProgress` (event `export-progress`). */
export interface ExportProgress {
  job: string;
  stage: ExportStage;
  done: number;
  total: number;
  message: string | null;
}

/** Rust: `desktop::ExportDone` (event `export-done`). */
export interface ExportDone {
  job: string;
  result: ExportResult | null;
  error: ApiError | null;
}

/** Rust: `desktop::LockReason`. */
export type LockReason = "Idle" | "User" | "OvernightDone";

/** Rust: `desktop::Locked` (event `locked`). */
export interface Locked {
  reason: LockReason;
}

/** Rust: `desktop::JobStarted`: what every job command returns. */
export interface JobStarted {
  job: string;
}

// ---------------------------------------------------------------------------
// Records helper (docs/AI-ASSISTANT.md). v1 keeps chats in memory only.
// ---------------------------------------------------------------------------

/** Rust: `desktop::assistant::ModelOption`: one catalog model this computer can use. */
export interface ModelOption {
  /** Catalog id: "gemma4-e4b" or "gemma4-12b". */
  id: string;
  name: string;
  download_bytes: number;
  /** Plain words, e.g. "Works on computers with 16 GB of memory or more." */
  memory_note: string;
  recommended: boolean;
  installed: boolean;
}

/** Rust: `desktop::assistant::DownloadState`: a download in progress. */
export interface DownloadState {
  job: string;
  model_id: string;
  done_bytes: number;
  total_bytes: number;
}

/** Rust: `desktop::assistant::AssistantStatus`. */
export interface AssistantStatus {
  available: boolean;
  /** Plain words when `available` is false. */
  unavailable_reason: string | null;
  /** Plain warning that answers are slow on this computer (it runs on the processor), or null. */
  speed_note?: string | null;
  total_memory_gb: number;
  enabled: boolean;
  notice_acknowledged: boolean;
  options: ModelOption[];
  active_model: string | null;
  download: DownloadState | null;
}

/** Rust: `desktop::assistant::AskRequest`. */
export interface AskRequest {
  question: string;
  chat_guids: string[];
  since: UtcString | null;
  until: UtcString | null;
  tag: string | null;
  /** Starter button id (see `STARTERS` in state/assistant.ts) when the question came from one. */
  starter: string | null;
}

/** Rust: `desktop::assistant::AnswerSource`: what one `[S#]` label points at. */
export interface AnswerSource {
  /** "S12" (no brackets). */
  label: string;
  /** Message GUID or document id: what the timeline selects. */
  item_id: string;
  kind: "message" | "document" | "voice note" | "recording";
  when_utc: UtcString | null;
  who: string;
  excerpt: string;
  /** Recording sources only (RECORDINGS.md 5.1). */
  recording_id?: string | null;
  /** Where the turn starts inside the recording. */
  offset_ms?: number | null;
  /** True when she confirmed who is speaking in that turn. */
  speaker_confirmed?: boolean | null;
  /** Recording sources: the recorded time came from the file's date and she has not checked it. */
  time_unchecked?: boolean | null;
}

/** Rust: `desktop::assistant::AssistantAnswer`: the checked answer. */
export interface AssistantAnswer {
  /** Checked answer text with `[S#]` labels and `**Heading**` lines. */
  text: string;
  sources: AnswerSource[];
  /** Sentences dropped because a label was unknown or a quote was not word for word. */
  removed: string[];
  items_considered: number;
  model_id: string;
  elapsed_ms: number;
  /** True when the safety block applies; the UI shows it at the top. */
  safety: boolean;
}

/** Event `assistant-download-progress`. */
export interface AssistantDownloadProgress {
  job: string;
  done_bytes: number;
  total_bytes: number;
}

/** Event `assistant-download-done`. */
export interface AssistantDownloadDone {
  job: string;
  ok: boolean;
  error?: ApiError | null;
}

/** Event `assistant-token`: raw streamed text. The UI only counts words; it never draws this unchecked text. */
export interface AssistantToken {
  job: string;
  text: string;
}

/** Event `assistant-done`. */
export interface AssistantDone {
  job: string;
  answer?: AssistantAnswer | null;
  error?: ApiError | null;
}

// ---------------------------------------------------------------------------
// Guided path, overnight review, morning review, Patterns (docs/OVERNIGHT.md section 6)
// ---------------------------------------------------------------------------

/** Rust: `desktop::PathStepId`. */
export type PathStepId = "Messages" | "Documents" | "Overnight" | "Review" | "Exhibit";
/** Rust: `desktop::PathStepState`. */
export type PathStepState = "Done" | "Skipped" | "Todo";
/** Rust: `desktop::PathStep`. */
export interface PathStep {
  id: PathStepId;
  number: number;
  state: PathStepState;
  detail: string | null;
}
/** Rust: `desktop::CasePath`. */
export interface CasePath {
  steps: PathStep[];
  next: PathStepId | null;
}

/** Rust: `desktop::OvernightStageId`. */
export type OvernightStageId = "Prepare" | "Documents" | "VoiceNotes" | "Questions" | "Months" | "Assemble";
/** Rust: `desktop::StageState`. */
export type StageState = "Done" | "Now" | "Later" | "Skipped" | "Failed";
/** Rust: `desktop::OvernightStage`. */
export interface OvernightStage {
  id: OvernightStageId;
  /** 1-6. */
  number: number;
  /** Her words: "Listen to voice notes". */
  label: string;
  state: StageState;
  units_done: number;
  units_total: number;
  /** Skip reason, or a result such as "39 of 41 voice notes". */
  note: string | null;
}
/** Rust: `desktop::DurationRange` (seconds). */
export interface DurationRange {
  low_s: number;
  high_s: number;
}
/** Rust: `desktop::NeedId`. */
export type NeedId = "Power" | "Disk" | "Internet" | "OtherApps" | "LidOpen" | "NoShutdown" | "Restart";
/** Rust: `desktop::NeedState`. */
export type NeedState = "Ok" | "NotYet" | "Unknown";
/** Rust: `desktop::OvernightNeed`. */
export interface OvernightNeed {
  id: NeedId;
  label: string;
  state: NeedState;
  hint: string | null;
}
/** Rust: `desktop::OvernightCounts`. */
export interface OvernightCounts {
  messages: number;
  months: number;
  batches: number;
  /** All audio attachments. */
  voice_notes: number;
  voice_notes_to_transcribe: number;
  /** Of those to transcribe, rounded up. */
  voice_minutes: number;
  documents_to_read: number;
  document_pages_to_read: number;
  /** 8, or 0 when the AI helper is unavailable. */
  questions: number;
  /** Recordings (RECORDINGS.md 5.2). */
  recordings?: number;
  recordings_to_listen?: number;
  /** Of those to listen to, rounded up. */
  recording_minutes?: number;
  /** To tell the voices apart, rounded up (equals recording_minutes when the speaker files are here). */
  separate_minutes?: number;
  /** Of those to listen to, how many already hold her "Who is speaking?" choices (RECORDINGS.md 1.2; see Contract changes). */
  recordings_relisten_named?: number;
}
/** Rust: `desktop::ModelKind`. */
export type ModelKind = "Assistant" | "Speech";
/** Rust: `desktop::ModelFileNeed`. */
export interface ModelFileNeed {
  kind: ModelKind;
  id: string;
  name: string;
  bytes: number;
  present: boolean;
}
/** Rust: `desktop::SpeedSource`. */
export type SpeedSource = "SpeedTest" | "Defaults";
/** Rust: `desktop::SpeedProfile` (`case_review::DEFAULT_SPEED` until her speed test). */
export interface SpeedProfile {
  source: SpeedSource;
  measured_utc: UtcString | null;
  s_per_1k_prompt_tokens: number;
  s_per_generated_token: number;
  s_per_audio_minute: number;
  s_per_document_page: number;
  /** Telling voices apart, seconds per audio minute (RECORDINGS.md 5.2). */
  s_per_separate_minute?: number;
  assistant_load_s: number;
  speech_load_s: number;
  threads: number;
}
/** Rust: `desktop::RunState`. */
export type RunState = "Running" | "Paused" | "Stopped" | "Finished" | "Failed";
/** Rust: `desktop::OvernightRunInfo`. */
export interface OvernightRunInfo {
  run_id: string;
  /** "Running" only while a live job runs; otherwise "Stopped". */
  state: RunState;
  stop_reason: string | null;
  started_utc: UtcString;
  updated_utc: UtcString;
  finished_utc: UtcString | null;
  stage: OvernightStageId;
  stage_number: number;
  stage_label: string;
}
/** Rust: `desktop::OvernightPlan` (`overnight_plan`). */
export interface OvernightPlan {
  counts: OvernightCounts;
  /** All 6, "Later" or "Skipped" (with note). */
  stages: OvernightStage[];
  estimate: DurationRange;
  speed: SpeedProfile;
  needs: OvernightNeed[];
  /** Every model the run needs, present or not. */
  downloads: ModelFileNeed[];
  /** Sum of the missing ones. */
  download_bytes: number;
  assistant_available: boolean;
  unavailable_reason: string | null;
  notice_needed: boolean;
  unfinished: OvernightRunInfo | null;
  last_finished: OvernightRunInfo | null;
}
/** Rust: `desktop::PowerStatus` (`power_status`). */
export interface PowerStatus {
  /** null: cannot tell (a desktop PC without a battery reports true). */
  on_ac_power: boolean | null;
  battery_percent: number | null;
  free_disk_bytes: number | null;
  keep_awake_supported: boolean;
  /** Free space on the drive that holds the AI helper files (usually C:). */
  models_free_disk_bytes?: number | null;
  /** Memory free for the AI helper right now (Windows). */
  available_memory_bytes?: number | null;
  /** Windows is waiting to restart for an update (Windows only). */
  restart_pending?: boolean | null;
  /** The laptop uses Modern Standby (closing the lid can sleep it even when told to stay awake). */
  modern_standby?: boolean | null;
}
/** Rust: `desktop::OvernightProgress` (event `overnight-progress`). */
export interface OvernightProgress {
  job: string;
  run_id: string;
  stage: OvernightStageId;
  /** "Listening to voice note 12 of 41". */
  activity: string;
  stages: OvernightStage[];
  time_left: DurationRange | null;
  /** 0..1 of the estimated work; never smaller than in the previous event. */
  fraction: number;
  /** "Your case file will lock itself when this finishes." */
  lock_note: string;
  /** Battery, keep-awake refused. */
  warning: string | null;
}
/** Rust: `desktop::OvernightOutcome`. */
export type OvernightOutcome = "Finished" | "Paused" | "Failed";
/** Rust: `desktop::OvernightDone` (event `overnight-done`). */
export interface OvernightDone {
  job: string;
  run_id: string;
  outcome: OvernightOutcome;
  /** For the done card (Finished only): counts lines in her words. */
  changes: string[];
  stop_reason: string | null;
  error: ApiError | null;
  /** True when the case locks right after this event (Finished). */
  locks_now: boolean;
}
/** Rust: `desktop::OvernightStatus` (`overnight_status`). */
export interface OvernightStatus {
  /** The live overnight job, if one runs. */
  job: string | null;
  /** Its latest progress. */
  progress: OvernightProgress | null;
  /** Newest run (any state). */
  run: OvernightRunInfo | null;
}
/** Event `speed-test-progress`. */
export interface SpeedTestProgress {
  job: string;
  activity: string;
  done: number;
  total: number;
}
/** Event `speed-test-done`. */
export interface SpeedTestDone {
  job: string;
  profile: SpeedProfile | null;
  error: ApiError | null;
}

/** Rust: `case_review::PatternCategoryId`. */
export type PatternCategoryId =
  | "Threats"
  | "Insults"
  | "Controlling"
  | "Monitoring"
  | "ChildrenKeptAway"
  | "ThroughTheChildren"
  | "DenyingTheRecord"
  | "BlameShifting"
  | "AffectionAfterConflict";
/** Rust: `case_review::PatternCategory`. */
export interface PatternCategory {
  id: PatternCategoryId;
  name: string;
  description: string;
  tag: string;
}
/** Rust: `desktop::CandidateState`. */
export type CandidateState = "Pending" | "Kept" | "NotRelevant";
/** Rust: `desktop::PatternCandidate`. */
export interface PatternCandidate {
  /** `${message_guid}|${category}`: stable across runs. */
  id: string;
  category: PatternCategoryId;
  message_guid: string;
  /** Word for word from the message (checked). */
  quote: string;
  sent_utc: UtcString;
  /** "YYYY-MM" in the case time zone. */
  month: string;
  /** Display name of the sender, "You" for her. */
  sender_name: string;
  from_me: boolean;
  chat_name: string | null;
  state: CandidateState;
  decided_utc: UtcString | null;
  /** The quote comes from a voice-note transcript: words as heard, not typed. */
  from_transcript?: boolean;
}
/** Rust: `desktop::PatternDecision`. */
export type PatternDecision = "Keep" | "NotRelevant" | "Undo";

/** Rust: `case_review::PatternMetricsQuery`. */
export interface PatternMetricsQuery {
  /** Default `Settings.late_night_start_hour` (23). */
  late_start_hour: number;
  /** Default `Settings.late_night_end_hour` (5); the window wraps midnight. */
  late_end_hour: number;
  /** Default 5. */
  burst_min_messages: number;
  /** Default 10. */
  burst_window_minutes: number;
  /** Default 3. */
  pressure_min_run: number;
}
/** Rust: `case_review::PersonRef`. */
export interface PersonRef {
  /** "me" for her, else the handle key. */
  key: string;
  name: string;
  is_me: boolean;
}
/** Rust: `case_review::PersonMonth`. */
export interface PersonMonth {
  /** `PersonRef.key`. */
  person: string;
  /** "YYYY-MM", or "all" in totals. */
  month: string;
  messages: number;
  /** Times this person sent >= burst_min_messages within burst_window_minutes. */
  bursts: number;
  /** Messages sent inside the late-night window, in the case time zone. */
  late_night: number;
  /** Runs of >= pressure_min_run messages in a row from this person before the other replied. */
  pressure_runs: number;
  longest_run: number;
  /** Category counts of messages she kept ("Keep this"). Every category present, 0 if none. */
  kept: Record<PatternCategoryId, number>;
  /** Category counts of AI candidates still Pending (not "Not relevant"). */
  candidates: Record<PatternCategoryId, number>;
}
/** Rust: `case_review::PatternMetrics` (`patterns_metrics`). */
export interface PatternMetrics {
  query: PatternMetricsQuery;
  timezone: string;
  /** Her first, then the other people by message count (at most 4; the rest are left out). */
  people: PersonRef[];
  /** Every month from the first to the last message, oldest first, gaps included. */
  months: string[];
  rows: PersonMonth[];
  totals: PersonMonth[];
}

/** Rust: `case_review::ReviewSection`. */
export type ReviewSection = "Answers" | "Months" | "Patterns" | "VoiceNotes" | "Recordings" | "Checks";
/** Rust: `case_review::LookFirst`. */
export interface LookFirst {
  /** "12 messages are worth a look in Patterns". */
  label: string;
  section: ReviewSection;
}
/** Rust: `case_review::ReviewSummary`. */
export interface ReviewSummary {
  /** One sentence, made by code. */
  headline: string;
  /** At most 4 short lines of what was found, made by code from counts. */
  found: string[];
  /** At most 3: safety, patterns pending, things to check, answers. */
  look_first: LookFirst[];
}
/** Rust: `case_review::ReviewAnswer`. */
export interface ReviewAnswer {
  starter_id: string;
  /** The starter's button text. */
  label: string;
  question: string;
  /** Verified text with [S#] labels; every label is in sources. */
  text: string;
  sources: AnswerSource[];
  items_considered: number;
  safety: boolean;
}
/** Rust: `case_review::ReviewNote`. */
export interface ReviewNote {
  /** One sentence with [S#] labels. */
  text: string;
  sources: AnswerSource[];
}
/** Rust: `case_review::ReviewMonth`. */
export interface ReviewMonth {
  /** "2024-03". */
  month: string;
  /** "March 2024". */
  label: string;
  messages: number;
  voice_notes: number;
  /** Empty: "Nothing to note." */
  notes: ReviewNote[];
  /** Pending + Kept for this month. */
  candidates: number;
  safety: boolean;
}
/** Rust: `case_review::ReviewPatterns`. */
export interface ReviewPatterns {
  /** All 9, in table order. */
  categories: PatternCategory[];
  /** Pending first (oldest first), then Kept, then NotRelevant. */
  candidates: PatternCandidate[];
  pending: number;
  kept: number;
  not_relevant: number;
}
/** Rust: `case_review::VoiceNoteItem`. */
export interface VoiceNoteItem {
  message_guid: string;
  attachment_sha256: Sha256Hex;
  sent_utc: UtcString;
  sender_name: string;
  from_me: boolean;
  duration_ms: number;
  /** First 200 characters of the transcript. */
  excerpt: string;
  incomplete: boolean;
}
/** Rust: `case_review::ReviewVoiceNotes`. */
export interface ReviewVoiceNotes {
  transcribed: number;
  minutes: number;
  /** Newest first. */
  items: VoiceNoteItem[];
  /** Transcript::notice() short form, shown once above the list. */
  notice: string;
}
/** Rust: `case_review::CheckKind`. */
export type CheckKind =
  | "VoiceNoteUnreadable"
  | "DocumentUnreadable"
  | "AnswerNotChecked"
  | "MonthNotRead"
  | "StageSkipped"
  | "LinesLeftOut";
/** Rust: `case_review::ReviewCheck`. */
export interface ReviewCheck {
  kind: CheckKind;
  /** "2 voice notes couldn't be listened to". */
  label: string;
  /** Plain words; no codes. */
  detail: string | null;
  /** Opens it in the timeline. */
  message_guid: string | null;
  document_id: string | null;
}
/** Rust: `case_review::MorningReview` (`review_get`). */
export interface MorningReview {
  run_id: string;
  finished_utc: UtcString;
  /** "Standard (Gemma 4 E4B)". */
  model_name: string;
  speech_model_name: string | null;
  /** True when any danger cue was found: the SAFETY BLOCK shows first, unfolded. */
  safety: boolean;
  /** case_assistant::SAFETY_BLOCK. */
  safety_block: string;
  summary: ReviewSummary;
  answers: ReviewAnswer[];
  /** Oldest first. */
  months: ReviewMonth[];
  patterns: ReviewPatterns;
  voice_notes: ReviewVoiceNotes;
  checks: ReviewCheck[];
  /** Shown at the top in small print. */
  ai_notice: string;
  /** "Lines the app could not check were left out: 7." (null when 0) */
  left_out_note: string | null;
  /** Set when the run stopped before every month was read. Shown under the summary. */
  partial: string | null;
  /** Recorded conversations (RECORDINGS.md 5.2). */
  recordings?: ReviewRecordings | null;
}

// ---------------------------------------------------------------------------
// Voice-note transcription (docs/OVERNIGHT.md section 6.2, builder A's commands)
// ---------------------------------------------------------------------------

/** Rust: `desktop::transcription::TranscribeStatus`. */
export interface TranscribeStatus {
  enabled: boolean;
  model_present: boolean;
  /** "Parakeet v3 (25 European languages)". */
  model_name: string;
  download_bytes: number;
  /** Shown in Settings. */
  attribution: string;
  download: DownloadState | null;
  /** 0 when no case is open. */
  voice_notes_total: number;
  voice_notes_transcribed: number;
  /** The files that tell voices apart (RECORDINGS.md 6.1). */
  speakers_present?: boolean;
  speakers_download_bytes?: number;
  speakers_attribution?: string;
  recordings_total?: number;
  recordings_listened?: number;
}
/** Event `transcribe-download-progress`. */
export interface TranscribeDownloadProgress {
  job: string;
  done_bytes: number;
  total_bytes: number;
}
/** Event `transcribe-download-done`. */
export interface TranscribeDownloadDone {
  job: string;
  ok: boolean;
  error: ApiError | null;
}
/** Event `transcribe-progress`. */
export interface TranscribeProgress {
  job: string;
  done: number;
  total: number;
  activity: string;
}
/** Rust: `desktop::transcription::TranscribeFailure`. */
export interface TranscribeFailure {
  message_guid: string;
  sender_name: string;
  sent_utc: UtcString;
  reason: string;
}
/** Event `transcribe-done`. */
export interface TranscribeDone {
  job: string;
  transcribed: number;
  failed: TranscribeFailure[];
  error: ApiError | null;
}
/** Rust: `desktop::transcription::TranscriptSegmentView`. */
export interface TranscriptSegmentView {
  start_ms: number;
  end_ms: number;
  text: string;
}
/** Rust: `desktop::transcription::TranscriptView` (`transcript_get`). */
export interface TranscriptView {
  text: string;
  language: string | null;
  segments: TranscriptSegmentView[];
  incomplete: boolean;
  /** Transcript::notice(): shown beside the text, always. */
  notice: string;
}

// ---------------------------------------------------------------------------
// Recorded conversations (docs/RECORDINGS.md section 6)
// ---------------------------------------------------------------------------

/** Rust: `desktop::recordings::RecordingOrigin`. */
export type RecordingOrigin = "VoiceMemos" | "File";
/** Rust: `desktop::recordings::TimeSourceView`. */
export type TimeSourceView = "VoiceMemos" | "FileHeader" | "FileTag" | "FileName" | "FileDate" | "Unknown";
/** Rust: `desktop::recordings::RecordingState`. */
export type RecordingState = "NotListened" | "Listening" | "Listened" | "NeedsNames" | "Named" | "Failed" | "TooLong";

/** Rust: `desktop::recordings::RecordingSummary`. */
export interface RecordingSummary {
  id: string;
  title: string;
  origin: RecordingOrigin;
  /** Shown time (hers when set). */
  recorded_utc: UtcString | null;
  time_source: TimeSourceView;
  /** "Time read from the file name"; or the losing source when two disagree. */
  time_note: string | null;
  time_set_by_user: boolean;
  /** What the file said. */
  as_read_utc: UtcString | null;
  /** True until she sets or confirms it. */
  needs_time_check: boolean;
  /** "This time is right". */
  time_confirmed: boolean;
  /** RECORDINGS.md 1.5: "Time from Voice Memos" etc. */
  time_source_words: string;
  duration_ms: number | null;
  size_bytes: number;
  sha256: Sha256Hex;
  file_name: string;
  recently_deleted: boolean;
  state: RecordingState;
  /** Every voice is named and none is her (RECORDINGS.md 1.4): she is not one of the voices. */
  not_her_voice?: boolean;
}

/** Rust: `desktop::recordings::FoundRecording` (a Voice Memo in a backup, before import). */
export interface FoundRecording {
  key: string;
  title: string;
  recorded_utc: UtcString | null;
  duration_ms: number | null;
  size_bytes: number;
  recently_deleted: boolean;
  already_in_case: boolean;
}

/** Rust: `desktop::recordings::SourceRecordings` (`source_recordings`). */
export interface SourceRecordings {
  /** Newest first. */
  found: FoundRecording[];
  listed_not_in_backup: number;
  /** Empty-state words of section 1.3 when `found` is empty, else null. */
  empty_note: string | null;
  /** True when the Voice Memos list could not be read (not the same as none on the phone). */
  read_error?: boolean;
}

/** Rust: `desktop::recordings::RecordingImportSummary`. */
export interface RecordingImportSummary {
  added: number;
  already_present: number;
  listed_not_in_backup: number;
}

/** Rust: `desktop::recordings::ClipRange`. */
export interface ClipRange {
  start_ms: number;
  end_ms: number;
}

/** Rust: `desktop::recordings::SpeakerChoiceView`. Externally tagged. */
export type SpeakerChoiceView =
  | "Me"
  | { Person: { handle_key: string; name: string } }
  | { SomeoneElse: { name: string | null } }
  | "NotSure";
/** Rust: `desktop::recordings::SpeakerChoiceInput`. */
export type SpeakerChoiceInput = "Me" | { Person: { handle_key: string } } | { SomeoneElse: { name: string | null } } | "NotSure";

/** Rust: `desktop::recordings::SpeakerSuggestion`. */
export interface SpeakerSuggestion {
  choice: SpeakerChoiceView;
  /** "Looks like you. Right?" */
  words: string;
}

/** Rust: `desktop::recordings::VoiceView`. */
export interface VoiceView {
  voice: number;
  /** "Voice 2" | "You" | "Alex Example" | "Someone else: Coach". */
  label: string;
  speech_ms: number;
  clips: ClipRange[];
  decision: SpeakerChoiceView | null;
  suggestion: SpeakerSuggestion | null;
}

/** Rust: `desktop::recordings::PersonChoice`. */
export interface PersonChoice {
  /** A message handle's key, or `person-<uuid>` for a person she named herself. */
  handle_key: string;
  name: string;
  messages: number;
  /** True for a person she named by typing ("A person in the case..."); her name can be fixed. They come first. */
  typed?: boolean;
  /** On how many recordings a voice is decided as this person ("Fix the name" says how many a new name changes). */
  recordings?: number;
}

/** Rust: `desktop::recordings::NamedPerson`: what typing a name on "Who is speaking?" did. */
export interface NamedPerson {
  /** The card after the choice (unchanged when `existing` is set). */
  card: SpeakerCard;
  /** Someone already in the case has this name: nothing was added or decided; offer this person instead of a twin. */
  existing: PersonChoice | null;
}

/** Rust: `desktop::recordings::SpeakerCard`. */
export interface SpeakerCard {
  recording: RecordingSummary;
  /** Most speech first. */
  voices: VoiceView[];
  /** Most messages first. */
  people: PersonChoice[];
  all_decided: boolean;
  /** false: speaker files missing or one voice. */
  separated: boolean;
}

/** Rust: `desktop::recordings::TurnView`. */
export interface TurnView {
  voice: number;
  label: string;
  confirmed: boolean;
  start_ms: number;
  end_ms: number;
  text: string;
}

/** Rust: `desktop::recordings::RecordingDetail` (`recording_get`). */
export interface RecordingDetail {
  summary: RecordingSummary;
  /** "Voice Memos in the backup of Alex Example's iPhone". */
  sources: string[];
  /** Notice always present. */
  transcript: TranscriptView | null;
  /** Empty until listened to. */
  turns: TurnView[];
  /** RECORDING_EXHIBIT_LINE. */
  exhibit_line: string;
  speakers: SpeakerCard | null;
}

/** Rust: `desktop::recordings::PlaybackMode`. */
export type PlaybackMode = "Original" | "Windows";
/** Rust: `desktop::recordings::PlaybackInfo` (`recording_playback`). */
export interface PlaybackInfo {
  mode: PlaybackMode;
  /** "audio/mp4", "audio/mpeg", "audio/wav", ... */
  mime: string;
  duration_ms: number | null;
  /** Windows mode: 300_000; Original: 0. */
  window_ms: number;
}

/** Event `recordings-add-progress`. */
export interface RecordingsAddProgress {
  job: string;
  done: number;
  total: number;
  current: string | null;
}
/** Event `recordings-add-done`. */
export interface RecordingsAddDone {
  job: string;
  added: RecordingSummary[];
  already_present: number;
  skipped: SkippedFile[];
  needs_time_check: number;
  error: ApiError | null;
}
/** Rust: `desktop::recordings::ListenPhase`. */
export type ListenPhase = "Listening" | "Separating";
/** Event `recordings-listen-progress`. */
export interface RecordingsListenProgress {
  job: string;
  index: number;
  total: number;
  title: string;
  phase: ListenPhase;
  /** Minutes left as a range (low, high). */
  minutes_left: [number, number] | null;
}
/** Rust: `desktop::recordings::ListenFailure`. */
export interface ListenFailure {
  recording_id: string;
  title: string;
  reason: string;
}
/** Event `recordings-listen-done`. */
export interface RecordingsListenDone {
  job: string;
  listened: number;
  separated: number;
  awaiting_names: number;
  failed: ListenFailure[];
  error: ApiError | null;
}

/** Rust: `case_review::RecordingRef`. */
export interface RecordingRef {
  id: string;
  title: string;
  shown_utc: UtcString | null;
  duration_ms: number | null;
}
/** Rust: `case_review::ReviewRecordings` (`MorningReview.recordings`). */
export interface ReviewRecordings {
  listened: number;
  awaiting_names: RecordingRef[];
  failed: RecordingRef[];
}

// ---------------------------------------------------------------------------
// Command and event tables
// ---------------------------------------------------------------------------

/**
 * Every command: argument object (top-level keys are the Rust parameter names, snake_case:
 * the backend uses `#[tauri::command(rename_all = "snake_case")]`) and the result type.
 */
export interface Commands {
  app_state: { args: Record<string, never>; result: AppState };
  acknowledge_disclaimer: { args: Record<string, never>; result: null };
  settings_get: { args: Record<string, never>; result: Settings };
  settings_set: { args: { settings: Settings }; result: Settings };
  activity: { args: Record<string, never>; result: null };
  /** `dir` is the parent folder; the backend makes a new case folder inside it. */
  vault_create: { args: { dir: string; case_name: string; passphrase: string }; result: OpenCase };
  vault_open: { args: { dir: string; passphrase: string }; result: OpenCase };
  vault_lock: { args: Record<string, never>; result: null };
  case_overview: { args: Record<string, never>; result: CaseHome };
  sources_discover: { args: Record<string, never>; result: DiscoveredSources };
  source_open: { args: { spec: SourceSpec; password: string | null }; result: SourceSession };
  source_threads: { args: { session: string }; result: ThreadSummary[] };
  source_close: { args: { session: string }; result: null };
  import_start: { args: { session: string; selection: ImportSelection }; result: JobStarted };
  /** What a WhatsApp "Export chat" file (.zip or .txt) holds, before importing it. */
  chat_export_preview: { args: { path: string }; result: ChatExportInfo };
  /** Imports it as its own record; events `import-progress` / `import-done`. `owner_name` null: she is none of the names. */
  chat_export_import: {
    args: { path: string; owner_name: string | null; time_zone: string | null; date_order: DateOrder | null };
    result: JobStarted;
  };
  documents_import: { args: { paths: string[] }; result: JobStarted };
  /** Asks a running job to stop; its `*-done` event then carries error code `Cancelled`. */
  job_cancel: { args: { job: string }; result: null };
  timeline: { args: { query: TimelineQuery }; result: TimelinePage };
  message_context: { args: { guid: string; mode: ContextMode }; result: MessageContext };
  document_get: { args: { id: string }; result: Document };
  people: { args: Record<string, never>; result: People };
  tags_list: { args: Record<string, never>; result: TagInfo[] };
  /** `guid` is a message GUID or a document id (tags and notes apply to both). */
  tags_for: { args: { guid: string }; result: string[] };
  tag_add: { args: { guid: string; tag: string }; result: boolean };
  tag_remove: { args: { guid: string; tag: string }; result: boolean };
  note_add: { args: { guid: string; body: string }; result: Note };
  notes_for: { args: { guid: string }; result: Note[] };
  /** `date` is RFC 3339 UTC; stored with `DateSource::UserSet`. Returns the updated document. */
  document_set_date: { args: { id: string; date: UtcString }; result: Document };
  export_preview: { args: { spec: ExportSpec }; result: ExportPreview };
  export_run: { args: { spec: ExportSpec }; result: JobStarted };
  vault_verify: { args: Record<string, never>; result: VerifyReport };
  case_wipe: { args: { dir: string; passphrase: string }; result: DestroyReport };
  reveal_in_folder: { args: { path: string }; result: null };
  assistant_status: { args: Record<string, never>; result: AssistantStatus };
  assistant_acknowledge_notice: { args: Record<string, never>; result: null };
  assistant_download: { args: { model_id: string }; result: JobStarted };
  assistant_import_model: { args: { path: string }; result: ModelOption };
  assistant_remove_model: { args: { model_id: string }; result: null };
  assistant_set_active: { args: { model_id: string }; result: null };
  /** Turns the helper off: no active model; files stay until removed. */
  assistant_disable: { args: Record<string, never>; result: null };
  assistant_ask: { args: { request: AskRequest }; result: JobStarted };
  // ---- guided path and the overnight review (docs/OVERNIGHT.md section 6.2)
  path_skip_documents: { args: { skip: boolean }; result: CasePath };
  /** Fast (< 1 s for 10k messages); no model loaded. */
  overnight_plan: { args: Record<string, never>; result: OvernightPlan };
  /** Polled every 30 s by the before card and while running. */
  power_status: { args: Record<string, never>; result: PowerStatus };
  /** The close guard's "Keep it running": the window goes to the taskbar. */
  window_minimize: { args: Record<string, never>; result: null };
  /** The close guard's "Close anyway": the app quits (the case locks first). */
  app_close_anyway: { args: Record<string, never>; result: null };
  /** `fresh: false` continues the unfinished run if any; events `overnight-progress`, `overnight-done`. */
  overnight_start: { args: { fresh: boolean }; result: JobStarted };
  /** Same as `job_cancel(job)`; no-op when none runs. */
  overnight_pause: { args: Record<string, never>; result: null };
  overnight_status: { args: Record<string, never>; result: OvernightStatus };
  /** Events `speed-test-progress`, `speed-test-done`. */
  speed_test_run: { args: Record<string, never>; result: JobStarted };
  /** Newest finished run, or the newest paused/stopped run that finished stage 4 (`partial` set). */
  review_get: { args: Record<string, never>; result: MorningReview | null };
  /** Keep adds the tag; Undo reverts. */
  review_decide: { args: { candidate_id: string; decision: PatternDecision }; result: PatternCandidate };
  /** The full path written. */
  review_save_copy: { args: { dir: string }; result: string };
  /** No AI. */
  patterns_metrics: { args: { query: PatternMetricsQuery }; result: PatternMetrics };
  // ---- voice-note transcription (builder A)
  transcribe_status: { args: Record<string, never>; result: TranscribeStatus };
  /** The Settings switch "Listen to voice notes and recordings". */
  transcribe_enable: { args: { enabled: boolean }; result: TranscribeStatus };
  /** Events `transcribe-download-progress`, `transcribe-download-done`. */
  transcribe_download: { args: Record<string, never>; result: JobStarted };
  /** Folder holding the 4 files. */
  transcribe_import_model: { args: { dir: string }; result: TranscribeStatus };
  transcribe_remove_model: { args: Record<string, never>; result: null };
  /** Events `transcribe-progress`, `transcribe-done`. */
  transcribe_run: { args: Record<string, never>; result: JobStarted };
  transcript_get: { args: { sha256: Sha256Hex }; result: TranscriptView | null };
  // Recorded conversations (RECORDINGS.md 6.2)
  source_recordings: { args: { session: string }; result: SourceRecordings };
  /** Events `recordings-add-progress`, `recordings-add-done`. */
  recordings_add: { args: { paths: string[] }; result: JobStarted };
  recordings_list: { args: Record<string, never>; result: RecordingSummary[] };
  recording_get: { args: { id: string }; result: RecordingDetail };
  /** null clears her time; `confirm: true` (with null) is "This time is right". */
  recording_set_time: { args: { id: string; recorded_utc: UtcString | null; confirm?: boolean }; result: RecordingSummary };
  recording_playback: { args: { id: string; force_windows: boolean }; result: PlaybackInfo };
  /** Raw bytes (Original: the file; Windows: 16 kHz mono WAV of one window). */
  recording_audio: { args: { id: string; window: number }; result: ArrayBuffer };
  /** null = every recording needing it. Events `recordings-listen-progress`, `recordings-listen-done`. */
  recordings_listen: { args: { ids: string[] | null }; result: JobStarted };
  speakers_pending: { args: Record<string, never>; result: SpeakerCard[] };
  speaker_card: { args: { recording_id: string }; result: SpeakerCard };
  /** `choice: null` undoes. */
  speaker_decide: {
    args: { recording_id: string; voice: number; choice: SpeakerChoiceInput | null; via_suggestion: boolean };
    result: SpeakerCard;
  };
  /** "A person in the case...": adds the typed person and decides the voice as them, or offers back someone who already has that name. */
  speaker_name_person: { args: { recording_id: string; voice: number; name: string }; result: NamedPerson };
  /** Fixes the name of a person she named herself (audited). */
  person_rename: { args: { handle_key: string; name: string }; result: PersonChoice };
  /** Undo right after "Add <name>": takes the person she just added out of the case when nothing names them (audited). */
  person_remove: { args: { recording_id: string; handle_key: string }; result: SpeakerCard };
}

/** Event `close-requested`: the words for the close guard's card. */
export interface CloseRequested {
  message: string;
}

/** Every event the backend emits, by name. */
export interface Events {
  "import-progress": ImportProgress;
  "import-done": ImportDone;
  "docs-progress": DocsProgress;
  "docs-done": DocsDone;
  "export-progress": ExportProgress;
  "export-done": ExportDone;
  locked: Locked;
  "assistant-download-progress": AssistantDownloadProgress;
  "assistant-download-done": AssistantDownloadDone;
  "assistant-token": AssistantToken;
  "assistant-done": AssistantDone;
  "overnight-progress": OvernightProgress;
  "overnight-done": OvernightDone;
  "speed-test-progress": SpeedTestProgress;
  "speed-test-done": SpeedTestDone;
  "transcribe-download-progress": TranscribeDownloadProgress;
  "transcribe-download-done": TranscribeDownloadDone;
  "transcribe-progress": TranscribeProgress;
  "transcribe-done": TranscribeDone;
  "recordings-add-progress": RecordingsAddProgress;
  "recordings-add-done": RecordingsAddDone;
  "recordings-listen-progress": RecordingsListenProgress;
  "recordings-listen-done": RecordingsListenDone;
  /** The window's X (or Alt+F4) was pressed while a long job runs: ask before closing. */
  "close-requested": CloseRequested;
}

export type CommandName = keyof Commands;
export type EventName = keyof Events;
