//! Reads the documents a parent adds by hand (PDFs, emails, photos and screenshots, text, CSV and
//! Word files) into [`vault_core::Document`]s, ready for the vault.
//!
//! - Every file is hashed (SHA-256 of its original bytes) and only ever opened read-only.
//! - Folders are walked (hidden files and app bundles are skipped); an `.mbox` becomes one
//!   document per message. Files this crate cannot read are listed in the record's notes,
//!   never fatal.
//! - Text comes from the file itself where it has some (PDF text layer, email body, DOCX, plain
//!   text) and from on-device OCR otherwise (Apple Vision on macOS, `Windows.Media.Ocr` on
//!   Windows). Nothing is sent anywhere.
//! - Each document gets the strongest date available, in the order of [`DateSource`], and a list
//!   of the dates written in its text.
//!
//! The entry point is [`import_paths`].

#![warn(missing_docs)]

mod dates;
mod docx;
mod email;
mod image;
mod kind;
pub mod ocr;
mod pdf;
mod text;
mod walk;

#[cfg(feature = "testkit")]
pub mod testkit;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use vault_core::hash::sha256_bytes;
use vault_core::{
    DateSource, Document, DocumentImport, DocumentKind, EmailMeta, ExtractionRecord, HashedFile,
    Sha256Hex, SourceKind, TextMethod,
};

pub use dates::{AmbiguousDate, DateScan, detect_dates};

/// Name written into extraction records unless the caller sets its own.
pub const DEFAULT_TOOL_NAME: &str = "iOS Evidence Vault (ingest-docs)";

/// Most dates kept in [`Document::detected_dates`].
pub const MAX_DETECTED_DATES: usize = 50;

/// Choices for one import.
#[derive(Clone, Debug)]
pub struct DocOptions {
    /// Read text from pictures and scanned PDFs with the platform OCR (default on).
    pub ocr: bool,
    /// Most pages OCR'd per PDF (default 200); later pages are noted, not read.
    pub max_ocr_pages: u32,
    /// Read numeric dates like `03/04/25` day first (4 March) instead of month first (US).
    pub day_first: bool,
    /// Time zone for dates written without one (EXIF without an offset, dates found in text,
    /// PDF dates without an offset). `None` = this computer's time zone.
    pub timezone: Option<chrono_tz::Tz>,
    /// Files larger than this are listed in the notes and not read (default 1 GiB).
    pub max_file_bytes: u64,
    /// Tool name for the extraction record.
    pub tool_name: String,
    /// Tool version for the extraction record.
    pub tool_version: String,
    /// Host description for the extraction record (e.g. `macOS 27.2 arm64`); `None` = OS and
    /// CPU architecture only.
    pub host: Option<String>,
    /// Set to `true` from another thread to stop between files (or between OCR pages).
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for DocOptions {
    fn default() -> Self {
        DocOptions {
            ocr: true,
            max_ocr_pages: 200,
            day_first: false,
            timezone: None,
            max_file_bytes: 1 << 30,
            tool_name: DEFAULT_TOOL_NAME.to_string(),
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            host: None,
            cancel: None,
        }
    }
}

impl DocOptions {
    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }
}

/// What the import is doing right now, for a progress bar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocProgress {
    /// Files finished so far.
    pub done: usize,
    /// Files found to look at.
    pub total: usize,
    /// File name being worked on.
    pub file_name: String,
    /// Full path being worked on.
    pub path: String,
    /// Serialized flat: `{"done":0,"total":3,...,"stage":"ocr","page":1,"pages":2}`.
    #[serde(flatten)]
    pub stage: DocStage,
}

/// Stage of one file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum DocStage {
    /// Reading and hashing the file.
    Reading,
    /// Recognizing text by OCR (pictures count as one page).
    Ocr {
        /// Page being read, from 1.
        page: u32,
        /// Pages that need OCR in this file.
        pages: u32,
    },
    /// Finished this file.
    Finished {
        /// Documents it gave (an mbox gives one per message).
        documents: usize,
    },
    /// Not imported; the reason is also in the record's notes.
    Skipped {
        /// Why, in plain words.
        reason: String,
    },
}

