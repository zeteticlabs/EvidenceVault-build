//! Turns a [`TranscriptInput`] into the plain data the Typst template lays out.
//!
//! All wording, time formatting and lookups happen here in Rust. The result is serialized
//! to JSON and read by the template with `json()`, so no case text is ever parsed as Typst.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use vault_core::model::{
    Attachment, Chat, DateSource, DeviceInfo, Document, DocumentKind, ExtractionRecord, Handle,
    Message, Service, SourceKind, TapbackKind, TextMethod,
};

use crate::exhibit::{PacketMessage, PacketRole, TaggedPacket, clean_tags};
use crate::{ExportRequest, TranscriptInput};

/// Longest reply-to quote, in characters.
const REPLY_SNIPPET_CHARS: usize = 160;
/// Thumbnail box, in points.
const THUMB_MAX_W: f64 = 187.0;
const THUMB_MAX_H: f64 = 158.0;
/// Full-size appendix image box, in points (US Letter minus margins and caption room).
const FULL_MAX_W: f64 = 489.0;
const FULL_MAX_H: f64 = 520.0;

// ---------------------------------------------------------------------------------------
// Shared helpers (also used by the CSV and chain-of-custody writers)
// ---------------------------------------------------------------------------------------

/// Message indexes in transcript order: `sent_utc`, then `source_rowid`, then input order.
pub(crate) fn sorted_order(messages: &[Message]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..messages.len()).collect();
    order.sort_by(|&a, &b| {
        let (ma, mb) = (&messages[a], &messages[b]);
        (ma.sent_utc, ma.source_rowid, a).cmp(&(mb.sent_utc, mb.source_rowid, b))
    });
    order
}

/// Attachment references (`A-1`, `A-2`, ...) in order of first appearance in the
/// transcript, then any attachments no message points at, in input order.
/// Returns indexes into `input.attachments` with their reference.
pub(crate) fn attachment_refs(input: &TranscriptInput, order: &[usize]) -> Vec<(usize, String)> {
    let by_guid: HashMap<&str, usize> = input
        .attachments
        .iter()
        .enumerate()
        .map(|(i, a)| (a.guid.as_str(), i))
        .collect();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut push = |i: usize, out: &mut Vec<(usize, String)>| {
        if seen.insert(i) {
            out.push((i, format!("A-{}", out.len() + 1)));
        }
    };
    for &mi in order {
        for guid in &input.messages[mi].attachment_guids {
            if let Some(&ai) = by_guid.get(guid.as_str()) {
                push(ai, &mut out);
            }
        }
    }
    for i in 0..input.attachments.len() {
        push(i, &mut out);
    }
    out
}

/// Local time with zone abbreviation, e.g. `Mon Mar 3, 2025 2:14:05 PM PST`.
pub(crate) fn fmt_local(at: DateTime<Utc>, tz: Tz) -> String {
    at.with_timezone(&tz)
        .format("%a %b %-d, %Y %-I:%M:%S %p %Z")
        .to_string()
}

/// UTC time, e.g. `2025-03-03 22:14:05 UTC`.
pub(crate) fn fmt_utc(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// Local and UTC together, for status lines.
fn fmt_both(at: DateTime<Utc>, tz: Tz) -> String {
    format!("{} ({})", fmt_local(at, tz), fmt_utc(at))
}

/// Display name of a service.
pub(crate) fn service_name(service: &Service) -> String {
    match service {
        Service::IMessage => "iMessage".into(),
        Service::Sms => "SMS".into(),
        Service::Rcs => "RCS".into(),
        Service::WhatsApp => "WhatsApp".into(),
        Service::Other(s) => s.clone(),
    }
}

/// Shown in the name slot for a handle without a contact name. Neutral on purpose: when no
/// contacts database was read, the person may well be in the owner's contacts.
pub(crate) const NO_CONTACT_NAME: &str = "No contact name";

/// Key prefix the ingest gives a sender the source database does not identify, followed by
/// the row's `handle_id` (`ingest_imessage::UNKNOWN_SENDER_KEY_PREFIX`). Such handles have an
/// empty raw id.
const UNKNOWN_SENDER_KEY_PREFIX: &str = "unknown-handle-";

/// Name for a sender the source does not identify.
fn unrecorded_sender(key: &str) -> String {
    match key.strip_prefix(UNKNOWN_SENDER_KEY_PREFIX) {
        Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => {
            format!("Sender not recorded in the source (handle_id {id})")
        }
        _ => "Sender not recorded in the source".to_string(),
    }
}

/// Lookup of handles by key, with the owner label (and number) for `None`.
pub(crate) struct People<'a> {
    handles: HashMap<&'a str, &'a Handle>,
    owner: &'a str,
    owner_handle: Option<&'a str>,
}

impl<'a> People<'a> {
    pub(crate) fn new(input: &'a TranscriptInput) -> Self {
        let owner = if input.owner_label.trim().is_empty() {
            "Device owner"
        } else {
            input.owner_label.as_str()
        };
        Self {
            handles: input.handles.iter().map(|h| (h.key.as_str(), h)).collect(),
            owner,
            owner_handle: input
                .owner_handle
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty()),
        }
    }

    /// `(name, raw handle)` of a sender. The owner is shown with the owner's number when
    /// it is known; a handle without a contact name is shown by its raw id; a handle with
    /// no raw id (the source did not record the sender) gets no handle at all.
    pub(crate) fn sender(&self, key: Option<&str>, is_from_me: bool) -> (String, Option<String>) {
        if is_from_me {
            return (
                self.owner.to_string(),
                self.owner_handle.map(str::to_string),
            );
        }
        match key {
            None => ("Unknown sender".to_string(), None),
            Some(key) => match self.handles.get(key) {
                Some(h) => {
                    let raw = Some(h.raw.clone()).filter(|r| !r.trim().is_empty());
                    match h.display_name.as_deref().filter(|n| !n.trim().is_empty()) {
                        Some(name) => (name.to_string(), raw),
                        None if raw.is_none() => (unrecorded_sender(key), None),
                        None => (NO_CONTACT_NAME.to_string(), raw),
                    }
                }
                None if key.starts_with(UNKNOWN_SENDER_KEY_PREFIX) => {
                    (unrecorded_sender(key), None)
                }
                None => (NO_CONTACT_NAME.to_string(), Some(key.to_string())),
            },
        }
    }

    /// The shortest way to name a participant: contact name, else raw id.
    fn short_name(&self, key: &str) -> String {
        match self.sender(Some(key), false) {
            (name, Some(raw)) if name == NO_CONTACT_NAME => raw,
            (name, _) => name,
        }
    }

    /// One line naming a person: `Alex Example (+15550101)` or the owner label.
    pub(crate) fn label(&self, key: Option<&str>) -> String {
        match self.sender(key, key.is_none()) {
            (name, Some(raw)) => format!("{name} ({raw})"),
            (name, None) => name,
        }
    }
}

