//! The document import job: `ingest-docs` reads the files (with OCR), the vault stores them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ingest_docs::{DocOptions, DocProgress, DocStage};
use vault_core::{Document, TIMELINE_PREVIEW_CHARS};

use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult};
use crate::types::{DocsDone, DocsProgress, JobStarted, SkippedFile, UiDocImportSummary, ui_path};
use crate::util::{TOOL_NAME, TOOL_VERSION, host_description, lock, parse_tz, preview};

impl Core {
    /// `documents_import(paths)`: reads files and folders into the open case.
    pub fn documents_import(self: &Arc<Self>, paths: Vec<String>) -> ApiResult<JobStarted> {
        self.with_vault(|_| Ok(()))?;
        let paths: Vec<PathBuf> = paths
            .iter()
            .map(|p| p.trim())
            .filter(|p| !p.is_empty())
            .map(ui_path)
            .collect();
        if paths.is_empty() {
            return Err(ApiError::invalid("Choose at least one file."));
        }
        self.start_job(JobKind::Documents, move |core, ctx| {
            let done = run_documents(core, ctx, &paths);
            core.emit("docs-done", &done);
        })
    }
}

fn stage_words(stage: &DocStage) -> Option<String> {
    match stage {
        DocStage::Reading => Some("Reading the file".into()),
        DocStage::Ocr { page, pages } if *pages > 1 => {
            Some(format!("Reading text from page {page} of {pages}"))
        }
        DocStage::Ocr { .. } => Some("Reading text from the picture".into()),
        DocStage::Finished { .. } => None,
        DocStage::Skipped { reason } => Some(format!("Skipped: {reason}")),
    }
}

fn run_documents(core: &Core, ctx: &JobCtx, paths: &[PathBuf]) -> DocsDone {
    let skipped: Mutex<Vec<SkippedFile>> = Mutex::new(Vec::new());
    let result = import(core, ctx, paths, &skipped);
    let skipped = std::mem::take(&mut *lock(&skipped));
    match result {
        Ok((summary, documents)) => DocsDone {
            job: ctx.id.clone(),
            summary,
            documents,
            skipped,
            error: None,
        },
        Err(err) => DocsDone {
            job: ctx.id.clone(),
            summary: None,
            documents: Vec::new(),
            skipped,
            error: Some(err),
        },
    }
}

type Imported = (Option<UiDocImportSummary>, Vec<Document>);

fn import(
    core: &Core,
    ctx: &JobCtx,
    paths: &[PathBuf],
    skipped: &Mutex<Vec<SkippedFile>>,
) -> ApiResult<Imported> {
    let settings = core.settings();
    let work = tempfile::Builder::new()
        .prefix("evault-docs-")
        .tempdir_in(&core.opts.work_root)
        .map_err(|e| ApiError::io("create a private work folder", &e))?;
    let opts = DocOptions {
        ocr: core.opts.ocr,
        timezone: parse_tz(&settings.default_timezone).ok(),
        tool_name: TOOL_NAME.to_string(),
        tool_version: TOOL_VERSION.to_string(),
        host: Some(host_description()),
        cancel: Some(ctx.cancel.clone()),
        ..DocOptions::default()
    };
    let last = Mutex::new(
        Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now),
    );
    let seen_total = AtomicU64::new(0);
    let progress = |p: DocProgress| {
        seen_total.store(p.total as u64, Ordering::Relaxed);
        if let DocStage::Skipped { reason } = &p.stage {
            lock(skipped).push(SkippedFile {
                path: p.path.clone(),
                reason: reason.clone(),
            });
        }
        // OCR pages can come quickly; keep the event stream calm but never drop a file start.
        let important = matches!(p.stage, DocStage::Reading | DocStage::Skipped { .. });
        {
            let mut last = lock(&last);
            if !important && last.elapsed() < Duration::from_millis(100) {
                return;
            }
            *last = Instant::now();
        }
        let finished = matches!(
            p.stage,
            DocStage::Finished { .. } | DocStage::Skipped { .. }
        );
        core.emit(
            "docs-progress",
            &DocsProgress {
                job: ctx.id.clone(),
                done: (p.done + usize::from(finished)) as u64,
                total: p.total as u64,
                current: Some(p.file_name.clone()),
                message: stage_words(&p.stage),
            },
        );
    };
    let import = ingest_docs::import_paths(paths, &opts, work.path(), &progress)?;
    let total = seen_total.load(Ordering::Relaxed);
    core.emit(
        "docs-progress",
        &DocsProgress {
            job: ctx.id.clone(),
            done: total,
            total,
            current: None,
            message: Some("Saving into the case".into()),
        },
    );
    if ctx.cancelled() {
        return Err(ApiError::cancelled(
            "Stopped. Files already read were not saved.",
        ));
    }
    if import.documents.is_empty() {
        // Nothing readable: no record is written, the skipped list says why.
        return Ok((None, Vec::new()));
    }
    let (summary, documents) = core.with_vault_mut(|open| {
        let summary = open.vault.import_documents(&import)?;
        let mut documents = Vec::new();
        for item in &summary.items {
            if let Some(mut d) = open.vault.document(&item.id)? {
                d.text = d.text.map(|t| preview(&t, TIMELINE_PREVIEW_CHARS));
                d.detected_dates.clear();
                documents.push(d);
            }
        }
        Ok((summary, documents))
    })?;
    // `work` (mbox message copies) is deleted here; the vault holds encrypted copies.
    drop(work);
    let mut notes = import.record.notes.clone();
    notes.extend(summary.notes.iter().cloned());
    Ok((
        Some(UiDocImportSummary {
            record_id: summary.record_id,
            documents_added: summary.documents_added,
            documents_already_present: summary.documents_already_present,
            document_ids: summary.items.into_iter().map(|i| i.id).collect(),
            notes,
        }),
        documents,
    ))
}
