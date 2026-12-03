//! Decides how to read a file: by extension first, then by its first bytes.

use std::io::Read;
use std::path::Path;

use vault_core::DocumentKind;

/// How a file is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileKind {
    Pdf,
    /// One email (`.eml`, Apple Mail `.emlx`).
    Email,
    /// A mailbox holding many emails.
    Mbox,
    /// A picture, with its MIME type.
    Image(&'static str),
    /// Plain text, Markdown or CSV, with its MIME type.
    Text(DocumentKind, &'static str),
    Docx,
}

pub(crate) fn detect(path: &Path) -> Option<FileKind> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let by_ext = match ext.as_str() {
        "pdf" => Some(FileKind::Pdf),
        "eml" | "emlx" => Some(FileKind::Email),
        "mbox" | "mbx" => Some(FileKind::Mbox),
        "jpg" | "jpeg" => Some(FileKind::Image("image/jpeg")),
        "png" => Some(FileKind::Image("image/png")),
        "heic" => Some(FileKind::Image("image/heic")),
        "heif" => Some(FileKind::Image("image/heif")),
        "tif" | "tiff" => Some(FileKind::Image("image/tiff")),
        "gif" => Some(FileKind::Image("image/gif")),
        "bmp" => Some(FileKind::Image("image/bmp")),
        "webp" => Some(FileKind::Image("image/webp")),
        "txt" | "text" | "log" => Some(FileKind::Text(DocumentKind::Text, "text/plain")),
        "md" | "markdown" => Some(FileKind::Text(DocumentKind::Markdown, "text/markdown")),
        "csv" => Some(FileKind::Text(DocumentKind::Csv, "text/csv")),
        "tsv" => Some(FileKind::Text(
            DocumentKind::Csv,
            "text/tab-separated-values",
        )),
        "docx" => Some(FileKind::Docx),
        // The mailbox inside an Apple Mail export folder (`Name.mbox/mbox`).
        "" if crate::walk::mailbox_folder_of(path).is_some() => Some(FileKind::Mbox),
        _ => None,
    };
    by_ext.or_else(|| sniff(path, ext.is_empty()))
}

/// Recognizes a few formats by their first bytes when the name does not say. A file with no
/// extension that starts with an mbox `From ` line is read as a mailbox.
fn sniff(path: &Path, no_extension: bool) -> Option<FileKind> {
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let head = &head[..n];
    if no_extension && head.starts_with(b"From ") {
        Some(FileKind::Mbox)
    } else if head.starts_with(b"%PDF-") {
        Some(FileKind::Pdf)
    } else if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(FileKind::Image("image/png"))
    } else if head.starts_with(b"\xff\xd8\xff") {
        Some(FileKind::Image("image/jpeg"))
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some(FileKind::Image("image/gif"))
    } else if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        Some(FileKind::Image("image/tiff"))
    } else if head.len() >= 12
        && &head[4..8] == b"ftyp"
        && matches!(&head[8..12], b"heic" | b"heix" | b"mif1" | b"msf1")
    {
        Some(FileKind::Image("image/heic"))
    } else {
        None
    }
}