/// File size in words, e.g. `2.1 MB (2,203,456 bytes)`.
fn fmt_size(bytes: u64) -> String {
    let mut grouped = String::new();
    let digits = bytes.to_string();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let b = bytes as f64;
    if bytes >= 1_000_000 {
        format!("{:.1} MB ({grouped} bytes)", b / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1} KB ({grouped} bytes)", b / 1_000.0)
    } else {
        format!("{grouped} bytes")
    }
}

fn short_hash(hash: &str) -> String {
    let head: String = hash.chars().take(16).collect();
    format!("{head}…")
}

/// Truncates to `max` characters, adding an ellipsis.
fn snippet(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

fn chat_title(chat: &Chat, people: &People) -> String {
    match chat
        .display_name
        .as_deref()
        .filter(|n| !n.trim().is_empty())
    {
        Some(name) => name.to_string(),
        None => {
            let names: Vec<String> = chat
                .participants
                .iter()
                .map(|p| people.short_name(p))
                .collect();
            if names.is_empty() {
                "Conversation".to_string()
            } else {
                format!("Conversation with {}", names.join(", "))
            }
        }
    }
}

/// Plain words for a tapback kind.
fn tapback_words(kind: &TapbackKind) -> String {
    match kind {
        TapbackKind::Love => "Loved".into(),
        TapbackKind::Like => "Liked".into(),
        TapbackKind::Dislike => "Disliked".into(),
        TapbackKind::Laugh => "Laughed at".into(),
        TapbackKind::Emphasize => "Emphasized".into(),
        TapbackKind::Question => "Questioned".into(),
        TapbackKind::Emoji(e) => {
            let points: Vec<String> = e.chars().map(|c| format!("U+{:04X}", c as u32)).collect();
            format!("Reacted with emoji {e} ({})", points.join(" "))
        }
        TapbackKind::Sticker => "Reacted with a sticker".into(),
        TapbackKind::Other(s) => format!("Reacted ({s})"),
    }
}

/// Plain words for a document kind.
pub(crate) fn document_kind_words(kind: &DocumentKind) -> String {
    match kind {
        DocumentKind::Pdf => "PDF".into(),
        DocumentKind::Email => "Email".into(),
        DocumentKind::Image => "Image".into(),
        DocumentKind::Text => "Text file".into(),
        DocumentKind::Markdown => "Markdown file".into(),
        DocumentKind::Csv => "CSV file".into(),
        DocumentKind::Docx => "Word document (DOCX)".into(),
        DocumentKind::Other(s) if !s.trim().is_empty() => s.clone(),
        DocumentKind::Other(_) => "Other file".into(),
    }
}

/// Where a document's date came from, in words.
pub(crate) fn date_source_words(source: &DateSource) -> &'static str {
    match source {
        DateSource::EmailHeader => "from the email's Date header",
        DateSource::PdfMetadata => "from the PDF's own metadata",
        DateSource::Exif => "from the photo's metadata (EXIF date taken)",
        DateSource::DetectedInText => "found written in the document's text",
        DateSource::FileModified => {
            "the file's last-modified time on the computer it was imported from"
        }
        DateSource::UserSet => "set by hand in iOS Evidence Vault",
    }
}

/// A document's date and where it came from, e.g. `Mon Mar 3, 2025 2:14:00 PM PST
/// (2025-03-03 22:14:00 UTC), from the email's Date header`. A date found in the text has no
/// time of day, so only its calendar date is printed: ingest-docs stores it as noon in the
/// import's time zone, so it is read back as a calendar date in the exhibit's zone (the UTC
/// date would be a day early east of UTC+12).
pub(crate) fn document_date_line(doc: &Document, tz: Tz) -> String {
    match (doc.document_date_utc, &doc.date_source) {
        (Some(t), Some(DateSource::DetectedInText)) => format!(
            "{}, {} (a calendar date, no time of day)",
            t.with_timezone(&tz).date_naive().format("%B %-d, %Y"),
            date_source_words(&DateSource::DetectedInText)
        ),
        (Some(t), Some(source)) => format!("{}, {}", fmt_both(t, tz), date_source_words(source)),
        (Some(t), None) => format!("{} (source of the date not recorded)", fmt_both(t, tz)),
        (None, _) => "No date found in the document".to_string(),
    }
}

/// How a document's text was obtained, in words.
fn text_method_words(method: &TextMethod) -> String {
    match method {
        TextMethod::Embedded => "Text taken from the file itself".into(),
        TextMethod::Ocr { engine } => format!("Text recognized from the image ({engine})"),
        TextMethod::None => "No text could be read from it".into(),
    }
}

/// "… 42 messages not included …", naming the conversation when the exhibit has several.
fn gap_words(count: u64, chat: Option<&str>) -> String {
    let noun = if count == 1 { "message" } else { "messages" };
    match chat {
        Some(chat) => format!("… {count} {noun} of {chat} not included …"),
        None => format!("… {count} {noun} not included …"),
    }
}

// ---------------------------------------------------------------------------------------
// View model
// ---------------------------------------------------------------------------------------

/// A label/value row on the cover page.
#[derive(Serialize)]
pub(crate) struct Row {
    k: String,
    v: String,
    mono: bool,
}

