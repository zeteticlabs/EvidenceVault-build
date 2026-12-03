//! On-device OCR: Apple Vision on macOS, `Windows.Media.Ocr` on Windows, none elsewhere.
//!
//! Recognition always runs on a worker thread (never the caller's, which may be a UI main
//! thread), works from a plain command-line or test process, and never uses the network.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

#[cfg(not(any(target_os = "macos", windows)))]
#[path = "none.rs"]
mod platform;

/// Note added to documents when this computer has no OCR.
pub const UNAVAILABLE_NOTE: &str =
    "Text in pictures cannot be read on this computer (no on-device OCR is available here).";

/// Why recognition failed, in plain words.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct OcrError(pub String);

/// Result of OCR over a PDF's pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfOcr {
    /// Pages in the PDF as the platform reads it.
    pub page_count: u32,
    /// Text (or the error) per page number read, in order.
    pub pages: Vec<(u32, Result<String, OcrError>)>,
    /// Pages left unread because of the page limit (only when all pages were asked for).
    pub truncated: u32,
}

/// What the platform's own PDF reader (CoreGraphics on macOS) says about a PDF. Used when the
/// built-in reader cannot open a file, e.g. some encrypted PDFs that open without a password.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdfFacts {
    /// Pages in the PDF.
    pub page_count: u32,
    /// The PDF is encrypted.
    pub encrypted: bool,
    /// It is encrypted and needs a password to open (nothing inside can be read).
    pub locked: bool,
    /// `/Title` from the document info.
    pub title: Option<String>,
    /// `/CreationDate` as written (`D:YYYYMMDD...`).
    pub creation_date: Option<String>,
    /// `/ModDate` as written.
    pub mod_date: Option<String>,
}

/// Opens a PDF with the platform's reader and reports its page count, lock state and
/// document info. `None` when this platform has no such reader or it cannot open the bytes.
pub fn pdf_facts(bytes: &[u8]) -> Option<PdfFacts> {
    platform::pdf_facts(bytes)
}

/// The OCR engine's name, or `None` when this platform has none.
pub fn engine_name() -> Option<&'static str> {
    platform::engine_name()
}

/// Recognizes the text in one picture (JPEG, PNG, HEIC, TIFF, GIF, ...), line by line.
pub fn recognize_image(bytes: &[u8]) -> Result<String, OcrError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("ingest-docs-ocr".to_string())
            .spawn_scoped(scope, || platform::recognize_image(bytes))
            .map_err(|e| OcrError(format!("could not start OCR: {e}")))?
            .join()
            .map_err(|_| OcrError("OCR stopped unexpectedly".to_string()))?
    })
}

/// Renders PDF pages and recognizes their text. `pages` are 1-based page numbers (`None` = all
/// pages, up to `max_pages`). `on_page(done, total)` is called on the caller's thread before
/// each page; returning `false` stops after the current page.
pub fn recognize_pdf(
    bytes: &[u8],
    pages: Option<&[u32]>,
    max_pages: u32,
    on_page: &mut dyn FnMut(u32, u32) -> bool,
) -> Result<PdfOcr, OcrError> {
    let stop = AtomicBool::new(false);
    let (tx, rx) = mpsc::channel::<(u32, u32)>();
    std::thread::scope(|scope| {
        let stop = &stop;
        let worker = std::thread::Builder::new()
            .name("ingest-docs-ocr".to_string())
            .spawn_scoped(scope, move || {
                platform::recognize_pdf(bytes, pages, max_pages, stop, &tx)
            })
            .map_err(|e| OcrError(format!("could not start OCR: {e}")))?;
        for (done, total) in rx {
            if !on_page(done, total) {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        worker
            .join()
            .map_err(|_| OcrError("OCR stopped unexpectedly".to_string()))?
    })
}

/// Picks the page numbers to read: the ones asked for that exist, or all up to `max_pages`.
/// Returns them and how many were left out by the limit.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn pages_to_read(pages: Option<&[u32]>, page_count: u32, max_pages: u32) -> (Vec<u32>, u32) {
    match pages {
        Some(list) => (
            list.iter()
                .copied()
                .filter(|p| (1..=page_count).contains(p))
                .collect(),
            0,
        ),
        None => {
            let read = page_count.min(max_pages);
            ((1..=read).collect(), page_count - read)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_selection() {
        assert_eq!(pages_to_read(None, 5, 3), (vec![1, 2, 3], 2));
        assert_eq!(pages_to_read(Some(&[0, 2, 9]), 5, 3), (vec![2], 0));
    }
}
