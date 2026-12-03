//! Small helpers shared by the backup and chat-export readers.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use ingest_imessage::IngestOptions;
use vault_core::{ExtractionRecord, HashedFile};

/// Collects warnings for the record, keeping at most [`NoteLog::PER_KIND`] lines per kind and
/// a count of the rest.
#[derive(Default)]
pub(crate) struct NoteLog {
    notes: Vec<String>,
    counts: BTreeMap<&'static str, usize>,
}

impl NoteLog {
    const PER_KIND: usize = 25;

    pub(crate) fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    pub(crate) fn warn(&mut self, kind: &'static str, text: String) {
        let count = self.counts.entry(kind).or_default();
        *count += 1;
        if *count <= Self::PER_KIND {
            self.notes.push(text);
        }
    }

    pub(crate) fn finish(mut self) -> Vec<String> {
        for (kind, count) in &self.counts {
            if *count > Self::PER_KIND {
                self.notes.push(format!(
                    "... and {} more: {kind} ({count} in total)",
                    count - Self::PER_KIND
                ));
            }
        }
        self.notes
    }
}

/// Adds hashes to the record unless an entry with the same digest is already there.
pub(crate) fn add_source_files(record: &mut ExtractionRecord, hashes: &[HashedFile]) {
    for hashed in hashes {
        if !record
            .source_files
            .iter()
            .any(|f| f.sha256 == hashed.sha256)
        {
            record.source_files.push(hashed.clone());
        }
    }
}

/// True when `at` lies in the options' half-open `since..until` range.
pub(crate) fn in_range(options: &IngestOptions, at: DateTime<Utc>) -> bool {
    options.since.is_none_or(|since| at >= since) && options.until.is_none_or(|until| at < until)
}

/// The selection in words, for the extraction record.
pub(crate) fn describe(options: &IngestOptions) -> String {
    let mut parts = Vec::new();
    if !options.chat_guids.is_empty() {
        parts.push(format!("chats: {}", options.chat_guids.join(", ")));
    }
    if !options.handles.is_empty() {
        parts.push(format!("people: {}", options.handles.join(", ")));
    }
    if parts.is_empty() {
        parts.push("all chats".to_string());
    }
    match (options.since, options.until) {
        (Some(s), Some(u)) => parts.push(format!(
            "sent from {} up to (not including) {}",
            s.to_rfc3339(),
            u.to_rfc3339()
        )),
        (Some(s), None) => parts.push(format!("sent from {}", s.to_rfc3339())),
        (None, Some(u)) => parts.push(format!("sent before {}", u.to_rfc3339())),
        (None, None) => parts.push("all dates".to_string()),
    }
    parts.join("; ")
}

/// MIME type guessed from a file name's extension (only common WhatsApp media).
pub(crate) fn mime_for(name: &str) -> Option<String> {
    let ext = Path::new(name)
        .extension()?
        .to_string_lossy()
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "3gp" => "video/3gpp",
        "opus" | "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "vcf" => "text/vcard",
        "txt" => "text/plain",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        _ => return None,
    };
    Some(mime.to_string())
}

/// The last path segment of `path` (either separator), or `None` when it is empty, `.` or `..`.
pub(crate) fn base_name(path: &str) -> Option<&str> {
    let name = path.rsplit(['/', '\\']).next()?.trim();
    (!name.is_empty() && name != "." && name != "..").then_some(name)
}

/// First 24 hex characters of the SHA-256 of `text`: a short, stable id.
pub(crate) fn short_hash(text: &str) -> String {
    let full = vault_core::hash::sha256_bytes(text.as_bytes()).0;
    full.chars().take(24).collect()
}
