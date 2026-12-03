//! `evault export`: a PDF exhibit plus `chain-of-custody.json`, `messages.csv` and
//! `SHA256SUMS`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use chrono_tz::Tz;
use export_engine::{
    ExportRequest, TranscriptInput, chain_of_custody_json, owner_number, render_transcript_pdf,
    write_csv,
};
use serde_json::{Value, json};
use vault_core::hash::{hash_file, sha256_bytes};
use vault_core::{AttachmentBytes, Handle};

use crate::output::stage;
use crate::timeutil::Range;
use crate::vaultcmd::{open_vault, resolve_filter};
use crate::{FilterArgs, NOT_LEGAL_ADVICE, TOOL_NAME, TOOL_VERSION};

/// File names written into the output folder (besides the PDF).
pub const CUSTODY_FILE: &str = "chain-of-custody.json";
pub const CSV_FILE: &str = "messages.csv";
pub const SUMS_FILE: &str = "SHA256SUMS";

/// Everything `evault export` was asked to do.
pub struct ExportPlan<'a> {
    pub vault: &'a Path,
    pub filter: &'a FilterArgs,
    pub exhibit: &'a str,
    pub bates_start: u64,
    pub bates_prefix: Option<&'a str>,
    pub title: Option<&'a str>,
    pub note: Option<&'a str>,
    pub appendix: bool,
    pub fonts: &'a [PathBuf],
    pub out: &'a Path,
    pub tz: Tz,
}

/// Exhibit labels end up in file names, so only plain characters are allowed.
fn check_label(label: &str) -> Result<()> {
    let ok = !label.is_empty()
        && label.len() <= 16
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        bail!("the exhibit label must be 1 to 16 letters, digits, '-' or '_' (e.g. A or 12)");
    }
    Ok(())
}