/// Errors that stop a whole import. Problems with single files never do: they become notes.
#[derive(Debug, thiserror::Error)]
pub enum DocError {
    /// The list of paths was empty.
    #[error("No files or folders were chosen.")]
    NoPaths,
    /// The work folder could not be created.
    #[error("Could not use the work folder {path}: {source}")]
    WorkDir {
        /// The work folder.
        path: PathBuf,
        /// What went wrong.
        #[source]
        source: std::io::Error,
    },
    /// [`DocOptions::cancel`] was set.
    #[error("The import was cancelled.")]
    Cancelled,
}

/// Imports files and folders into documents.
///
/// `work_dir` receives copies the vault needs that do not exist as files of their own (one
/// `.eml` per mbox message); the caller cleans it up after storing the documents. Sources are
/// never written to.
pub fn import_paths(
    paths: &[PathBuf],
    opts: &DocOptions,
    work_dir: &Path,
    progress: &dyn Fn(DocProgress),
) -> Result<DocumentImport, DocError> {
    if paths.is_empty() {
        return Err(DocError::NoPaths);
    }
    std::fs::create_dir_all(work_dir).map_err(|source| DocError::WorkDir {
        path: work_dir.to_path_buf(),
        source,
    })?;

    let mut record_notes = Vec::new();
    let files = walk::collect(paths, &mut record_notes);
    let total = files.len();
    let mut documents = Vec::new();
    let mut source_files = Vec::new();

    for (index, path) in files.iter().enumerate() {
        if opts.cancelled() {
            return Err(DocError::Cancelled);
        }
        let file_name = display_name(walk::mailbox_folder_of(path).unwrap_or(path));
        let report = |stage: DocStage| {
            progress(DocProgress {
                done: index,
                total,
                file_name: file_name.clone(),
                path: path.display().to_string(),
                stage,
            })
        };
        report(DocStage::Reading);
        match import_file(path, opts, work_dir, &report)? {
            FileOutcome::Imported { source, docs } => {
                source_files.push(source);
                let count = docs.len();
                documents.extend(docs);
                progress(DocProgress {
                    done: index + 1,
                    total,
                    file_name: file_name.clone(),
                    path: path.display().to_string(),
                    stage: DocStage::Finished { documents: count },
                });
            }
            FileOutcome::Skipped(reason) => {
                record_notes.push(format!("Not imported: {} ({reason})", path.display()));
                progress(DocProgress {
                    done: index + 1,
                    total,
                    file_name: file_name.clone(),
                    path: path.display().to_string(),
                    stage: DocStage::Skipped { reason },
                });
            }
        }
    }

    let shown: Vec<String> = paths
        .iter()
        .map(|p| {
            std::path::absolute(p)
                .unwrap_or_else(|_| p.clone())
                .display()
                .to_string()
        })
        .collect();
    let record = ExtractionRecord {
        id: uuid::Uuid::new_v4().to_string(),
        tool_name: opts.tool_name.clone(),
        tool_version: opts.tool_version.clone(),
        extracted_at_utc: Utc::now(),
        source_kind: SourceKind::ImportedFiles,
        source_path: shown.join("; "),
        device: None,
        source_files,
        host: Some(
            opts.host
                .clone()
                .unwrap_or_else(|| format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)),
        ),
        selection: Some(format!(
            "{} item(s) chosen, {} file(s) found, {} document(s) read",
            paths.len(),
            total,
            documents.len()
        )),
        notes: record_notes,
    };
    Ok(DocumentImport { record, documents })
}

enum FileOutcome {
    Imported {
        source: HashedFile,
        docs: Vec<Document>,
    },
    Skipped(String),
}

