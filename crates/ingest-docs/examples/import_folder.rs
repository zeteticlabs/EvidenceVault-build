//! Imports files or folders and prints the result as JSON, for manual checks.
//!
//! ```text
//! cargo run -p ingest-docs --example import_folder -- <file-or-folder>... [--no-ocr] [--day-first]
//! cargo run -p ingest-docs --example import_folder -- --samples /tmp/ev-samples
//! ```
//!
//! `--samples DIR` first writes the fictional testkit files into DIR and imports them.
//! Progress goes to stderr, JSON to stdout. Mailbox message copies go to a temporary folder
//! that is removed afterwards (their `local_path` will no longer exist).

use std::path::PathBuf;

use ingest_docs::{DocOptions, DocStage, import_paths};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut paths = Vec::new();
    let mut opts = DocOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-ocr" => opts.ocr = false,
            "--day-first" => opts.day_first = true,
            "--samples" => {
                let dir = PathBuf::from(args.next().ok_or("--samples needs a folder")?);
                ingest_docs::testkit::write_samples(&dir)?;
                paths.push(dir);
            }
            "-h" | "--help" => {
                eprintln!(
                    "usage: import_folder <file-or-folder>... [--no-ocr] [--day-first] [--samples DIR]"
                );
                return Ok(());
            }
            other => paths.push(PathBuf::from(other)),
        }
    }
    if paths.is_empty() {
        return Err("give at least one file or folder (or --samples DIR)".into());
    }
    eprintln!(
        "OCR engine: {}",
        ingest_docs::ocr::engine_name().unwrap_or("none on this platform")
    );
    let work = tempfile::tempdir()?;
    let result = import_paths(&paths, &opts, work.path(), &|p| match &p.stage {
        DocStage::Reading => eprintln!("[{}/{}] {}", p.done + 1, p.total, p.file_name),
        DocStage::Ocr { page, pages } => eprintln!("      OCR page {page} of {pages}"),
        DocStage::Finished { documents } => eprintln!("      done: {documents} document(s)"),
        DocStage::Skipped { reason } => eprintln!("      skipped: {reason}"),
    })?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
