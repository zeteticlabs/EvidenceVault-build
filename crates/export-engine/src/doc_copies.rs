//! Bates-stamped copies of the documents in an exhibit, always written as new files.
//!
//! - PDFs keep their pages exactly; each page gets a blank strip below its visible bottom
//!   edge, and the stamp goes in that strip, never over the page's own content
//!   (Bates number bottom right, case name and exhibit bottom left). See `stamp.rs`.
//! - Pictures (PNG, JPEG, GIF, WebP) are placed one per US Letter page with the stamp.
//! - Emails, text, Markdown, CSV and Word files are laid out as readable pages by Typst, with
//!   the stamp and a line naming the original file and its SHA-256.
//!
//! A document that cannot be stamped (a password-protected or damaged PDF, a HEIC photo, an
//! unknown kind) is copied byte for byte instead, named `Not stamped - <name>`, with the
//! reason in [`DocumentCopy::note`]. Nothing here ever fails the export because of one
//! document, and the originals are never changed.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use typst::foundations::{Bytes, Smart};
use typst::visualize::{ExchangeFormat, RasterImage};
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;
use vault_core::hash::sha256_bytes;
use vault_core::model::{Document, DocumentKind, Sha256Hex};

use crate::pdf::pdf_timestamp;
use crate::stamp::stamp_pdf;
use crate::view::{document_date_line, document_kind_words, document_reference, fit};
use crate::world::{EvidenceWorld, fonts_with};
use crate::{ExportRequest, Result};

/// The fixed template for pictures and text documents.
const COPIES_TEMPLATE: &str = include_str!("copies.typ");

/// Most lines of text laid out for one document; the rest stay in the original copy.
const MAX_LINES: usize = 20_000;
/// Lines per laid-out chunk, so a long file without blank lines is not one huge paragraph.
const CHUNK_LINES: usize = 40;

/// One document of the exhibit with its original bytes (e.g. from `Vault::document_bytes`).
#[derive(Clone, Copy, Debug)]
pub struct DocumentOriginal<'a> {
    /// The vault's record of the document.
    pub document: &'a Document,
    /// The original file's bytes. They are checked against `document.sha256` first.
    pub bytes: &'a [u8],
}

/// How a copy was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyMethod {
    /// The original PDF with a stamp added to every page.
    StampedPdf,
    /// A picture placed on a stamped page.
    ImagePage,
    /// The document's text laid out on stamped pages.
    TextPages,
    /// An exact, unstamped copy of the original (see the note for why).
    CopiedUnstamped,
    /// No copy: the bytes given did not match the document's SHA-256.
    Skipped,
}

/// One document's copy.
#[derive(Clone, Debug)]
pub struct DocumentCopy {
    /// `Document::id`.
    pub document_id: String,
    /// `Document::original_name`.
    pub original_name: String,
    /// SHA-256 of the original file.
    pub original_sha256: Sha256Hex,
    /// How the copy was made.
    pub method: CopyMethod,
    /// File name inside [`DocumentCopies::folder`]; `None` when skipped.
    pub file_name: Option<String>,
    /// The copy's bytes (empty when skipped).
    pub bytes: Vec<u8>,
    /// SHA-256 of `bytes`; `None` when skipped.
    pub sha256: Option<Sha256Hex>,
    /// Pages of the copy, when it is a PDF made or stamped here.
    pub page_count: Option<u32>,
    /// Bates label of the copy's first and last page, when stamped.
    pub bates_first: Option<String>,
    pub bates_last: Option<String>,
    /// Plain-words remark: why it is not stamped, or what changed besides the stamp.
    pub note: Option<String>,
}

impl DocumentCopy {
    /// True when the copy carries Bates numbers.
    pub fn is_stamped(&self) -> bool {
        matches!(
            self.method,
            CopyMethod::StampedPdf | CopyMethod::ImagePage | CopyMethod::TextPages
        )
    }
}

/// The stamped copies of an exhibit's documents.
#[derive(Clone, Debug, Default)]
pub struct DocumentCopies {
    /// Folder name for the copies, e.g. `Exhibit A documents`.
    pub folder: String,
    /// Bates number of the first stamped page.
    pub first_bates: u64,
    /// The Bates number after the last stamped page.
    pub next_bates: u64,
    /// One entry per document, in the order given.
    pub copies: Vec<DocumentCopy>,
}

