//! Court-ready exports of a message transcript.
//!
//! - [`render_transcript_pdf`] lays out a Bates-numbered PDF exhibit with a
//!   Chain-of-Custody & SHA-256 Verification Certificate as its cover page. Typst is
//!   embedded as a library; fonts come only from `typst-assets` (plus any font bytes the
//!   caller passes in), never from the system.
//! - [`chain_of_custody_json`] builds the companion `chain-of-custody.json`, which carries
//!   the PDF's own SHA-256 (a file cannot contain its own hash).
//! - [`write_csv`] writes one row per message for e-discovery review.
//! - [`render_exhibit_pdf`], [`exhibit_custody_json`] and [`write_exhibit_csv`] do the same for
//!   an exhibit with [`ExhibitExtras`]: a tagged-exhibit packet ([`TaggedPacket`]) and the
//!   documents listed with it.
//!
//! Voice notes: when [`TranscriptInput::transcripts`] holds a machine transcript of an audio
//! attachment, the PDF prints it under that attachment, headed by
//! [`TRANSCRIPT_EXHIBIT_LINE`] and the transcript's own notice (`Transcript::notice()`), and
//! the custody JSON lists it under `transcripts`; the chronology adds it after the attachment,
//! marked as machine-made. Transcripts are never mixed into the message text or the CSV.
//!
//! Emoji are drawn with the bundled monochrome Noto Emoji font (SIL Open Font License 1.1,
//! `fonts/` in this crate), so they show as glyphs instead of empty boxes.
//!
//! # Filling a [`TaggedPacket`] from `vault-core`
//!
//! The desktop backend turns the result of `Vault::select_for_exhibit` (a list of messages,
//! each selected or context, with gaps) into a packet like this:
//!
//! - `TaggedPacket::context_messages` = the selection's ±N; `selected_by_tags` = the tags the
//!   selection asked for (empty for hand-picked messages).
//! - One [`PacketMessage`] per selected item: `guid` = the message GUID; `role` =
//!   [`PacketRole::Selected`] or [`PacketRole::Context`]; `tags` = the message's tags (from
//!   the item, or `Vault::tags_for`); `omitted_before` = the number of messages of the same
//!   chat left out between the previous item of that chat (or the start of the chat) and this
//!   one; `omitted_after` = the messages of the chat left out after the chat's last item
//!   (zero on every other item).
//! - `TranscriptInput::messages` must hold every packet message (the full `Message` rows,
//!   e.g. from `Vault::messages`), with their attachments, chats, handles and records, exactly
//!   as for a transcript export. Messages in the input but not in the packet are left out.
//!
//! Documents go in [`ExhibitExtras::documents`] as `vault_core::Document` values (from
//! `Vault::documents`), in the order they should be numbered `D-1`, `D-2`, ...
//!
//! Message content never becomes Typst markup: the template is fixed, and every piece of
//! case data reaches it as a JSON virtual file read with `json()`, so user text is only ever
//! a string value laid out literally.

mod chronology;
mod csv_export;
mod custody;
mod doc_copies;
mod exhibit;
mod pdf;
mod recordings;
mod stamp;
mod view;
mod world;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod doc_outputs_tests;

#[cfg(test)]
mod transcripts_tests;

#[cfg(test)]
mod recordings_tests;

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use vault_core::Transcript;
use vault_core::model::{
    Attachment, Chat, ExtractionRecord, Handle, Message, MessageExtraction, Sha256Hex,
};