fn row(k: &str, v: impl Into<String>) -> Row {
    Row {
        k: k.to_string(),
        v: v.into(),
        mono: false,
    }
}

fn mono_row(k: &str, v: impl Into<String>) -> Row {
    Row {
        k: k.to_string(),
        v: v.into(),
        mono: true,
    }
}

#[derive(Serialize)]
pub(crate) struct Meta {
    case_name: String,
    exhibit_heading: String,
    doc_title: String,
    tool: String,
    bates_prefix: String,
    bates_start: u64,
    bates_digits: u8,
}

#[derive(Serialize)]
pub(crate) struct SourceFileView {
    path: String,
    size: String,
    sha256: String,
}

#[derive(Serialize)]
pub(crate) struct RecordView {
    heading: String,
    rows: Vec<Row>,
    files: Vec<SourceFileView>,
    notes: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct ChatView {
    rows: Vec<Row>,
}

#[derive(Serialize)]
pub(crate) struct DocumentView {
    reference: String,
    title: String,
    line: String,
    date: String,
    text_method: String,
    email: Option<String>,
    sha256: String,
}

#[derive(Serialize)]
pub(crate) struct Cover {
    title: String,
    context_note: Option<String>,
    case_rows: Vec<Row>,
    packet_rows: Vec<Row>,
    records: Vec<RecordView>,
    count_rows: Vec<Row>,
    chats: Vec<ChatView>,
    documents: Vec<DocumentView>,
    method: Vec<String>,
    pdf_hash_note: String,
}

#[derive(Serialize)]
pub(crate) struct EditView {
    when: String,
    text: String,
}

#[derive(Serialize)]
pub(crate) struct ReplyView {
    header: String,
    snippet: String,
}

#[derive(Serialize)]
pub(crate) struct ThumbView {
    path: String,
    w: f64,
    h: f64,
}

#[derive(Serialize)]
pub(crate) struct AttachmentLine {
    reference: String,
    line: String,
    hash: String,
    status: String,
    thumb: Option<ThumbView>,
    transcript: Option<TranscriptBlock>,
}

/// A voice note's machine transcript, printed under its attachment.
#[derive(Serialize)]
pub(crate) struct TranscriptBlock {
    /// [`crate::TRANSCRIPT_EXHIBIT_LINE`].
    heading: String,
    /// `Transcript::notice()`.
    notice: String,
    lines: Vec<TranscriptLineView>,
}

#[derive(Serialize)]
pub(crate) struct TranscriptLineView {
    /// Time into the recording, `m:ss` (empty when the engine gave no timing).
    at: String,
    text: String,
}

/// `m:ss` (or `h:mm:ss`) of a time into a recording.
pub(crate) fn clock(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The transcript block for an attachment, when the input holds a transcript of its bytes.
pub(crate) fn transcript_block(
    input: &TranscriptInput,
    att: &Attachment,
) -> Option<TranscriptBlock> {
    let t = input.transcripts.get(att.sha256.as_ref()?)?;
    let mut lines: Vec<TranscriptLineView> = t
        .segments
        .iter()
        .filter(|s| !s.text.trim().is_empty())
        .map(|s| TranscriptLineView {
            at: clock(s.start_ms),
            text: s.text.trim().to_string(),
        })
        .collect();
    if lines.is_empty() {
        lines.push(TranscriptLineView {
            at: String::new(),
            text: if t.text.trim().is_empty() {
                "(No speech was recognised in this recording.)".to_string()
            } else {
                t.text.trim().to_string()
            },
        });
    }
    Some(TranscriptBlock {
        heading: crate::TRANSCRIPT_EXHIBIT_LINE.to_string(),
        notice: t.notice(),
        lines,
    })
}

#[derive(Serialize)]
pub(crate) struct MessageView {
    idx: usize,
    from_me: bool,
    sender_name: String,
    sender_handle: Option<String>,
    direction: String,
    when: String,
    subject: Option<String>,
    text: Option<String>,
    unsent: Option<String>,
    deleted: Option<String>,
    edited: Option<String>,
    edits: Vec<EditView>,
    unshown: Option<String>,
    reply: Option<ReplyView>,
    tapbacks: Vec<String>,
    attachments: Vec<AttachmentLine>,
    status: String,
    /// `selected` or `context` in a packet; `none` otherwise.
    role: &'static str,
    /// Tags of a selected packet message, in one line.
    tags: Option<String>,
    gap_before: Option<String>,
    gap_after: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct DayView {
    /// The gap row before the day's first message, printed above the day header.
    gap_before: Option<String>,
    header: String,
    messages: Vec<MessageView>,
}

#[derive(Serialize)]
pub(crate) struct IndexEntry {
    reference: String,
    title: String,
    details: String,
    sha256: String,
    status: String,
}

#[derive(Serialize)]
pub(crate) struct FullImage {
    caption: String,
    path: String,
    w: f64,
    h: f64,
}

/// The whole document as data.
#[derive(Serialize)]
pub(crate) struct DocView {
    meta: Meta,
    cover: Cover,
    days: Vec<DayView>,
    attachment_index: Vec<IndexEntry>,
    images: Vec<FullImage>,
    recordings: Vec<crate::RecordingView>,
}

/// An image the PDF can show: its virtual path and pixel size (after EXIF rotation).
#[derive(Clone, Debug)]
pub(crate) struct ImageFile {
    pub(crate) path: String,
    pub(crate) width_px: u32,
    pub(crate) height_px: u32,
}

/// Per-attachment facts gathered before layout (blob loading happens in `pdf.rs`).
#[derive(Clone, Debug)]
pub(crate) struct AttachmentFacts {
    pub(crate) reference: String,
    pub(crate) image: Option<ImageFile>,
    pub(crate) status: String,
}

pub(crate) fn fit(w_px: u32, h_px: u32, max_w: f64, max_h: f64) -> (f64, f64) {
    let (w, h) = (f64::from(w_px.max(1)), f64::from(h_px.max(1)));
    let scale = (max_w / w).min(max_h / h);
    // Two decimals keep the JSON stable and short.
    let round = |x: f64| (x * 100.0).round() / 100.0;
    (round(w * scale), round(h * scale))
}

/// GUID prefix of messages read from a WhatsApp chat export file (`ingest-whatsapp`).
const CHAT_EXPORT_GUID_PREFIX: &str = "whatsapp:export:";

/// True for a message read from a WhatsApp chat export file: its `source_rowid` is a line
/// number in a text file, not a database row.
fn from_chat_export(msg: &Message) -> bool {
    msg.guid.starts_with(CHAT_EXPORT_GUID_PREFIX)
}

fn kind_words(kind: &SourceKind) -> String {
    match kind {
        SourceKind::IosBackup { encrypted: true } => "iPhone backup (encrypted)".into(),
        SourceKind::IosBackup { encrypted: false } => "iPhone backup (not encrypted)".into(),
        SourceKind::MacMessagesDb => "Mac Messages database (chat.db)".into(),
        SourceKind::RawMessagesDb => "Messages database file".into(),
        SourceKind::ImportedFiles => "Documents added by hand".into(),
        SourceKind::RecordingFiles => "Recording files added by hand".into(),
        SourceKind::WhatsAppChatExport => "WhatsApp chat export file (text written by WhatsApp; \
             it can be edited after export, so it is weaker than a phone backup)"
            .into(),
    }
}

fn device_rows(device: &DeviceInfo, tz: Tz) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(v) = &device.device_name {
        rows.push(row("Device name", v.clone()));
    }
    if let Some(v) = &device.product_type {
        rows.push(row("Device model", v.clone()));
    }
    match (&device.ios_version, &device.build_version) {
        (Some(v), Some(b)) => rows.push(row("iOS version", format!("{v} (build {b})"))),
        (Some(v), None) => rows.push(row("iOS version", v.clone())),
        (None, Some(b)) => rows.push(row("iOS build", b.clone())),
        (None, None) => {}
    }
    if let Some(v) = &device.serial_number {
        rows.push(mono_row("Serial number", v.clone()));
    }
    if let Some(v) = &device.udid {
        rows.push(mono_row("UDID", v.clone()));
    }
    if let Some(v) = &device.phone_number {
        rows.push(mono_row("Phone number", v.clone()));
    }
    if let Some(v) = device.last_backup_utc {
        rows.push(row("Last backup", fmt_both(v, tz)));
    }
    rows
}

/// True for an iOS `AddressBook.sqlitedb` or macOS `AddressBook-v22.abcddb` path.
fn is_address_book(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.to_ascii_lowercase().starts_with("addressbook")
}

fn record_view(n: usize, total: usize, rec: &ExtractionRecord, tz: Tz) -> RecordView {
    let heading = if total > 1 {
        format!("Extraction record {n} of {total}")
    } else {
        "Extraction record".to_string()
    };
    let mut rows = vec![
        mono_row("Record ID", rec.id.clone()),
        row(
            "Extraction tool",
            format!("{} {}", rec.tool_name, rec.tool_version),
        ),
        row("Extracted at", fmt_both(rec.extracted_at_utc, tz)),
        row("Source type", kind_words(&rec.source_kind)),
        mono_row("Source path", rec.source_path.clone()),
    ];
    if let Some(h) = &rec.host {
        rows.push(row("Computer", h.clone()));
    }
    if let Some(s) = &rec.selection {
        rows.push(row("Import selection", s.clone()));
    }
    let book = rec
        .source_files
        .iter()
        .find(|f| is_address_book(&f.logical_path));
    rows.push(row(
        "Contacts database",
        match book {
            Some(f) => format!("Read: {}", f.logical_path),
            None => "None read in this extraction; people are shown by phone number or email \
                     without contact names"
                .to_string(),
        },
    ));
    match &rec.device {
        Some(device) => rows.extend(device_rows(device, tz)),
        None => rows.push(row("Device", "Not recorded")),
    }
    let files = rec
        .source_files
        .iter()
        .map(|f| SourceFileView {
            path: f.logical_path.clone(),
            size: fmt_size(f.size_bytes),
            sha256: f.sha256.0.clone(),
        })
        .collect();
    RecordView {
        heading,
        rows,
        files,
        notes: rec.notes.clone(),
    }
}

fn attachment_line(att: &Attachment) -> String {
    let name = att
        .transfer_name
        .clone()
        .or_else(|| {
            att.device_path
                .as_deref()
                .and_then(|p| p.rsplit('/').next())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "(no file name)".to_string());
    let kind = att
        .mime_type
        .clone()
        .or_else(|| att.uti.clone())
        .unwrap_or_else(|| "type not recorded".to_string());
    match att.size_bytes {
        Some(size) => format!("{name} · {kind} · {}", fmt_size(size)),
        None => format!("{name} · {kind}"),
    }
}

/// True for characters that are drawn as a glyph (not spacing, controls, joiners or
/// variation selectors, which have no glyph of their own).
pub(crate) fn needs_glyph(c: char) -> bool {
    !(c.is_control()
        || c.is_whitespace()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E0FFF}'
        ))
}

/// The text of a message the PDF lays out: subject, current text and earlier versions.
pub(crate) fn message_texts(msg: &Message) -> impl Iterator<Item = &str> {
    msg.subject
        .as_deref()
        .into_iter()
        .chain(msg.text.as_deref())
        .chain(msg.edit_history.iter().filter_map(|v| v.text.as_deref()))
}

/// How often each character no font can draw appears in a message's text.
pub(crate) fn unshown_in(msg: &Message, unshown: &BTreeSet<char>) -> BTreeMap<char, usize> {
    let mut counts = BTreeMap::new();
    if unshown.is_empty() {
        return counts;
    }
    for text in message_texts(msg) {
        for c in text.chars().filter(|c| unshown.contains(c)) {
            *counts.entry(c).or_insert(0) += 1;
        }
    }
    counts
}

/// The line printed under a message whose text has characters no font can draw.
fn unshown_line(counts: &BTreeMap<char, usize>) -> Option<String> {
    const LISTED: usize = 12;
    if counts.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = counts
        .iter()
        .take(LISTED)
        .map(|(c, n)| format!("U+{:04X} ×{n}", *c as u32))
        .collect();
    if counts.len() > LISTED {
        parts.push(format!("and {} more", counts.len() - LISTED));
    }
    Some(format!(
        "Characters not shown (no font in this PDF can draw them; they may appear as blank \
         boxes above): {}. The text as stored is kept in messages.csv.",
        parts.join(", ")
    ))
}

/// What the exhibit adds to the transcript, for [`build`].
pub(crate) struct ExhibitParts<'a> {
    /// The packet, when the exhibit is one.
    pub(crate) packet: Option<&'a TaggedPacket>,
    /// Packet facts by message GUID.
    pub(crate) by_guid: &'a HashMap<&'a str, &'a PacketMessage>,
    /// Documents listed on the cover.
    pub(crate) documents: &'a [Document],
    /// Recorded conversations, after the messages.
    pub(crate) recordings: &'a [crate::RecordingExhibit],
    /// True when some message text is drawn with the bundled emoji font.
    pub(crate) emoji_used: bool,
}