/// `Exhibit <label> documents`.
pub fn document_copies_folder(req: &ExportRequest) -> String {
    format!("Exhibit {} documents", req.exhibit_label)
}

/// Makes a Bates-stamped copy of each document, numbering on from `first_bates` (for an
/// exhibit: `req.bates_start + pdf.page_count`, the number after the message pages) with the
/// exhibit's prefix and digits. Numbering continues across documents in the order given.
/// Pass the documents in the exhibit's order (`ExhibitExtras::documents`): the n-th one is
/// named with reference `D-n`, as on the exhibit cover and in the chronology, e.g.
/// `EX-A-0057 D-1 parenting plan.pdf` or `Not stamped - D-3 IMG_0001.HEIC`.
///
/// With `req.include_document_copies` off, nothing is made and `next_bates == first_bates`.
/// Only an unusable request is an error; a document that cannot be stamped is copied as it
/// is, with a note.
pub fn make_document_copies(
    originals: &[DocumentOriginal<'_>],
    req: &ExportRequest,
    first_bates: u64,
) -> Result<DocumentCopies> {
    req.validate()?;
    let mut out = DocumentCopies {
        folder: document_copies_folder(req),
        first_bates,
        next_bates: first_bates,
        copies: Vec::new(),
    };
    if !req.include_document_copies {
        return Ok(out);
    }
    let mut taken = std::collections::HashSet::new();
    for (index, original) in originals.iter().enumerate() {
        let mut copy = copy_one(original, index, req, out.next_bates);
        if let Some(pages) = copy.page_count.filter(|_| copy.is_stamped()) {
            out.next_bates = out.next_bates.saturating_add(u64::from(pages));
        }
        // Names carry the D-n reference, so they differ already; still, Windows and macOS
        // folders ignore letter case, so never hand out the same name twice.
        if let Some(name) = copy.file_name.take() {
            copy.file_name = Some(unique_name(name, &mut taken));
        }
        out.copies.push(copy);
    }
    Ok(out)
}

/// The copies as written to the chain-of-custody JSON (under `document_copies`).
pub fn document_copies_json(copies: &DocumentCopies, req: &ExportRequest) -> Value {
    let items: Vec<Value> = copies
        .copies
        .iter()
        .map(|c| {
            json!({
                "document_id": c.document_id,
                "original_name": c.original_name,
                "original_sha256": c.original_sha256,
                "method": c.method,
                "stamped": c.is_stamped(),
                "file": c.file_name.as_ref().map(|n| format!("{}/{n}", copies.folder)),
                "sha256": c.sha256,
                "size_bytes": c.file_name.as_ref().map(|_| c.bytes.len()),
                "page_count": c.page_count,
                "bates_first": c.bates_first,
                "bates_last": c.bates_last,
                "note": c.note,
            })
        })
        .collect();
    let stamped = copies.copies.iter().any(DocumentCopy::is_stamped);
    json!({
        "folder": copies.folder,
        "bates_first": stamped.then(|| req.bates_label_for(copies.first_bates)),
        "bates_last": stamped.then(|| req.bates_label_for(copies.next_bates.saturating_sub(1))),
        "rule": "Copies are new files; every original is unchanged and is also copied with its \
                 own SHA-256. PDF pages are reproduced exactly, with a blank strip added below \
                 each page for the stamp; pictures and text documents are laid out on new pages.",
        "copies": items,
    })
}

/// Writes the copies into `<dir>/<folder>/`, creating the folder. Every file is new: an
/// existing file of the same name is an error, never overwritten. Returns the paths written.
pub fn write_document_copies(dir: &Path, copies: &DocumentCopies) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    if copies.copies.iter().all(|c| c.file_name.is_none()) {
        return Ok(written);
    }
    let folder = dir.join(&copies.folder);
    fs::create_dir_all(&folder)?;
    for copy in &copies.copies {
        let Some(name) = &copy.file_name else {
            continue;
        };
        let path = folder.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(&copy.bytes)?;
        file.sync_all()?;
        written.push(path);
    }
    Ok(written)
}

