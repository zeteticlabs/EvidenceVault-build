//! Commands that work on a case vault: create, info, tags, search, verify, tag.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use chrono_tz::Tz;
use ingest_imessage::handle_matches;
use vault_core::{Handle, KdfParams, MessageQuery, TAG_PRESETS, Vault};

use crate::FilterArgs;
use crate::output::{People, one_line};
use crate::secrets;
use crate::timeutil::{Range, local};

/// Opens a vault with the passphrase from the environment or a prompt.
pub fn open_vault(dir: &Path) -> Result<Vault> {
    let passphrase = secrets::vault_passphrase()?;
    Vault::open(dir, &passphrase)
        .with_context(|| format!("cannot open the case vault at {}", dir.display()))
}

/// `evault vault create`.
pub fn create(dir: &Path, case_name: &str, insecure_fast_kdf: bool) -> Result<ExitCode> {
    if case_name.trim().is_empty() {
        bail!("the case name is empty");
    }
    let passphrase = secrets::new_vault_passphrase()?;
    let params = if insecure_fast_kdf {
        eprintln!("Warning: test-only key derivation; never use this vault for a real case.");
        KdfParams::INSECURE_FAST_FOR_TESTS
    } else {
        KdfParams::DEFAULT
    };
    let vault = Vault::create_with_params(dir, case_name.trim(), &passphrase, params)
        .with_context(|| format!("cannot create a case vault at {}", dir.display()))?;
    println!(
        "Created case vault \"{}\" at {}",
        vault.case_name(),
        vault.dir().display()
    );
    println!(
        "Keep the passphrase somewhere safe: without it nobody, including you, can open this \
         vault."
    );
    Ok(ExitCode::SUCCESS)
}