/// Document references `D-1`, `D-2`, ... in the given order.
pub(crate) fn document_reference(index: usize) -> String {
    format!("D-{}", index + 1)
}

fn document_view(index: usize, doc: &Document, tz: Tz) -> DocumentView {
    let mut parts = vec![doc.original_name.clone(), document_kind_words(&doc.kind)];
    if let Some(pages) = doc.page_count {
        parts.push(if pages == 1 {
            "1 page".to_string()
        } else {
            format!("{pages} pages")
        });
    }
    parts.push(fmt_size(doc.size_bytes));
    let email = doc.email.as_ref().and_then(|e| {
        let mut bits = Vec::new();
        if let Some(from) = e.from.as_deref().filter(|f| !f.trim().is_empty()) {
            bits.push(format!("From {from}"));
        }
        if !e.to.is_empty() {
            bits.push(format!("to {}", e.to.join(", ")));
        }
        if !e.cc.is_empty() {
            bits.push(format!("cc {}", e.cc.join(", ")));
        }
        if !e.attachment_names.is_empty() {
            bits.push(format!(
                "attachments named: {}",
                e.attachment_names.join(", ")
            ));
        }
        (!bits.is_empty()).then(|| bits.join("; "))
    });
    DocumentView {
        reference: document_reference(index),
        title: if doc.title.trim().is_empty() {
            doc.original_name.clone()
        } else {
            doc.title.clone()
        },
        line: parts.join(" · "),
        date: document_date_line(doc, tz),
        text_method: text_method_words(&doc.text_method),
        email,
        sha256: doc.sha256.0.clone(),
    }
}