fn copy_one(
    original: &DocumentOriginal<'_>,
    index: usize,
    req: &ExportRequest,
    first: u64,
) -> DocumentCopy {
    let doc = original.document;
    let mut copy = DocumentCopy {
        document_id: doc.id.clone(),
        original_name: doc.original_name.clone(),
        original_sha256: doc.sha256.clone(),
        method: CopyMethod::Skipped,
        file_name: None,
        bytes: Vec::new(),
        sha256: None,
        page_count: None,
        bates_first: None,
        bates_last: None,
        note: None,
    };
    if sha256_bytes(original.bytes) != doc.sha256 {
        copy.note = Some(
            "The bytes given for this document do not match its recorded SHA-256, so no copy \
             was made."
                .into(),
        );
        return copy;
    }
    let safe = safe_name(&doc.original_name);
    let reference = document_reference(index);
    let left = stamp_left(req);
    let label = |i: u32| req.bates_label_for(first.saturating_add(u64::from(i)));

    let made: std::result::Result<(Vec<u8>, u32, CopyMethod, Option<String>), String> =
        match &doc.kind {
            _ if original.bytes.starts_with(b"%PDF") || doc.kind == DocumentKind::Pdf => {
                stamp_pdf(original.bytes, &left, &label).map(|s| {
                    let mut notes = Vec::new();
                    if s.was_signed {
                        notes.push(
                            "The original is digitally signed; adding the stamp makes PDF \
                             readers report the signature on this copy as broken. The signed \
                             original is unchanged in documents/ with its SHA-256.",
                        );
                    }
                    if s.was_encrypted {
                        notes.push(
                            "The original PDF is encrypted (it opens without a password); \
                             this stamped copy is saved without that encryption.",
                        );
                    }
                    let note = (!notes.is_empty()).then(|| notes.join(" "));
                    (s.bytes, s.page_count, CopyMethod::StampedPdf, note)
                })
            }
            DocumentKind::Image => image_pages(doc, original.bytes, req, first)
                .map(|(b, n)| (b, n, CopyMethod::ImagePage, None)),
            DocumentKind::Email
            | DocumentKind::Text
            | DocumentKind::Markdown
            | DocumentKind::Csv
            | DocumentKind::Docx => text_pages(doc, original.bytes, req, first)
                .map(|(b, n, note)| (b, n, CopyMethod::TextPages, note)),
            DocumentKind::Pdf | DocumentKind::Other(_) => {
                Err("this kind of file cannot be stamped".to_string())
            }
        };

    match made {
        Ok((bytes, pages, method, note)) => {
            copy.file_name = Some(format!("{} {reference} {}.pdf", label(0), stem(&safe)));
            copy.sha256 = Some(sha256_bytes(&bytes));
            copy.bytes = bytes;
            copy.page_count = Some(pages);
            copy.bates_first = Some(label(0));
            copy.bates_last = Some(label(pages.saturating_sub(1)));
            copy.method = method;
            copy.note = note;
        }
        Err(reason) => {
            copy.file_name = Some(format!("Not stamped - {reference} {safe}"));
            copy.sha256 = Some(doc.sha256.clone());
            copy.bytes = original.bytes.to_vec();
            copy.method = CopyMethod::CopiedUnstamped;
            copy.note = Some(format!(
                "Not stamped: {reason}. This file is an exact copy of the original."
            ));
        }
    }
    copy
}

/// `name`, or `name (2)`, `name (3)`, ... (before the extension) when a name equal to it
/// ignoring letter case is already taken.
pub(crate) fn unique_name(name: String, taken: &mut std::collections::HashSet<String>) -> String {
    if taken.insert(name.to_lowercase()) {
        return name;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name.as_str(), ""),
    };
    let mut n = 2u32;
    loop {
        let candidate = format!("{stem} ({n}){ext}");
        if taken.insert(candidate.to_lowercase()) {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

/// `<case name> - Exhibit <label>`, the bottom-left stamp.
fn stamp_left(req: &ExportRequest) -> String {
    format!(
        "{} - Exhibit {}",
        req.case_name.trim(),
        req.exhibit_label.trim()
    )
}

/// A file name safe on Windows and macOS: no path parts, reserved or control characters,
/// no trailing dots or spaces, at most 100 characters.
pub(crate) fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .take(100)
        .collect();
    let cleaned = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        "document".to_string()
    } else {
        cleaned.to_string()
    }
}

