//! For `scripts/crosscheck_python.sh`: writes the fictional WhatsApp backup and the Android
//! chat export into a folder, imports both with this crate, and prints what it read as JSON.
//!
//! Usage: crosscheck_dump <out dir>

use std::path::PathBuf;

use chrono::Utc;
use ingest_whatsapp::{
    ChatExportOptions, IngestOptions, extract_from_backup, ingest, ingest_chat_export, testkit,
};
use vault_core::{ExtractionRecord, SourceKind};

fn record(kind: SourceKind) -> ExtractionRecord {
    ExtractionRecord {
        id: "crosscheck".into(),
        tool_name: "crosscheck".into(),
        tool_version: "0".into(),
        extracted_at_utc: Utc::now(),
        source_kind: kind,
        source_path: String::new(),
        device: None,
        source_files: Vec::new(),
        host: None,
        selection: None,
        notes: Vec::new(),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: crosscheck_dump <out dir>")?,
    );
    let backup_dir = out.join("backup");
    testkit::write_backup(&backup_dir, None)?;
    let work = out.join("work");
    let backup = ios_backup::Backup::open(&backup_dir, None, &work.join("manifest"))?;
    let mut rec = record(backup.source_kind());
    let wa = extract_from_backup(
        &backup,
        ingest_whatsapp::WhatsAppApp::WhatsApp,
        &work,
        &mut rec,
    )?
    .ok_or("no WhatsApp in the fixture backup")?;
    let from_backup = ingest(
        &wa.chat_storage,
        wa.address_book.as_deref(),
        &IngestOptions::default(),
        &wa.media,
        &work,
        rec,
    )?;
    let android = testkit::write_android_export_zip(&out.join("export"))?;
    let from_export = ingest_chat_export(
        &android,
        &ChatExportOptions {
            owner_name: Some(testkit::names::EXPORT_OWNER.into()),
            time_zone: chrono_tz::UTC,
            date_order: None,
            since: None,
            until: None,
        },
        &work,
        record(SourceKind::WhatsAppChatExport),
    )?;
    let json = serde_json::json!({
        "backup": from_backup,
        "export": from_export,
        "export_path": android,
    });
    println!("{}", serde_json::to_string_pretty(&json)?);
    Ok(())
}
