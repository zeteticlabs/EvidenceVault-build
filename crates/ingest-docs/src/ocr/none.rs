//! Platforms without on-device OCR: every call says so.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use super::{OcrError, PdfFacts, PdfOcr};

pub(super) fn engine_name() -> Option<&'static str> {
    None
}

pub(super) fn recognize_image(_bytes: &[u8]) -> Result<String, OcrError> {
    Err(OcrError(super::UNAVAILABLE_NOTE.to_string()))
}

pub(super) fn recognize_pdf(
    _bytes: &[u8],
    _pages: Option<&[u32]>,
    _max_pages: u32,
    _stop: &AtomicBool,
    _progress: &Sender<(u32, u32)>,
) -> Result<PdfOcr, OcrError> {
    Err(OcrError(super::UNAVAILABLE_NOTE.to_string()))
}

pub(super) fn pdf_facts(_bytes: &[u8]) -> Option<PdfFacts> {
    None
}