/// The name without its last extension (`report.final.pdf` → `report.final`).
fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

#[derive(Serialize)]
struct CopyMeta {
    case_name: String,
    stamp_left: String,
    bates_prefix: String,
    bates_start: u64,
    bates_digits: u8,
    tool: String,
    doc_title: String,
}

#[derive(Serialize)]
struct ImageView {
    path: String,
    w: f64,
    h: f64,
}

#[derive(Serialize)]
struct RowView {
    k: String,
    v: String,
}

#[derive(Serialize)]
struct Chunk {
    gap: bool,
    lines: Vec<String>,
}

#[derive(Serialize)]
struct CopyView {
    meta: CopyMeta,
    kind: &'static str,
    image: Option<ImageView>,
    title: String,
    rows: Vec<RowView>,
    original_line: String,
    mono: bool,
    chunks: Vec<Chunk>,
}

fn meta(doc: &Document, req: &ExportRequest, first: u64) -> CopyMeta {
    CopyMeta {
        case_name: req.case_name.clone(),
        stamp_left: stamp_left(req),
        bates_prefix: req.bates_prefix.clone(),
        bates_start: first,
        bates_digits: req.bates_digits,
        tool: format!("{} {}", req.tool_name, req.tool_version),
        doc_title: format!("{} (copy for Exhibit {})", doc.title, req.exhibit_label),
    }
}

fn original_line(doc: &Document) -> String {
    format!(
        "Original file: {}, SHA-256 {}",
        doc.original_name, doc.sha256.0
    )
}

fn image_pages(
    doc: &Document,
    bytes: &[u8],
    req: &ExportRequest,
    first: u64,
) -> std::result::Result<(Vec<u8>, u32), String> {
    let format = ExchangeFormat::detect(bytes).ok_or_else(|| {
        "this picture format (for example HEIC) cannot be placed in a PDF here".to_string()
    })?;
    let raster = RasterImage::plain(Bytes::new(bytes.to_vec()), format)
        .map_err(|_| "the picture could not be decoded".to_string())?;
    let ext = match format {
        ExchangeFormat::Png => "png",
        ExchangeFormat::Jpg => "jpg",
        ExchangeFormat::Gif => "gif",
        ExchangeFormat::Webp => "webp",
    };
    // Letter page less the margins, the caption line and the footer.
    let (w, h) = fit(raster.width(), raster.height(), 504.0, 620.0);
    let path = format!("/img/{}.{ext}", doc.sha256.0);
    let view = CopyView {
        meta: meta(doc, req, first),
        kind: "image",
        image: Some(ImageView {
            path: path.clone(),
            w,
            h,
        }),
        title: doc.title.clone(),
        rows: Vec::new(),
        original_line: original_line(doc),
        mono: false,
        chunks: Vec::new(),
    };
    render(&view, vec![(path, bytes.to_vec())], req)
}