/// `evault vault info`: case details and import history.
pub fn info(dir: &Path, tz: Tz) -> Result<ExitCode> {
    let vault = open_vault(dir)?;
    let config = vault.config();
    println!("Case:     {}", config.case_name);
    println!("Case id:  {}", config.case_id);
    println!("Created:  {}", local(config.created_at_utc, tz));
    println!("Folder:   {}", vault.dir().display());
    let records = vault.extraction_records()?;
    let messages = vault.messages(&MessageQuery::default())?;
    println!(
        "Holds {} message(s) in {} chat(s) from {} import(s).",
        messages.len(),
        vault.chats()?.len(),
        records.len()
    );
    for r in &records {
        println!();
        println!(
            "  Import {} on {} with {} {}",
            r.id,
            local(r.extracted_at_utc, tz),
            r.tool_name,
            r.tool_version
        );
        println!("    source: {}", r.source_path);
        if let Some(device) = &r.device {
            println!(
                "    device: {} ({}, iOS {})",
                device.device_name.as_deref().unwrap_or("unnamed"),
                device.product_type.as_deref().unwrap_or("unknown model"),
                device.ios_version.as_deref().unwrap_or("unknown")
            );
        }
        if let Some(selection) = &r.selection {
            println!("    selection: {selection}");
        }
        for f in &r.source_files {
            println!("    sha256 {}  {}", f.sha256, f.logical_path);
        }
        for note in &r.notes {
            println!("    note: {note}");
        }
    }
    let notes = vault.import_notes()?;
    if !notes.is_empty() {
        println!();
        println!("Vault notes:");
        for n in &notes {
            println!("  - {}", n.note);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `evault vault tags`.
pub fn tags(dir: &Path) -> Result<ExitCode> {
    let vault = open_vault(dir)?;
    for name in vault.tag_names()? {
        let tagged = vault.messages_with_tag(&name)?.len();
        let kind = if TAG_PRESETS.contains(&name.as_str()) {
            "built-in"
        } else {
            "custom"
        };
        println!("{name}  ({kind}, {tagged} message(s))");
    }
    Ok(ExitCode::SUCCESS)
}

/// Turns `--contact`, `--chat`, `--since`, `--until` into a vault query. Contacts match a
/// stored handle by phone digits, email, or contact name; an unknown contact or chat is an
/// error rather than an empty result, so a typo cannot pass for "no messages".
pub fn resolve_filter(
    vault: &Vault,
    filter: &FilterArgs,
    tz: Tz,
) -> Result<(MessageQuery, Vec<Handle>)> {
    let range = Range::parse(filter.since.as_deref(), filter.until.as_deref(), tz)?;
    let handles = vault.handles()?;
    let mut matched: Vec<Handle> = Vec::new();
    let mut keys = BTreeSet::new();
    for wanted in &filter.contacts {
        let hits: Vec<&Handle> = handles
            .iter()
            .filter(|h| {
                handle_matches(wanted, &h.key)
                    || h.display_name
                        .as_deref()
                        .is_some_and(|n| n.trim().eq_ignore_ascii_case(wanted.trim()))
            })
            .collect();
        if hits.is_empty() {
            bail!(
                "no one in this vault matches {wanted:?}; check the number or name, or import \
                 that conversation first"
            );
        }
        for h in hits {
            if keys.insert(h.key.clone()) {
                matched.push(h.clone());
            }
        }
    }
    if !filter.chats.is_empty() {
        let known: BTreeSet<String> = vault.chats()?.into_iter().map(|c| c.guid).collect();
        for guid in &filter.chats {
            if !known.contains(guid) {
                bail!("no chat {guid:?} in this vault");
            }
        }
    }
    let query = MessageQuery {
        chat_guids: filter.chats.clone(),
        handle_keys: keys.into_iter().collect(),
        since: range.since,
        until: range.until,
        text: None,
        limit: None,
    };
    Ok((query, matched))
}

/// `evault search`.
pub fn search(
    dir: &Path,
    text: &str,
    filter: &FilterArgs,
    limit: usize,
    tz: Tz,
) -> Result<ExitCode> {
    if text.trim().is_empty() {
        bail!("the search text is empty");
    }
    let vault = open_vault(dir)?;
    let (mut query, _) = resolve_filter(&vault, filter, tz)?;
    query.text = Some(text.to_string());
    query.limit = Some(limit.saturating_add(1));
    let mut found = vault.messages(&query)?;
    let more = found.len() > limit;
    found.truncate(limit);
    if found.is_empty() {
        println!("No messages match.");
        return Ok(ExitCode::SUCCESS);
    }
    let people = People::new(vault.handles()?);
    for m in &found {
        let who = people.label(if m.is_from_me {
            None
        } else {
            m.sender.as_deref()
        });
        println!("{}  {}", local(m.sent_utc, tz), who);
        let body = if m.unsent {
            "[unsent by the sender]".to_string()
        } else {
            one_line(m.text.as_deref().unwrap_or("[no text]"), 200)
        };
        println!("    {body}");
        println!(
            "    message {}  chat {}",
            m.guid,
            m.chat_guid.as_deref().unwrap_or("-")
        );
    }
    println!();
    println!(
        "{} message(s){}.",
        found.len(),
        if more {
            format!(" shown; more match, raise --limit (now {limit})")
        } else {
            String::new()
        }
    );
    Ok(ExitCode::SUCCESS)
}

/// `evault verify`: exits non-zero when anything does not check out.
pub fn verify(dir: &Path) -> Result<ExitCode> {
    let vault = open_vault(dir)?;
    let report = vault.verify().context("verification could not run")?;
    println!(
        "Stored files: {} checked, {} OK",
        report.blobs_checked, report.blobs_ok
    );
    for bad in &report.blobs_bad {
        println!("  ALTERED OR DAMAGED: {bad}");
    }
    for missing in &report.blobs_missing {
        println!("  MISSING: {missing}");
    }
    println!(
        "Messages: {} re-hashed from their stored rows, {} altered",
        report.messages_checked,
        report.messages_altered.len()
    );
    for guid in &report.messages_altered {
        println!("  ALTERED: message {guid}");
    }
    for guid in &report.attachments_without_bytes {
        println!("  ATTACHMENT CLAIMS BYTES THE VAULT DOES NOT HOLD: {guid}");
    }
    match report.raw_digest_matches {
        Some(true) => println!("Stored records: match the digest in the audit log"),
        Some(false) => println!(
            "Stored records: DO NOT match the digest in the audit log (records, people, \
             chats, messages or attachments were changed outside an import)"
        ),
        None => println!(
            "Stored records: no digest in the audit log yet (written by an earlier version)"
        ),
    }
    if report.audit_chain_ok {
        println!(
            "Audit log: {} entries, hash chain intact",
            report.audit_entries
        );
    } else {
        println!(
            "Audit log: {} entries, hash chain BROKEN{}",
            report.audit_entries,
            report
                .audit_first_bad_seq
                .map(|s| format!(" at entry {s}"))
                .unwrap_or_default()
        );
    }
    if report.is_ok() {
        println!("Result: OK");
        Ok(ExitCode::SUCCESS)
    } else {
        println!("Result: FAILED - this vault has been altered or damaged");
        Ok(ExitCode::FAILURE)
    }
}

/// `evault tag`.
pub fn tag(dir: &Path, message_guid: &str, tag: &str, remove: bool) -> Result<ExitCode> {
    let mut vault = open_vault(dir)?;
    let tag = tag.trim();
    if remove {
        if vault.remove_tag(message_guid, tag)? {
            println!("Removed tag \"{tag}\" from message {message_guid}.");
        } else {
            println!("Message {message_guid} did not have the tag \"{tag}\".");
        }
    } else if vault.add_tag(message_guid, tag)? {
        let kind = if TAG_PRESETS.contains(&tag) {
            ""
        } else {
            " (custom tag)"
        };
        println!("Tagged message {message_guid} \"{tag}\"{kind}.");
    } else {
        println!("Message {message_guid} already has the tag \"{tag}\".");
    }
    Ok(ExitCode::SUCCESS)
}
