//! Writes the fictional sample exhibit: a tagged-exhibit packet with context messages, gap
//! rows, an emoji, an unsent message, a Recently Deleted message and two listed documents.
//!
//! `cargo run -p export-engine --features testkit --example sample_exhibit -- <out.pdf>`
//!
//! Prints the chain-of-custody JSON to standard output.

use std::path::PathBuf;

use export_engine::testkit::{loader, sample_extras, sample_input, sample_request};
use export_engine::{exhibit_custody_json, render_exhibit_pdf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: sample_exhibit <out.pdf>")?;
    let (input, blobs) = sample_input();
    let extras = sample_extras();
    let mut req = sample_request();
    req.title = Some("Tagged messages with Alex Example, March 2025 (fictional data)".into());
    let pdf = render_exhibit_pdf(&input, &extras, &req, &loader(&blobs))?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&out, &pdf.bytes)?;
    let custody = exhibit_custody_json(&input, &extras, &req, &pdf)?;
    println!("{}", serde_json::to_string_pretty(&custody)?);
    eprintln!(
        "wrote {} ({} pages, {} to {}, sha256 {})",
        out.display(),
        pdf.page_count,
        pdf.bates_first,
        pdf.bates_last,
        pdf.sha256
    );
    Ok(())
}