fn text_pages(
    doc: &Document,
    bytes: &[u8],
    req: &ExportRequest,
    first: u64,
) -> std::result::Result<(Vec<u8>, u32, Option<String>), String> {
    let mut rows = Vec::new();
    let row = |k: &str, v: String| RowView { k: k.into(), v };
    let mut note = None;
    let text = match &doc.kind {
        DocumentKind::Email => {
            if let Some(e) = &doc.email {
                if let Some(from) = &e.from {
                    rows.push(row("From", from.clone()));
                }
                if !e.to.is_empty() {
                    rows.push(row("To", e.to.join(", ")));
                }
                if !e.cc.is_empty() {
                    rows.push(row("Cc", e.cc.join(", ")));
                }
                rows.push(row("Date", document_date_line(doc, req.timezone)));
                if let Some(s) = &e.subject {
                    rows.push(row("Subject", s.clone()));
                }
                if !e.attachment_names.is_empty() {
                    rows.push(row(
                        "Attachments",
                        format!(
                            "{} (named only; not reproduced here)",
                            e.attachment_names.join(", ")
                        ),
                    ));
                }
            }
            note = Some("The email's body text is laid out on new pages.".to_string());
            doc.text
                .clone()
                .unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
        }
        DocumentKind::Docx => {
            rows.push(row(
                "Note",
                "Text taken from the Word file; its layout and formatting are not reproduced."
                    .into(),
            ));
            note = Some(
                "The Word file's text is laid out on new pages; its own formatting is not kept."
                    .to_string(),
            );
            doc.text
                .clone()
                .ok_or_else(|| "no text could be read from this Word file".to_string())?
        }
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    rows.push(row("Kind", document_kind_words(&doc.kind)));
    if doc.kind != DocumentKind::Email {
        rows.push(row("Date", document_date_line(doc, req.timezone)));
    }

    let (chunks, total, shown) = chunk_text(&text);
    if shown < total {
        rows.push(row(
            "Shown",
            format!("The first {shown} of {total} lines; the full text is in the original file."),
        ));
    }
    let view = CopyView {
        meta: meta(doc, req, first),
        kind: "text",
        image: None,
        title: doc.title.clone(),
        rows,
        original_line: original_line(doc),
        mono: doc.kind == DocumentKind::Csv,
        chunks,
    };
    render(&view, Vec::new(), req).map(|(b, n)| (b, n, note))
}

/// Splits text into chunks of lines: tabs become four spaces, other control characters are
/// dropped, and a run of blank lines becomes one gap. Returns `(chunks, total lines, lines
/// shown)`.
fn chunk_text(text: &str) -> (Vec<Chunk>, usize, usize) {
    let text = text.trim_start_matches('\u{feff}');
    let normalised = text.replace("\r\n", "\n").replace('\r', "\n");
    let all: Vec<&str> = normalised.lines().collect();
    let total = all.len();
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut gap = false;
    let mut shown = 0;
    for line in all.iter().take(MAX_LINES) {
        shown += 1;
        let clean: String = line
            .replace('\t', "    ")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let clean = clean.trim_end().to_string();
        if clean.is_empty() {
            gap = !chunks.is_empty();
            continue;
        }
        match chunks.last_mut() {
            Some(c) if !gap && c.lines.len() < CHUNK_LINES => c.lines.push(clean),
            _ => {
                chunks.push(Chunk {
                    gap,
                    lines: vec![clean],
                });
                gap = false;
            }
        }
    }
    (chunks, total, shown)
}

/// Compiles the copies template and writes the PDF. Returns its bytes and page count.
fn render(
    view: &CopyView,
    images: Vec<(String, Vec<u8>)>,
    req: &ExportRequest,
) -> std::result::Result<(Vec<u8>, u32), String> {
    let data = serde_json::to_vec(view).map_err(|e| format!("layout data failed ({e})"))?;
    let world = EvidenceWorld::with_template(
        COPIES_TEMPLATE,
        data,
        images,
        fonts_with(&req.extra_fonts),
        req.exported_at_utc,
        req.timezone,
    )
    .map_err(|e| e.to_string())?;
    let document: PagedDocument = typst::compile(&world).output.map_err(|diags| {
        let text: Vec<String> = diags.iter().map(|d| d.message.to_string()).collect();
        format!("the pages could not be laid out ({})", text.join("; "))
    })?;
    typst::comemo::evict(10);
    let options = PdfOptions {
        ident: Smart::Custom(format!(
            "ios-evidence-vault/{}/{}/{}/copy/{}",
            req.case_name, req.exhibit_label, req.bates_prefix, view.meta.bates_start
        )),
        creator: Smart::Custom(Some(format!("{} {}", req.tool_name, req.tool_version))),
        timestamp: pdf_timestamp(req),
        ..PdfOptions::default()
    };
    let bytes = typst_pdf::pdf(&document, &options).map_err(|diags| {
        let text: Vec<String> = diags.iter().map(|d| d.message.to_string()).collect();
        format!("the PDF could not be written ({})", text.join("; "))
    })?;
    let pages = u32::try_from(document.pages().len()).map_err(|_| "too many pages".to_string())?;
    Ok((bytes, pages))
}