/// The ±N rule and packet counts for the cover.
fn packet_rows(packet: &TaggedPacket, input: &TranscriptInput) -> Vec<Row> {
    let shown: HashSet<&str> = input.messages.iter().map(|m| m.guid.as_str()).collect();
    let in_packet = || {
        packet
            .messages
            .iter()
            .filter(|pm| shown.contains(pm.guid.as_str()))
    };
    let selected = in_packet()
        .filter(|pm| pm.role == PacketRole::Selected)
        .count();
    let context = in_packet()
        .filter(|pm| pm.role == PacketRole::Context)
        .count();
    let omitted: u64 = in_packet()
        .map(|pm| pm.omitted_before.saturating_add(pm.omitted_after))
        .fold(0, u64::saturating_add);
    let tags = clean_tags(&packet.selected_by_tags);
    let chosen = if tags.is_empty() {
        "Messages chosen one by one".to_string()
    } else {
        format!("Messages tagged {}", tags.join(", "))
    };
    let show = if tags.is_empty() {
        ""
    } else {
        " and show their tags"
    };
    let n = packet.context_messages;
    let context_rule = match n {
        0 => "No context messages were added around them.".to_string(),
        1 => "Each is shown with the 1 message before it and the 1 message after it from the \
              same conversation, where there is one, marked “Context” and printed in lighter \
              type."
            .to_string(),
        n => format!(
            "Each is shown with up to {n} messages before it and {n} after it from the same \
             conversation, marked “Context” and printed in lighter type."
        ),
    };
    vec![
        row("Exhibit type", "Tagged exhibit packet"),
        row(
            "Selection rule",
            format!(
                "{chosen} are marked “Selected”{show}. {context_rule} \
                 Where messages of the conversation are left out, a row reads \
                 “… N messages not included …”."
            ),
        ),
        row(
            "Context",
            format!("±{n} {}", if n == 1 { "message" } else { "messages" }),
        ),
        row(
            "In this packet",
            format!(
                "{selected} selected · {context} context · {omitted} left out between or \
                 around them"
            ),
        ),
    ]
}