pub use chronology::{
    ChronologyRow, ItemAnnotations, chronology_file_names, chronology_rows, write_chronology_docx,
    write_chronology_xlsx,
};
pub use csv_export::{CSV_HEADER, EXHIBIT_CSV_HEADER, write_csv, write_exhibit_csv};
pub use custody::{
    CUSTODY_FORMAT, CUSTODY_FORMAT_VERSION, chain_of_custody_json, exhibit_custody_json,
};
pub use doc_copies::{
    CopyMethod, DocumentCopies, DocumentCopy, DocumentOriginal, document_copies_folder,
    document_copies_json, make_document_copies, write_document_copies,
};
pub use exhibit::{ExhibitExtras, PacketMessage, PacketRole, TaggedPacket};
pub use pdf::{render_exhibit_pdf, render_transcript_pdf};
pub use recordings::{
    NEUTRAL_RECORDING_TITLE, NOT_CHECKED_LINE, RECORDING_EXHIBIT_LINE, RecordingExhibit,
    RecordingLineView, RecordingView, STALE_SPEAKERS_LINE, recording_audio_name,
    recording_chronology_text, recording_custody_json, recording_source_words,
    recording_time_words, recording_view, speaker_key,
};

/// The bundled monochrome Noto Emoji font file (variable weight, version 3.002, SIL Open Font
/// License 1.1; the license text is `fonts/OFL.txt` in this crate). It is always available to
/// the PDF; it is exposed so callers can record or reuse it.
pub const EMOJI_FONT_TTF: &[u8] = world::EMOJI_FONT;

/// Name printed as the export tool when the caller does not set one.
pub const DEFAULT_TOOL_NAME: &str = "iOS Evidence Vault";

/// Printed above every machine transcript in an exhibit, before `Transcript::notice()`.
pub const TRANSCRIPT_EXHIBIT_LINE: &str = "Machine-made transcript: check it against the audio.";