/// `evault export`.
pub fn export(plan: &ExportPlan<'_>) -> Result<ExitCode> {
    eprintln!("{NOT_LEGAL_ADVICE}");
    check_label(plan.exhibit)?;
    if plan.filter.contacts.is_empty() && plan.filter.chats.is_empty() {
        bail!("say what to export with --contact HANDLE or --chat GUID");
    }
    let pdf_name = format!("Exhibit-{}.pdf", plan.exhibit);
    let names = [pdf_name.as_str(), CUSTODY_FILE, CSV_FILE, SUMS_FILE];
    for name in names {
        let path = plan.out.join(name);
        if path.exists() {
            bail!(
                "{} already exists; exhibits are never overwritten, choose another --out folder",
                path.display()
            );
        }
    }

    let mut extra_fonts = Vec::new();
    for path in plan.fonts {
        let bytes =
            fs::read(path).with_context(|| format!("cannot read the font {}", path.display()))?;
        extra_fonts.push(bytes);
    }

    let vault = open_vault(plan.vault)?;

    // Refuse to build an exhibit from a vault that does not verify.
    stage("Checking the vault's stored files and audit log...");
    let report = vault.verify().context("verification could not run")?;
    if !report.is_ok() {
        bail!(
            "the vault failed verification; run `evault verify` for details. Nothing was exported"
        );
    }
    let audit_head = vault
        .audit_log()?
        .last()
        .map(|e| e.hash.0.clone())
        .unwrap_or_default();

    let (query, people) = resolve_filter(&vault, plan.filter, plan.tz)?;
    let messages = vault.messages(&query)?;
    if messages.is_empty() {
        bail!("no messages match this selection; nothing was exported");
    }
    let attachments = vault.attachments_for(&messages)?;
    let chat_guids: BTreeSet<&str> = messages
        .iter()
        .filter_map(|m| m.chat_guid.as_deref())
        .collect();
    let chats: Vec<_> = vault
        .chats()?
        .into_iter()
        .filter(|c| chat_guids.contains(c.guid.as_str()))
        .collect();
    let mut wanted_keys: BTreeSet<&str> = BTreeSet::new();
    for m in &messages {
        wanted_keys.extend(m.sender.as_deref());
        wanted_keys.extend(m.tapbacks.iter().filter_map(|t| t.from.as_deref()));
    }
    for c in &chats {
        wanted_keys.extend(c.participants.iter().map(String::as_str));
    }
    let handles: Vec<_> = vault
        .handles()?
        .into_iter()
        .filter(|h| wanted_keys.contains(h.key.as_str()))
        .collect();
    // Attachments whose bytes the vault refused carry the reason into the exhibit.
    let mut attachment_problems = BTreeMap::new();
    for a in &attachments {
        if let Some(state @ (AttachmentBytes::HashMismatch | AttachmentBytes::Unreadable)) =
            vault.attachment_bytes(&a.guid)?
        {
            attachment_problems.insert(a.guid.clone(), state.words().to_string());
        }
    }
    let records = vault.extraction_records()?;
    let transcripts = export_engine::transcripts_from_vault(&vault, &attachments)?;
    let input = TranscriptInput {
        owner_handle: owner_number(&records),
        records,
        handles,
        chats,
        messages,
        attachments,
        owner_label: "Device owner".to_string(),
        attachment_problems,
        transcripts,
    };
    let range = Range {
        since: query.since,
        until: query.until,
    };

    let mut req = ExportRequest::new(vault.case_name(), plan.exhibit, plan.tz, Utc::now());
    if let Some(prefix) = plan.bates_prefix {
        req.bates_prefix = prefix.to_string();
    }
    req.bates_start = plan.bates_start;
    req.title = match plan.title {
        Some(t) => Some(t.to_string()),
        None if !people.is_empty() => Some(format!(
            "Messages with {}",
            people
                .iter()
                .map(|h| h.display_name.clone().unwrap_or_else(|| h.raw.clone()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(", ")
        )),
        None => None,
    };
    req.context_note = plan.note.map(str::to_string);
    req.export_selection = Some(describe_export_selection(
        &people,
        &plan.filter.chats,
        &range,
        plan.tz,
    ));
    req.extra_fonts = extra_fonts;
    req.include_image_appendix = plan.appendix;
    req.tool_name = TOOL_NAME.to_string();
    req.tool_version = TOOL_VERSION.to_string();

    stage(&format!(
        "Laying out {} message(s) as Exhibit {}...",
        input.messages.len(),
        plan.exhibit
    ));
    let pdf = render_transcript_pdf(&input, &req, &|h| vault.read_blob(h).ok())
        .context("the PDF could not be made")?;

    if pdf.messages_with_unshown_characters > 0 {
        eprintln!(
            "Note: {} message(s) have characters the PDF's fonts cannot draw (often emoji). \
             Each is listed under its message; pass --font FILE with a font that has them to \
             show them.",
            pdf.messages_with_unshown_characters
        );
    }

    let mut csv_bytes = Vec::new();
    write_csv(&input, &req, Some(&pdf), &mut csv_bytes).context("the CSV could not be made")?;

    let mut custody = chain_of_custody_json(&input, &req, &pdf);
    if let Value::Object(map) = &mut custody {
        map.insert(
            "vault".into(),
            json!({
                "case_id": vault.config().case_id,
                "verified_before_export": true,
                "stored_files_checked": report.blobs_checked,
                "messages_checked": report.messages_checked,
                "raw_digest_matches": report.raw_digest_matches,
                "audit_entries": report.audit_entries,
                "audit_head_hash": audit_head,
            }),
        );
        map.insert(
            "companion_files".into(),
            json!([{
                "name": CSV_FILE,
                "sha256": sha256_bytes(&csv_bytes),
                "size_bytes": csv_bytes.len(),
            }]),
        );
        map.insert("pdf_file_name".into(), json!(pdf_name));
    }
    let mut custody_bytes =
        serde_json::to_vec_pretty(&custody).context("the custody record could not be written")?;
    custody_bytes.push(b'\n');

    fs::create_dir_all(plan.out)
        .with_context(|| format!("cannot create {}", plan.out.display()))?;
    write_new(&plan.out.join(&pdf_name), &pdf.bytes)?;
    write_new(&plan.out.join(CUSTODY_FILE), &custody_bytes)?;
    write_new(&plan.out.join(CSV_FILE), &csv_bytes)?;

    // Hash what is actually on disk, so the sums describe the files a court receives.
    let mut sums = String::new();
    for name in [pdf_name.as_str(), CUSTODY_FILE, CSV_FILE] {
        let hashed =
            hash_file(&plan.out.join(name), name).with_context(|| format!("cannot hash {name}"))?;
        sums.push_str(&format!("{}  {name}\n", hashed.sha256));
    }
    write_new(&plan.out.join(SUMS_FILE), sums.as_bytes())?;

    println!(
        "Exhibit {}: {} page(s), Bates {} to {}",
        plan.exhibit, pdf.page_count, pdf.bates_first, pdf.bates_last
    );
    println!("  {}", plan.out.join(&pdf_name).display());
    println!("    sha256 {}", pdf.sha256);
    println!("  {}", plan.out.join(CUSTODY_FILE).display());
    println!("  {}", plan.out.join(CSV_FILE).display());
    println!(
        "  {}  (check with: shasum -a 256 -c {SUMS_FILE})",
        plan.out.join(SUMS_FILE).display()
    );
    Ok(ExitCode::SUCCESS)
}

/// What the exhibit was cut to, in words: people (name and raw id), chats and the time
/// window with local and UTC instants.
fn describe_export_selection(people: &[Handle], chats: &[String], range: &Range, tz: Tz) -> String {
    let mut parts = Vec::new();
    if !people.is_empty() {
        let names: Vec<String> = people
            .iter()
            .map(|h| match h.display_name.as_deref() {
                Some(name) if !h.raw.is_empty() => format!("{name} ({})", h.raw),
                Some(name) => name.to_string(),
                None => h.raw.clone(),
            })
            .collect();
        parts.push(format!("every chat with {}", names.join(", ")));
    }
    if !chats.is_empty() {
        parts.push(format!("chats {}", chats.join(", ")));
    }
    format!(
        "{}; {}; times shown in {tz}",
        parts.join(" and "),
        range.describe(tz)
    )
}

/// Writes a file that must not exist yet.
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_plain() {
        assert!(check_label("A").is_ok());
        assert!(check_label("12-b").is_ok());
        assert!(check_label("").is_err());
        assert!(check_label("../x").is_err());
        assert!(check_label("A B").is_err());
    }
}