/// Reads one file. Only cancellation is an error; everything else becomes a note.
fn import_file(
    path: &Path,
    opts: &DocOptions,
    work_dir: &Path,
    report: &dyn Fn(DocStage),
) -> Result<FileOutcome, DocError> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) => return Ok(FileOutcome::Skipped(format!("could not be opened: {e}"))),
    };
    if meta.len() > opts.max_file_bytes {
        return Ok(FileOutcome::Skipped(format!(
            "it is {} MB, larger than the {} MB limit",
            meta.len() / 1_000_000,
            opts.max_file_bytes / 1_000_000
        )));
    }
    let Some(kind) = kind::detect(path) else {
        return Ok(FileOutcome::Skipped(
            "this kind of file is not supported yet".to_string(),
        ));
    };
    // `fs::read` opens the file read-only.
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => return Ok(FileOutcome::Skipped(format!("could not be read: {e}"))),
    };
    let sha256 = sha256_bytes(&bytes);
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let source = HashedFile {
        logical_path: absolute.display().to_string(),
        sha256: sha256.clone(),
        size_bytes: bytes.len() as u64,
    };
    let modified = meta.modified().ok().map(DateTime::<Utc>::from);
    // The `mbox` file inside an Apple Mail export is named after its folder ("Kids.mbox").
    let named_by = walk::mailbox_folder_of(path).unwrap_or(path);
    let ctx = FileCtx {
        path: absolute.clone(),
        name: display_name(named_by),
        stem: named_by
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| display_name(named_by)),
        modified,
    };
    let identity = Identity {
        sha256,
        size_bytes: bytes.len() as u64,
        original_name: ctx.name.clone(),
        original_path: absolute.display().to_string(),
        local_path: Some(absolute.clone()),
    };

    let docs = match kind {
        kind::FileKind::Pdf => {
            let ex = pdf::read(&bytes, opts, report)?;
            vec![finish(&ctx, identity, ex, opts)]
        }
        kind::FileKind::Email => {
            let ex = email::read_single(&bytes, &ctx);
            vec![finish(&ctx, identity, ex, opts)]
        }
        kind::FileKind::Mbox => email::read_mbox(&bytes, &ctx, work_dir)
            .into_iter()
            .map(|(identity, ex)| finish(&ctx, identity, ex, opts))
            .collect(),
        kind::FileKind::Image(mime) => {
            let ex = image::read(&bytes, mime, opts, report)?;
            vec![finish(&ctx, identity, ex, opts)]
        }
        kind::FileKind::Text(doc_kind, mime) => {
            let ex = text::read(&bytes, doc_kind, mime);
            vec![finish(&ctx, identity, ex, opts)]
        }
        kind::FileKind::Docx => {
            let ex = docx::read(&bytes);
            vec![finish(&ctx, identity, ex, opts)]
        }
    };
    Ok(FileOutcome::Imported { source, docs })
}

/// The file being read.
pub(crate) struct FileCtx {
    pub path: PathBuf,
    pub name: String,
    pub stem: String,
    pub modified: Option<DateTime<Utc>>,
}

/// Who a document is: its bytes' hash and where they came from.
pub(crate) struct Identity {
    pub sha256: Sha256Hex,
    pub size_bytes: u64,
    pub original_name: String,
    pub original_path: String,
    pub local_path: Option<PathBuf>,
}

/// What a kind reader found in one document.
pub(crate) struct Extracted {
    pub kind: DocumentKind,
    pub mime: Option<String>,
    pub title: Option<String>,
    pub text: Option<String>,
    pub text_method: TextMethod,
    pub page_count: Option<u32>,
    pub email: Option<EmailMeta>,
    /// A date stronger than text detection (email header, PDF metadata, EXIF).
    pub strong_date: Option<(DateTime<Utc>, DateSource)>,
    pub notes: Vec<String>,
}