/// Version of this crate, printed as the export tool version by default.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Errors from the export engine.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// The request itself is unusable (for example, a Bates width of zero).
    #[error("invalid export request: {0}")]
    InvalidRequest(String),
    /// Typst could not lay out the document. The text lists Typst's own messages.
    #[error("PDF layout failed: {0}")]
    Layout(String),
    /// Typst laid out the document but could not write the PDF.
    #[error("PDF writing failed: {0}")]
    Pdf(String),
    /// Writing the CSV failed.
    #[error("CSV writing failed: {0}")]
    Csv(#[from] csv::Error),
    /// Writing the chronology spreadsheet or Word file failed.
    #[error("chronology writing failed: {0}")]
    Chronology(String),
    /// Any other I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, ExportError>;

/// How the exhibit is labelled, numbered and timed.
#[derive(Clone, Debug)]
pub struct ExportRequest {
    /// Case name printed in every page header, e.g. `In re Marriage of Example`.
    pub case_name: String,
    /// Exhibit label, e.g. `A`.
    pub exhibit_label: String,
    /// Bates prefix, e.g. `EX-A-`.
    pub bates_prefix: String,
    /// Bates number of the first page (the cover page).
    pub bates_start: u64,
    /// Zero-padded width of the Bates number, e.g. 4 gives `EX-A-0001`.
    pub bates_digits: u8,
    /// Time zone used for every local time in the PDF and CSV (UTC is always shown too).
    pub timezone: Tz,
    /// Optional title under the certificate heading, e.g. `Messages with Alex Example`.
    pub title: Option<String>,
    /// Optional short note printed on the cover page (why this range was exported).
    pub context_note: Option<String>,
    /// What this exhibit was cut to (people, chats, time window), in words. Printed on the
    /// cover as "Exported selection" and written to the custody JSON. Each extraction
    /// record's own selection describes the import, not the exhibit.
    pub export_selection: Option<String>,
    /// Add an appendix with every available image at full page width.
    pub include_image_appendix: bool,
    /// The moment of export. Same input and same export time give identical PDF bytes.
    pub exported_at_utc: DateTime<Utc>,
    /// Export tool name printed on the certificate.
    pub tool_name: String,
    /// Export tool version printed on the certificate.
    pub tool_version: String,
    /// Extra font files (TTF/OTF bytes) for scripts the bundled fonts lack, such as Arabic
    /// or CJK (emoji are covered by the bundled Noto Emoji). They are searched after the bundled fonts. System fonts are never used.
    pub extra_fonts: Vec<Vec<u8>>,
    /// Also make Bates-stamped copies of the exhibit's documents
    /// ([`make_document_copies`]). The originals are always copied untouched as well.
    pub include_document_copies: bool,
    /// Put private notes in the chronology ([`chronology_rows`]). Off by default: private
    /// notes are the user's own and never leave the vault unless this is set.
    pub include_private_notes: bool,
}

impl ExportRequest {
    /// A request with the usual defaults: Bates prefix `EX-<label>-`, starting at 1, four
    /// digits, no title or note, no image appendix, this crate as the export tool.
    pub fn new(
        case_name: impl Into<String>,
        exhibit_label: impl Into<String>,
        timezone: Tz,
        exported_at_utc: DateTime<Utc>,
    ) -> Self {
        let exhibit_label = exhibit_label.into();
        Self {
            case_name: case_name.into(),
            bates_prefix: format!("EX-{exhibit_label}-"),
            exhibit_label,
            bates_start: 1,
            bates_digits: 4,
            timezone,
            title: None,
            context_note: None,
            export_selection: None,
            include_image_appendix: false,
            exported_at_utc,
            tool_name: DEFAULT_TOOL_NAME.to_string(),
            tool_version: ENGINE_VERSION.to_string(),
            extra_fonts: Vec::new(),
            include_document_copies: true,
            include_private_notes: false,
        }
    }

    /// The Bates label of absolute number `number`, with this request's prefix and width.
    pub fn bates_label_for(&self, number: u64) -> String {
        format!(
            "{}{:0width$}",
            self.bates_prefix,
            number,
            width = usize::from(self.bates_digits)
        )
    }

    /// The Bates label of the page with 1-based physical number `page`.
    pub fn bates_label(&self, page: u32) -> String {
        let number = self
            .bates_start
            .saturating_add(u64::from(page))
            .saturating_sub(1);
        format!(
            "{}{:0width$}",
            self.bates_prefix,
            number,
            width = usize::from(self.bates_digits)
        )
    }

    /// Checks the fields the layout depends on.
    pub fn validate(&self) -> Result<()> {
        if self.case_name.trim().is_empty() {
            return Err(ExportError::InvalidRequest("case name is empty".into()));
        }
        if self.exhibit_label.trim().is_empty() {
            return Err(ExportError::InvalidRequest("exhibit label is empty".into()));
        }
        if !(1..=12).contains(&self.bates_digits) {
            return Err(ExportError::InvalidRequest(
                "Bates digits must be between 1 and 12".into(),
            ));
        }
        // Typst integers are i64; keep well inside that range.
        if self.bates_start > 1_000_000_000_000_000 {
            return Err(ExportError::InvalidRequest(
                "Bates start number is too large".into(),
            ));
        }
        Ok(())
    }
}

/// Everything one transcript export shows.
#[derive(Clone, Debug, Default)]
pub struct TranscriptInput {
    /// Chain-of-custody records of every extraction the messages came from.
    pub records: Vec<ExtractionRecord>,
    /// Every handle the messages, chats or tapbacks refer to.
    pub handles: Vec<Handle>,
    /// Conversations covered by the export.
    pub chats: Vec<Chat>,
    /// Messages, sorted by `sent_utc` then `source_rowid` (the engine sorts again to be sure).
    pub messages: Vec<Message>,
    /// Attachments of those messages.
    pub attachments: Vec<Attachment>,
    /// How the device owner is named, e.g. `Device owner`.
    pub owner_label: String,
    /// The device owner's phone number or Apple ID, shown beside the owner label on every
    /// message the owner sent. `None` when the source does not record it (the PDF then says
    /// so). [`owner_number`] derives it from the extraction records.
    pub owner_handle: Option<String>,
    /// Attachments whose bytes the vault refused or could not read, by `Attachment::guid`,
    /// with the reason in words. The PDF and custody JSON show the reason instead of an
    /// image or a "stored" status.
    pub attachment_problems: BTreeMap<String, String>,
    /// Machine transcripts of audio attachments (voice notes), keyed by the audio's SHA-256
    /// (from `Vault::transcript_for`). Each is printed under every attachment with those
    /// bytes, after [`TRANSCRIPT_EXHIBIT_LINE`] and its notice, and recorded in the custody
    /// JSON. Transcripts of audio not in the exhibit are ignored.
    pub transcripts: BTreeMap<Sha256Hex, Transcript>,
}

impl TranscriptInput {
    /// Wraps one extraction, naming the owner `Device owner`.
    pub fn from_extraction(extraction: MessageExtraction) -> Self {
        let owner_handle = owner_number(std::slice::from_ref(&extraction.record));
        Self {
            owner_handle,
            attachment_problems: BTreeMap::new(),
            transcripts: BTreeMap::new(),
            records: vec![extraction.record],
            handles: extraction.handles,
            chats: extraction.chats,
            messages: extraction.messages,
            attachments: extraction.attachments,
            owner_label: "Device owner".to_string(),
        }
    }
}

/// The machine transcripts the vault holds for these attachments' bytes (voice notes), keyed
/// by SHA-256, ready for [`TranscriptInput::transcripts`]. Attachments without a transcript
/// (pictures, untranscribed audio) are simply not in the map.
pub fn transcripts_from_vault(
    vault: &vault_core::Vault,
    attachments: &[Attachment],
) -> vault_core::VaultResult<BTreeMap<Sha256Hex, Transcript>> {
    let mut out = BTreeMap::new();
    for sha in attachments.iter().filter_map(|a| a.sha256.as_ref()) {
        if out.contains_key(sha) {
            continue;
        }
        if let Some(t) = vault.transcript_for(sha)? {
            out.insert(sha.clone(), t);
        }
    }
    Ok(out)
}

/// The device owner's phone number when every record names the same one (from the backup's
/// device details); `None` when any record lacks it (a Mac `chat.db`) or they disagree.
pub fn owner_number(records: &[ExtractionRecord]) -> Option<String> {
    let mut found: Option<&str> = None;
    for r in records {
        let number = r
            .device
            .as_ref()
            .and_then(|d| d.phone_number.as_deref())
            .map(str::trim)
            .filter(|n| !n.is_empty())?;
        match found {
            Some(f) if f != number => return None,
            _ => found = Some(number),
        }
    }
    found.map(str::to_string)
}

/// What happened to one attachment in the PDF.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentOutcome {
    /// `Attachment::guid`.
    pub guid: String,
    /// Reference printed in the PDF, e.g. `A-3`.
    pub reference: String,
    /// True when the image (or its rendition) is shown in the PDF.
    pub image_shown: bool,
    /// SHA-256 of the bytes shown, when an image is shown (the original or its rendition).
    pub shown_sha256: Option<Sha256Hex>,
    /// Plain-words status, e.g. `File not in source`.
    pub status: String,
}

/// A finished PDF exhibit.
#[derive(Clone, Debug)]
pub struct RenderedPdf {
    /// The PDF file bytes.
    pub bytes: Vec<u8>,
    /// Number of pages, cover included.
    pub page_count: u32,
    /// Bates label of the first page (the cover).
    pub bates_first: String,
    /// Bates label of the last page.
    pub bates_last: String,
    /// SHA-256 of `bytes`.
    pub sha256: Sha256Hex,
    /// Bates label of the page each message starts on, by `Message::guid`.
    pub message_bates: BTreeMap<String, String>,
    /// One entry per attachment, in reference order.
    pub attachments: Vec<AttachmentOutcome>,
    /// Messages with characters none of the PDF's fonts can draw (emoji, scripts the
    /// bundled fonts lack). Each such message carries a line in the PDF listing them.
    pub messages_with_unshown_characters: usize,
}