/// Builds the document data. `facts` is indexed like `input.attachments`; `unshown` holds
/// every character of the message text that no available font can draw.
pub(crate) fn build(
    input: &TranscriptInput,
    req: &ExportRequest,
    order: &[usize],
    facts: &[Option<AttachmentFacts>],
    unshown: &BTreeSet<char>,
    parts: &ExhibitParts<'_>,
) -> DocView {
    let tz = req.timezone;
    let people = People::new(input);
    let att_index: HashMap<&str, usize> = input
        .attachments
        .iter()
        .enumerate()
        .map(|(i, a)| (a.guid.as_str(), i))
        .collect();
    let msg_index: HashMap<&str, usize> = input
        .messages
        .iter()
        .enumerate()
        .map(|(i, m)| (m.guid.as_str(), i))
        .collect();
    let chats: HashMap<&str, &Chat> = input.chats.iter().map(|c| (c.guid.as_str(), c)).collect();
    let show_chat = input.chats.len() > 1;

    // ---- days and messages
    let mut days: Vec<DayView> = Vec::new();
    let mut current_day = None;
    for (pos, &mi) in order.iter().enumerate() {
        let msg = &input.messages[mi];
        let local_day = msg.sent_utc.with_timezone(&tz).date_naive();
        if current_day != Some(local_day) {
            current_day = Some(local_day);
            days.push(DayView {
                gap_before: None,
                header: local_day.format("%A, %B %-d, %Y").to_string(),
                messages: Vec::new(),
            });
        }
        let view = message_view(
            pos,
            msg,
            input,
            req,
            &people,
            &att_index,
            &msg_index,
            &chats,
            show_chat,
            facts,
            unshown,
            parts.by_guid.get(msg.guid.as_str()).copied(),
        );
        let mut view = view;
        if let Some(day) = days.last_mut() {
            if day.messages.is_empty() {
                day.gap_before = view.gap_before.take();
            }
            day.messages.push(view);
        }
    }

    // ---- attachment index and image appendix, in reference order
    let mut refs: Vec<(usize, &AttachmentFacts)> = facts
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.as_ref().map(|f| (i, f)))
        .collect();
    refs.sort_by_key(|(_, f)| {
        f.reference
            .trim_start_matches("A-")
            .parse::<usize>()
            .unwrap_or(usize::MAX)
    });
    let attachment_index = refs
        .iter()
        .map(|&(i, f)| {
            let att = &input.attachments[i];
            let owner = msg_index
                .get(att.message_guid.as_str())
                .map(|&mi| {
                    let m = &input.messages[mi];
                    format!(
                        "Sent with the message of {} by {}",
                        fmt_local(m.sent_utc, tz),
                        people.sender(m.sender.as_deref(), m.is_from_me).0
                    )
                })
                .unwrap_or_else(|| "Its message is not in this export".to_string());
            IndexEntry {
                reference: f.reference.clone(),
                title: attachment_line(att),
                details: owner,
                sha256: att
                    .sha256
                    .as_ref()
                    .map(|h| h.0.clone())
                    .unwrap_or_else(|| "No hash: the file was not extracted".to_string()),
                status: f.status.clone(),
            }
        })
        .collect();
    let images = if req.include_image_appendix {
        refs.iter()
            .filter_map(|&(i, f)| {
                let img = f.image.as_ref()?;
                let (w, h) = fit(img.width_px, img.height_px, FULL_MAX_W, FULL_MAX_H);
                Some(FullImage {
                    caption: format!(
                        "{} — {}",
                        f.reference,
                        attachment_line(&input.attachments[i])
                    ),
                    path: img.path.clone(),
                    w,
                    h,
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    // ---- cover
    let title = req
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Message transcript".to_string());
    let mut case_rows = vec![
        row("Case", req.case_name.clone()),
        row("Exhibit", req.exhibit_label.clone()),
        row(
            "Exported at",
            format!(
                "{} ({})",
                fmt_local(req.exported_at_utc, tz),
                fmt_utc(req.exported_at_utc)
            ),
        ),
        row(
            "Time zone",
            format!(
                "{} — local times carry the zone abbreviation; UTC is shown alongside",
                tz.name()
            ),
        ),
        row(
            "Export tool",
            format!("{} {}", req.tool_name, req.tool_version),
        ),
        row(
            "Device owner",
            match people.sender(None, true) {
                (name, Some(handle)) => format!("{name} ({handle})"),
                (name, None) => format!(
                    "{name}; the source does not record the owner's phone number or Apple ID"
                ),
            },
        ),
    ];
    if let Some(selection) = req
        .export_selection
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        case_rows.push(row("Exported selection", selection.to_string()));
    }
    let export_count = input
        .messages
        .iter()
        .filter(|m| from_chat_export(m))
        .count();
    if export_count > 0 {
        case_rows.insert(
            2,
            row(
                "Weaker source",
                format!(
                    "{export_count} of the {} messages come from a WhatsApp chat export file: \
                     text WhatsApp wrote, which can be edited after export, so it is weaker \
                     evidence than a phone backup. The time zone and date order used to read \
                     it are in its extraction record.",
                    input.messages.len()
                ),
            ),
        );
    }
    let total_records = input.records.len();
    let records = input
        .records
        .iter()
        .enumerate()
        .map(|(i, r)| record_view(i + 1, total_records, r, tz))
        .collect();

    let missing = input.attachments.iter().filter(|a| a.missing).count();
    let shown = facts.iter().flatten().filter(|f| f.image.is_some()).count();
    let unsent_count = input
        .messages
        .iter()
        .filter(|m| m.unsent || m.unsent_parts > 0)
        .count();
    let deleted_count = input.messages.iter().filter(|m| m.recently_deleted).count();
    let mut count_rows = vec![
        row("Messages", input.messages.len().to_string()),
        row(
            "Attachments",
            format!(
                "{} listed · {} not in source · {} image(s) shown",
                input.attachments.len(),
                missing,
                shown
            ),
        ),
        row("Conversations", input.chats.len().to_string()),
    ];
    if unsent_count > 0 {
        count_rows.push(row(
            "Unsent",
            format!("{unsent_count} message(s) unsent, wholly or in part, by their sender"),
        ));
    }
    if deleted_count > 0 {
        count_rows.push(row(
            "Recently Deleted",
            format!(
                "{deleted_count} message(s) deleted by the device owner and recovered from \
                 Recently Deleted"
            ),
        ));
    }
    if !parts.documents.is_empty() {
        count_rows.push(row("Documents", parts.documents.len().to_string()));
    }
    if let (Some(&first), Some(&last)) = (order.first(), order.last()) {
        let (f, l) = (&input.messages[first], &input.messages[last]);
        count_rows.push(row("First message", fmt_both(f.sent_utc, tz)));
        count_rows.push(row("Last message", fmt_both(l.sent_utc, tz)));
    }
    let chats_view = input
        .chats
        .iter()
        .map(|c| {
            let mut rows = vec![
                row("Conversation", chat_title(c, &people)),
                mono_row("Chat GUID", c.guid.clone()),
                row("Service", service_name(&c.service)),
                row("Group chat", if c.is_group { "Yes" } else { "No" }),
            ];
            for p in &c.participants {
                rows.push(row("Participant", people.label(Some(p))));
            }
            ChatView { rows }
        })
        .collect();

    let tools: BTreeSet<String> = input
        .records
        .iter()
        .map(|r| format!("{} {}", r.tool_name, r.tool_version))
        .collect();
    let tools = if tools.is_empty() {
        format!("{} {}", req.tool_name, req.tool_version)
    } else {
        tools.into_iter().collect::<Vec<_>>().join(", ")
    };
    let mut method = vec![
        format!(
            "The messages were read by {tools} from the source listed in each extraction \
             record, opened read-only. The SHA-256 digests of the source files were computed \
             when they were read and are listed above."
        ),
        format!(
            "{} Message text is laid out as stored, without editing. Times are stored in UTC \
             and shown in {} with UTC alongside.",
            if export_count == 0 {
                "Each entry reproduces one message as stored on the device, identified by its \
                 source database row and GUID."
            } else if export_count == input.messages.len() {
                "Each entry reproduces one message as written in the chat export file, \
                 identified by its line in that file and a GUID."
            } else {
                "Each entry from a phone or computer database reproduces one message as stored \
                 on the device, identified by its source database row and GUID; each entry \
                 from a chat export file, by its line in that file."
            },
            tz.name()
        ),
        "Attachment SHA-256 digests are of the bytes as extracted from the source; each \
         image shown was checked against its digest before being placed in this document. \
         Attachments the source names but does not contain are marked “File not in source”."
            .to_string(),
    ];
    if export_count > 0 {
        method.push(
            "Some messages come from a WhatsApp chat export file: text WhatsApp wrote when the \
             chat was exported, not the phone's own database. Its text can be edited after \
             export, and it records times without a time zone, so they were read in the zone \
             and date order stated in its extraction record."
                .to_string(),
        );
    }
    if unsent_count > 0 {
        method.push(
            "When a sender unsends a message, the device no longer keeps its text. Such an \
             entry records that it was unsent and, where the source records it, when."
                .to_string(),
        );
    }
    if deleted_count > 0 {
        method.push(
            "Entries marked “recovered from Recently Deleted” had been deleted on the device by \
             its owner but were still held in the Messages “Recently Deleted” folder when the \
             source was read. They are reproduced as stored, with the deletion time where the \
             source records it."
                .to_string(),
        );
    }
    if parts.packet.is_some() {
        method.push(
            "This exhibit is a packet: only the messages listed in it are reproduced. Each \
             keeps its own source row and GUID, and every run of left-out messages is counted \
             in place, so the packet can be checked against the full conversation."
                .to_string(),
        );
    }
    if !parts.documents.is_empty() {
        method.push(
            "Each document listed is identified by the SHA-256 digest of its original bytes as \
             imported, so any copy can be checked against this list. Its date is shown with \
             where that date came from."
                .to_string(),
        );
    }
    if parts.emoji_used {
        method.push(
            "Emoji are drawn with the bundled monochrome Noto Emoji font, so they look \
             different from the colour emoji on a phone; the characters are the same as \
             stored."
                .to_string(),
        );
    }
    method.push(format!(
        "This PDF was produced by {} {}. Every page carries the case name, the exhibit \
         label, a Bates number and its page number.",
        req.tool_name, req.tool_version
    ));
    let documents = parts
        .documents
        .iter()
        .enumerate()
        .map(|(i, d)| document_view(i, d, tz))
        .collect();

    DocView {
        meta: Meta {
            case_name: req.case_name.clone(),
            exhibit_heading: format!("Exhibit {}", req.exhibit_label),
            doc_title: format!("{} — Exhibit {}", req.case_name, req.exhibit_label),
            tool: format!("{} {}", req.tool_name, req.tool_version),
            bates_prefix: req.bates_prefix.clone(),
            bates_start: req.bates_start,
            bates_digits: req.bates_digits,
        },
        cover: Cover {
            title,
            context_note: req.context_note.clone().filter(|n| !n.trim().is_empty()),
            case_rows,
            packet_rows: parts
                .packet
                .map(|p| packet_rows(p, input))
                .unwrap_or_default(),
            records,
            count_rows,
            chats: chats_view,
            documents,
            method,
            pdf_hash_note: "The SHA-256 of this PDF file is recorded in the companion file \
                            chain-of-custody.json, written at the same time as this PDF. \
                            A file cannot contain its own hash."
                .to_string(),
        },
        days,
        attachment_index,
        images,
        recordings: parts
            .recordings
            .iter()
            .enumerate()
            .map(|(i, r)| crate::recording_view(r, i + 1, tz))
            .collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn message_view(
    pos: usize,
    msg: &Message,
    input: &TranscriptInput,
    req: &ExportRequest,
    people: &People,
    att_index: &HashMap<&str, usize>,
    msg_index: &HashMap<&str, usize>,
    chats: &HashMap<&str, &Chat>,
    show_chat: bool,
    facts: &[Option<AttachmentFacts>],
    unshown: &BTreeSet<char>,
    packet: Option<&PacketMessage>,
) -> MessageView {
    let tz = req.timezone;
    let (sender_name, mut sender_handle) = people.sender(msg.sender.as_deref(), msg.is_from_me);
    if msg.is_from_me && sender_handle.is_none() {
        sender_handle = Some("number not recorded".to_string());
    }
    let chat = msg.chat_guid.as_deref().and_then(|g| chats.get(g));

    let mut when = format!(
        "{}  ·  {}  ·  {}",
        fmt_local(msg.sent_utc, tz),
        fmt_utc(msg.sent_utc),
        service_name(&msg.service)
    );
    if let Some(chat) = chat.filter(|_| show_chat) {
        when.push_str("  ·  ");
        when.push_str(&chat_title(chat, people));
    }

    let mut status = vec![
        format!("M-{:05}", pos + 1),
        if from_chat_export(msg) {
            format!("line {} of the chat export", msg.source_rowid)
        } else {
            format!("source row {}", msg.source_rowid)
        },
    ];
    // Whose action a delivered / read time records depends on the direction.
    let group = chat.is_some_and(|c| c.is_group);
    if let Some(t) = msg.delivered_utc {
        status.push(if msg.is_from_me {
            format!("Delivered to recipient {}", fmt_local(t, tz))
        } else {
            format!("Delivered to this device {}", fmt_local(t, tz))
        });
    }
    if let Some(t) = msg.read_utc {
        status.push(match (msg.is_from_me, group) {
            (true, false) => format!("Read by recipient {}", fmt_local(t, tz)),
            (true, true) => format!(
                "Read receipt {} (the source does not record which participant)",
                fmt_local(t, tz)
            ),
            (false, _) => format!("Read by device owner {}", fmt_local(t, tz)),
        });
    }

    let unsent_when = match msg.unsent_utc {
        Some(t) => format!(" at {}", fmt_both(t, tz)),
        None => " (the source does not record when)".to_string(),
    };
    let unsent = if msg.unsent {
        Some(format!("Unsent by the sender{unsent_when}."))
    } else if msg.unsent_parts > 0 {
        Some(format!(
            "{} part(s) of this message were unsent by the sender{unsent_when}.",
            msg.unsent_parts
        ))
    } else {
        None
    };
    let deleted = msg.recently_deleted.then(|| match msg.deleted_utc {
        Some(t) => format!(
            "Deleted by the device owner on {}; recovered from Recently Deleted.",
            fmt_both(t, tz)
        ),
        None => "Deleted by the device owner (the source does not record when); recovered \
                 from Recently Deleted."
            .to_string(),
    });

    let edited = if msg.edited_utc.is_some() || !msg.edit_history.is_empty() {
        Some(match msg.edited_utc {
            Some(t) => format!("Edited {}", fmt_both(t, tz)),
            None => "Edited (time not recorded)".to_string(),
        })
    } else {
        None
    };
    let edits = msg
        .edit_history
        .iter()
        .enumerate()
        .map(|(i, v)| EditView {
            when: format!(
                "Version {}: {}",
                i + 1,
                v.at_utc
                    .map(|t| fmt_both(t, tz))
                    .unwrap_or_else(|| "time not recorded".to_string())
            ),
            text: v.text.clone().unwrap_or_else(|| "(no text)".to_string()),
        })
        .collect();

    let reply = msg.reply_to_guid.as_deref().map(|guid| {
        match msg_index.get(guid).map(|&i| &input.messages[i]) {
            Some(target) => {
                let who = people.sender(target.sender.as_deref(), target.is_from_me).0;
                let text = match target.text.as_deref() {
                    Some(t) if !t.trim().is_empty() => snippet(t, REPLY_SNIPPET_CHARS),
                    _ if !target.attachment_guids.is_empty() => "(attachment)".to_string(),
                    _ => "(no text)".to_string(),
                };
                ReplyView {
                    header: format!("In reply to {who}, {}", fmt_local(target.sent_utc, tz)),
                    snippet: text,
                }
            }
            None => ReplyView {
                header: if packet.is_some() {
                    "In reply to a message left out of this packet".to_string()
                } else {
                    "In reply to a message not included in this export".to_string()
                },
                snippet: format!("GUID {guid}"),
            },
        }
    });

    let tapbacks = msg
        .tapbacks
        .iter()
        .map(|t| {
            let mut line = format!(
                "{} by {}, {}",
                tapback_words(&t.kind),
                people.label(t.from.as_deref()),
                fmt_local(t.at_utc, tz)
            );
            if t.removed {
                line.push_str(" (reaction removed)");
            }
            line
        })
        .collect();

    let attachments = msg
        .attachment_guids
        .iter()
        .map(|guid| match att_index.get(guid.as_str()) {
            Some(&ai) => {
                let att = &input.attachments[ai];
                let f = facts.get(ai).and_then(|f| f.as_ref());
                AttachmentLine {
                    reference: f.map(|f| f.reference.clone()).unwrap_or_default(),
                    line: attachment_line(att),
                    hash: att
                        .sha256
                        .as_ref()
                        .map(|h| {
                            format!("SHA-256 {} (full digest in Appendix A)", short_hash(&h.0))
                        })
                        .unwrap_or_else(|| "No SHA-256: the file was not extracted".to_string()),
                    status: f.map(|f| f.status.clone()).unwrap_or_default(),
                    thumb: f.and_then(|f| f.image.as_ref()).map(|img| {
                        let (w, h) = fit(img.width_px, img.height_px, THUMB_MAX_W, THUMB_MAX_H);
                        ThumbView {
                            path: img.path.clone(),
                            w,
                            h,
                        }
                    }),
                    transcript: transcript_block(input, att),
                }
            }
            None => AttachmentLine {
                reference: String::new(),
                line: "Attachment record not in this export".to_string(),
                hash: format!("GUID {guid}"),
                status: String::new(),
                thumb: None,
                transcript: None,
            },
        })
        .collect();

    let gap_chat = chat.filter(|_| show_chat).map(|c| chat_title(c, people));
    let gap = |n: u64| (n > 0).then(|| gap_words(n, gap_chat.as_deref()));
    let role = match packet.map(|p| p.role) {
        Some(PacketRole::Selected) => "selected",
        Some(PacketRole::Context) => "context",
        None => "none",
    };
    let tags = packet
        .filter(|p| p.role == PacketRole::Selected)
        .map(|p| clean_tags(&p.tags))
        .filter(|t| !t.is_empty())
        .map(|t| format!("Tags: {}", t.join(" · ")));

    MessageView {
        idx: pos,
        from_me: msg.is_from_me,
        sender_name,
        sender_handle,
        direction: if msg.is_from_me {
            "Sent".to_string()
        } else {
            "Received".to_string()
        },
        when,
        subject: msg.subject.clone().filter(|s| !s.is_empty()),
        text: msg.text.clone().filter(|t| !t.is_empty()),
        unsent,
        deleted,
        edited,
        edits,
        unshown: unshown_line(&unshown_in(msg, unshown)),
        reply,
        tapbacks,
        attachments,
        status: status.join("  ·  "),
        role,
        tags,
        gap_before: packet.and_then(|p| gap(p.omitted_before)),
        gap_after: packet.and_then(|p| gap(p.omitted_after)),
    }
}