impl Extracted {
    pub(crate) fn new(kind: DocumentKind, mime: Option<&str>) -> Self {
        Extracted {
            kind,
            mime: mime.map(str::to_string),
            title: None,
            text: None,
            text_method: TextMethod::None,
            page_count: None,
            email: None,
            strong_date: None,
            notes: Vec::new(),
        }
    }
}

/// Turns what a reader found into a [`Document`]: tidies the text, finds dates in it and picks
/// the document date.
fn finish(ctx: &FileCtx, identity: Identity, ex: Extracted, opts: &DocOptions) -> Document {
    let mut notes = ex.notes;
    let text = ex.text.and_then(|t| {
        let t = t.replace("\r\n", "\n").trim_end().to_string();
        if t.trim().is_empty() { None } else { Some(t) }
    });
    let text_method = if text.is_some() {
        ex.text_method
    } else {
        TextMethod::None
    };

    let scan = text
        .as_deref()
        .map(|t| detect_dates(t, opts.day_first))
        .unwrap_or_default();
    notes.extend(scan.notes(opts.day_first));

    let (document_date_utc, date_source) = if let Some((when, source)) = ex.strong_date {
        (Some(when), Some(source))
    } else if let Some(first) = scan.first_clear {
        (
            Some(date_at_local_noon(first, opts.timezone)),
            Some(DateSource::DetectedInText),
        )
    } else if let Some(modified) = ctx.modified {
        notes.push(
            "No date found inside; the date shown is when the file was last changed on this \
             computer, which may not be when it was written."
                .to_string(),
        );
        (Some(modified), Some(DateSource::FileModified))
    } else {
        notes.push("No date could be found for this document.".to_string());
        (None, None)
    };

    let title = ex
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| ctx.stem.clone());

    Document {
        id: uuid::Uuid::new_v4().to_string(),
        sha256: identity.sha256,
        size_bytes: identity.size_bytes,
        original_name: identity.original_name,
        original_path: identity.original_path,
        kind: ex.kind,
        mime_type: ex.mime,
        title,
        text,
        text_method,
        document_date_utc,
        date_source,
        detected_dates: scan.dates,
        email: ex.email,
        page_count: ex.page_count,
        local_path: identity.local_path,
        notes,
    }
}

/// True when a date a file records about itself (PDF metadata, EXIF) could be real: after
/// 2 January 1980 (bogus clocks and empty fields give the years 0000, 1601, 1904, 1970 and
/// 1980) and no more than a day in the future.
pub(crate) fn plausible_file_date(when: DateTime<Utc>) -> bool {
    let earliest = Utc.with_ymd_and_hms(1980, 1, 2, 0, 0, 0).single();
    earliest.is_some_and(|e| when >= e) && when <= Utc::now() + chrono::Duration::days(1)
}

/// The note for a self-recorded date that was not used.
pub(crate) fn implausible_date_note(what: &str, when: DateTime<Utc>) -> String {
    format!(
        "{what} ({}) is not a plausible date, so it was not used.",
        when.format("%Y-%m-%d")
    )
}

/// A calendar date as noon in the given zone (noon keeps the same calendar day in any zone the
/// date is later shown in, within ±12 h).
fn date_at_local_noon(date: NaiveDate, tz: Option<chrono_tz::Tz>) -> DateTime<Utc> {
    let noon = date.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap_or_default());
    naive_to_utc(noon, tz).unwrap_or_else(|| Utc.from_utc_datetime(&noon))
}

/// Interprets a wall-clock time in the given zone (or this computer's zone).
pub(crate) fn naive_to_utc(
    naive: NaiveDateTime,
    tz: Option<chrono_tz::Tz>,
) -> Option<DateTime<Utc>> {
    match tz {
        Some(tz) => tz
            .from_local_datetime(&naive)
            .earliest()
            .map(|d| d.with_timezone(&Utc)),
        None => chrono::Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|d| d.with_timezone(&Utc)),
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(all(test, feature = "testkit"))]
mod tests;
