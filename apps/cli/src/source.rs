//! Reading sources: listing backups, listing threads, and importing into a vault.
//!
//! Sources are only read. Backup files are extracted (decrypted when needed) into a private
//! working folder; a Mac `chat.db` is snapshotted into it before SQLite opens anything. The
//! working folder is deleted when the command ends.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use chrono_tz::Tz;
use ingest_imessage::{
    AttachmentSource, FetchResult, FsAttachmentSource, IngestOptions, ThreadSummary,
};
use ios_backup::{Backup, BackupSummary, well_known};
use vault_core::{DeviceInfo, ExtractionRecord, HashedFile, SourceKind, Vault, snapshot_sqlite};

use crate::output::{Progress, describe_handle, stage};
use crate::timeutil::{Range, local};
use crate::workdir::WorkDir;
use crate::{NOT_LEGAL_ADVICE, SourceArgs, SourceExtras, TOOL_NAME, TOOL_VERSION, secrets};

// ------------------------------------------------------------------------- backups

/// `evault backups`: lists the backups found in `root` (default: this computer's folder).
pub fn backups(root: Option<&Path>, tz: Tz) -> Result<ExitCode> {
    let root = match root {
        Some(r) => r.to_path_buf(),
        None => match ios_backup::default_backup_root() {
            Some(r) => r,
            None => {
                println!("No iPhone backup folder was found on this computer.");
                for candidate in ios_backup::candidate_backup_roots() {
                    println!("  looked in {}", candidate.display());
                }
                println!(
                    "Make a backup in Finder (Mac) or Apple Devices / iTunes (Windows), or pass \
                     --root PATH."
                );
                return Ok(ExitCode::SUCCESS);
            }
        },
    };
    let found = ios_backup::discover(&root)
        .with_context(|| format!("cannot list backups in {}", root.display()))?;
    if found.is_empty() {
        println!("No backups in {}.", root.display());
        return Ok(ExitCode::SUCCESS);
    }
    println!("{} backup(s) in {}:", found.len(), root.display());
    for b in &found {
        print_backup(b, tz);
    }
    Ok(ExitCode::SUCCESS)
}

fn print_backup(b: &BackupSummary, tz: Tz) {
    let d = &b.device;
    let unknown = || "unknown".to_string();
    println!();
    println!(
        "  {}",
        d.device_name
            .clone()
            .unwrap_or_else(|| "Unnamed device".into())
    );
    println!(
        "    model {}, iOS {}",
        d.product_type.clone().unwrap_or_else(unknown),
        d.ios_version.clone().unwrap_or_else(unknown)
    );
    println!(
        "    backed up {}",
        b.last_backup_utc
            .map(|t| local(t, tz))
            .unwrap_or_else(unknown)
    );
    println!(
        "    encrypted: {}",
        if b.encrypted {
            "yes (the backup password is needed)"
        } else {
            "no"
        }
    );
    if let Some(state) = b.snapshot_state.as_deref().filter(|s| *s != "finished") {
        println!("    note: the backup did not finish (state {state})");
    }
    if let Some(problem) = &b.problem {
        println!("    problem: {problem}");
    }
    println!("    path: {}", b.path.display());
}

// ------------------------------------------------------------------------- opening

/// A source made ready inside the working folder.
struct Prepared {
    /// The Messages database to read (a copy in the working folder).
    sms_db: PathBuf,
    /// The contacts database to read, if there is one.
    address_book: Option<PathBuf>,
    /// The custody record so far: source kind, path, device, source hashes, notes.
    record: ExtractionRecord,
    /// Where attachment bytes come from.
    origin: Origin,
}

enum Origin {
    Backup(Box<BackupAttachments>),
    Folder(FsAttachmentSource),
}

impl Origin {
    fn source(&self) -> &dyn AttachmentSource {
        match self {
            Origin::Backup(b) => b.as_ref(),
            Origin::Folder(f) => f,
        }
    }

    /// Notes the source collected while fetching (backup size disagreements and the like).
    fn take_notes(&self) -> Vec<String> {
        match self {
            Origin::Backup(b) => b.notes.take(),
            Origin::Folder(_) => Vec::new(),
        }
    }
}

/// Opens the source the user chose and copies what is needed into `work`.
fn prepare(source: &SourceArgs, extra: &SourceExtras, work: &Path) -> Result<Prepared> {
    match (&source.backup, &source.chat_db) {
        (Some(path), None) => {
            if extra.address_book.is_some() || extra.attachments.is_some() {
                bail!(
                    "--address-book and --attachments only apply to --chat-db; a backup \
                     carries its own"
                );
            }
            prepare_backup(path, work)
        }
        (None, Some(path)) => prepare_chat_db(path, extra, work),
        _ => bail!("choose exactly one source: --backup PATH or --chat-db PATH"),
    }
}

fn prepare_backup(path: &Path, work: &Path) -> Result<Prepared> {
    let summary = ios_backup::summarize(path).ok_or_else(|| {
        anyhow!(
            "{} is not an iPhone backup folder (it has no Info.plist or Manifest.plist)",
            path.display()
        )
    })?;
    let password = if summary.encrypted {
        Some(secrets::backup_password()?)
    } else {
        None
    };
    stage(if summary.encrypted {
        "Unlocking the encrypted backup (this can take a few seconds)..."
    } else {
        "Opening the backup..."
    });
    let backup = Backup::open(path, password, &work.join("manifest"))
        .with_context(|| format!("cannot open the backup at {}", path.display()))?;

    let mut record = new_record(
        backup.source_kind(),
        path,
        Some(backup.info().clone()),
        backup.source_hashes(),
    );
    record.notes.extend(backup.warnings().iter().cloned());

    stage("Copying the Messages database out of the backup...");
    let dest = work.join("source");
    let sms_db =
        extract_database(&backup, well_known::SMS_DB, &dest, &mut record)?.ok_or_else(|| {
            anyhow!(
                "this backup has no Messages database ({}/{}); was Messages turned off on \
                 the phone?",
                well_known::SMS_DB.0,
                well_known::SMS_DB.1
            )
        })?;
    let address_book = extract_database(&backup, well_known::ADDRESS_BOOK, &dest, &mut record)?;
    if address_book.is_none() {
        record.notes.push(
            "The backup has no contacts database; people are shown by phone number or email \
             only."
                .into(),
        );
    }
    Ok(Prepared {
        sms_db,
        address_book,
        record,
        origin: Origin::Backup(Box::new(BackupAttachments {
            backup,
            notes: RefCell::new(Vec::new()),
        })),
    })
}

/// Extracts one database and its `-wal` (when the backup has one) into `dest_dir`, listing
/// every hash (plaintext and, for encrypted backups, the stored ciphertext) in the record.
///
/// The `-wal` is extracted whenever the manifest lists it, whatever size the manifest
/// records: for live databases that size often disagrees with the stored bytes, and a WAL
/// can hold messages, edits and unsends found nowhere else. An empty one is harmless.
fn extract_database(
    backup: &Backup,
    (domain, relative): (&str, &str),
    dest_dir: &Path,
    record: &mut ExtractionRecord,
) -> Result<Option<PathBuf>> {
    let Some(entry) = backup
        .find(domain, relative)
        .with_context(|| format!("cannot look up {domain}/{relative}"))?
    else {
        return Ok(None);
    };
    let name = safe_file_name(relative);
    let db_path = dest_dir.join(&name);
    let mut extract = |entry: &ios_backup::FileEntry, dest: &Path| -> Result<()> {
        let ex = backup
            .extract_detailed(entry, dest)
            .with_context(|| format!("cannot copy {} out of the backup", entry.logical_path()))?;
        record.source_files.push(ex.plaintext);
        record.source_files.extend(ex.ciphertext);
        if let Some(note) = ex.note {
            record
                .notes
                .push(format!("{}: {note}", entry.logical_path()));
        }
        Ok(())
    };
    extract(&entry, &db_path)?;
    let wal = format!("{relative}-wal");
    if let Some(wal_entry) = backup
        .find(domain, &wal)
        .with_context(|| format!("cannot look up {domain}/{wal}"))?
    {
        extract(&wal_entry, &dest_dir.join(format!("{name}-wal")))?;
    }
    Ok(Some(db_path))
}

fn prepare_chat_db(path: &Path, extra: &SourceExtras, work: &Path) -> Result<Prepared> {
    if !path.is_file() {
        bail!("{} is not a file", path.display());
    }
    stage("Copying the Messages database...");
    let (sms_db, hashes) = snapshot_sqlite(path, &work.join("source"))
        .with_context(|| format!("cannot copy {}", path.display()))?;
    let kind = if path.file_name().is_some_and(|n| n == "chat.db") {
        SourceKind::MacMessagesDb
    } else {
        SourceKind::RawMessagesDb
    };
    let mut record = new_record(kind, path, None, hashes);

    let attachments_root = match &extra.attachments {
        Some(dir) => dir.clone(),
        None => path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    if !attachments_root.join("Attachments").is_dir() && extra.attachments.is_none() {
        record.notes.push(format!(
            "No Attachments folder next to {}; attachments are listed but their files are \
             marked missing.",
            path.display()
        ));
    }
    if extra.address_book.is_none() {
        record.notes.push(
            "No contacts database was given (--address-book); people are shown by phone \
             number or email only."
                .into(),
        );
    }
    Ok(Prepared {
        sms_db,
        address_book: extra.address_book.clone(),
        record,
        origin: Origin::Folder(FsAttachmentSource::new(attachments_root)),
    })
}

/// A new custody record for this run.
fn new_record(
    source_kind: SourceKind,
    source_path: &Path,
    device: Option<DeviceInfo>,
    source_files: Vec<HashedFile>,
) -> ExtractionRecord {
    let shown_path = std::path::absolute(source_path).unwrap_or_else(|_| source_path.into());
    ExtractionRecord {
        id: uuid::Uuid::new_v4().to_string(),
        tool_name: TOOL_NAME.to_string(),
        tool_version: TOOL_VERSION.to_string(),
        extracted_at_utc: Utc::now(),
        source_kind,
        source_path: shown_path.display().to_string(),
        device,
        source_files,
        host: Some(host_description()),
        selection: None,
        notes: Vec::new(),
    }
}

/// The last path segment, made safe to use as a file name.
fn safe_file_name(relative: &str) -> String {
    match relative.rsplit('/').next() {
        Some(name) if !name.is_empty() && name != "." && name != ".." => name.to_string(),
        _ => "file".to_string(),
    }
}

/// `macOS 27.2 (26C5) aarch64`, `Ubuntu 24.04 LTS x86_64`, `windows x86_64`.
fn host_description() -> String {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let detail = match os {
        "macos" => macos_version().map(|v| format!("macOS {v}")),
        "linux" => linux_name(),
        _ => None,
    };
    format!("{} {arch}", detail.unwrap_or_else(|| os.to_string()))
}

fn macos_version() -> Option<String> {
    let value = plist::Value::from_file("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let dict = value.as_dictionary()?;
    let version = dict.get("ProductVersion")?.as_string()?;
    Some(
        match dict.get("ProductBuildVersion").and_then(|b| b.as_string()) {
            Some(build) => format!("{version} ({build})"),
            None => version.to_string(),
        },
    )
}

fn linux_name() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
        .map(|v| v.trim_matches('"').to_string())
}

// ------------------------------------------------------------------- attachments

/// Finds attachments inside an iPhone backup: `~/Library/SMS/Attachments/...` maps to
/// `MediaDomain` `Library/SMS/Attachments/...`, decrypted when the backup is encrypted.
struct BackupAttachments {
    backup: Backup,
    notes: RefCell<Vec<String>>,
}

impl AttachmentSource for BackupAttachments {
    fn fetch(&self, device_path: &str, dest_dir: &Path) -> FetchResult {
        let Some(entry) = self.backup.find_device_path(device_path)? else {
            return Ok(None);
        };
        let dest = dest_dir.join(safe_file_name(&entry.relative_path));
        let ex = self.backup.extract_detailed(&entry, &dest)?;
        if let Some(note) = ex.note {
            self.notes
                .borrow_mut()
                .push(format!("{}: {note}", entry.logical_path()));
        }
        Ok(Some((ex.path, ex.plaintext)))
    }
}

/// Counts every attachment fetched, for the progress line.
struct Counted<'a> {
    inner: &'a dyn AttachmentSource,
    progress: &'a Progress,
}

impl AttachmentSource for Counted<'_> {
    fn fetch(&self, device_path: &str, dest_dir: &Path) -> FetchResult {
        self.progress.tick();
        self.inner.fetch(device_path, dest_dir)
    }
}

// ------------------------------------------------------------------------- threads

/// `evault threads`: the conversations in a source, most messages first.
pub fn threads(source: &SourceArgs, extra: &SourceExtras, tz: Tz) -> Result<ExitCode> {
    // Every copy of the source (decrypted backup files, and the snapshots the listing
    // takes) lives inside one watched working folder, so Ctrl-C removes them all.
    let work = WorkDir::create(extra.work_dir.as_deref(), &source_roots(source))?;
    let scratch = work.path().join("threads");
    let result = match (&source.backup, &source.chat_db) {
        (Some(_), None) => prepare(source, extra, work.path()).and_then(|prepared| {
            ingest_imessage::list_threads_in(
                &prepared.sms_db,
                prepared.address_book.as_deref(),
                Some(&scratch),
            )
            .context("cannot read the Messages database")
        }),
        (None, Some(db)) => {
            ingest_imessage::list_threads_in(db, extra.address_book.as_deref(), Some(&scratch))
                .with_context(|| format!("cannot read {}", db.display()))
        }
        _ => Err(anyhow!(
            "choose exactly one source: --backup PATH or --chat-db PATH"
        )),
    };
    let cleaned = work.finish();
    let list = result?;
    cleaned?;
    print_threads(&list, tz);
    Ok(ExitCode::SUCCESS)
}

fn print_threads(list: &[ThreadSummary], tz: Tz) {
    if list.is_empty() {
        println!("No conversations found.");
        return;
    }
    println!("{} conversation(s), most messages first:", list.len());
    for (i, t) in list.iter().enumerate() {
        let span = match (t.first_utc, t.last_utc) {
            (Some(a), Some(b)) => format!("{} to {}", local(a, tz), local(b, tz)),
            _ => "no dated messages".to_string(),
        };
        println!();
        println!(
            "{:>3}. {} ({} message{}{})",
            i + 1,
            t.label(),
            t.message_count,
            if t.message_count == 1 { "" } else { "s" },
            if t.is_group { ", group" } else { "" }
        );
        if !t.participants.is_empty() {
            let people: Vec<String> = t.participants.iter().map(describe_handle).collect();
            println!("     with: {}", people.join("; "));
        }
        println!("     {span}");
        println!("     chat: {}", t.chat_guid);
    }
    println!();
    println!("Import one with: evault import --vault DIR ... --chat GUID (or --contact NUMBER)");
}

// -------------------------------------------------------------------------- import

/// Everything `evault import` was asked to do.
pub struct ImportPlan<'a> {
    pub vault: &'a Path,
    pub source: &'a SourceArgs,
    pub extra: &'a SourceExtras,
    pub contacts: &'a [String],
    pub chats: &'a [String],
    pub range: Range,
    pub tz: Tz,
}

/// `evault import`: extracts the chosen conversations and stores them in the vault.
pub fn import(plan: &ImportPlan<'_>) -> Result<ExitCode> {
    eprintln!("{NOT_LEGAL_ADVICE}");
    // Unlock the vault first, so a wrong passphrase stops before anything is decrypted.
    let passphrase = secrets::vault_passphrase()?;
    let mut vault = Vault::open(plan.vault, &passphrase)
        .with_context(|| format!("cannot open the case vault at {}", plan.vault.display()))?;
    drop(passphrase);

    let work = WorkDir::create(plan.extra.work_dir.as_deref(), &source_roots(plan.source))?;
    let result = import_in(plan, &mut vault, work.path());
    // The working folder is deleted whether the import worked or not.
    let cleaned = work.finish();
    let code = result?;
    cleaned?;
    eprintln!("Temporary decrypted files deleted.");
    Ok(code)
}

fn import_in(plan: &ImportPlan<'_>, vault: &mut Vault, work: &Path) -> Result<ExitCode> {
    let mut prepared = prepare(plan.source, plan.extra, work)?;
    prepared.record.selection = Some(describe_selection(plan));

    let options = IngestOptions {
        chat_guids: plan.chats.to_vec(),
        handles: plan.contacts.to_vec(),
        since: plan.range.since,
        until: plan.range.until,
    };
    let progress = Progress::new("Attachments copied");
    let counted = Counted {
        inner: prepared.origin.source(),
        progress: &progress,
    };

    stage("Reading messages and copying their attachments...");
    let record = prepared.record.clone();
    let mut extraction = ingest_imessage::ingest(
        &prepared.sms_db,
        prepared.address_book.as_deref(),
        &options,
        &counted,
        &work.join("ingest"),
        record,
    )
    .context("cannot read the Messages database")?;
    progress.finish();
    extraction.record.notes.extend(prepared.origin.take_notes());

    if extraction.messages.is_empty() {
        for note in &extraction.record.notes {
            eprintln!("  note: {note}");
        }
        bail!(
            "no messages matched this selection, so nothing was imported; `evault threads` \
             lists what the source holds"
        );
    }

    stage("Encrypting into the case vault...");
    let summary = vault
        .import_extraction(&extraction)
        .context("the import into the vault failed; the vault is unchanged")?;

    println!(
        "Imported into case \"{}\" (extraction record {}):",
        vault.case_name(),
        summary.record_id
    );
    println!(
        "  messages:    {} new, {} already in the vault{}",
        summary.messages_added,
        summary.messages_already_present,
        if summary.messages_changed > 0 {
            format!(
                " ({} differ from the stored copy)",
                summary.messages_changed
            )
        } else {
            String::new()
        }
    );
    println!(
        "  attachments: {} new, {} already in the vault, {} missing from the source",
        summary.attachments_added, summary.attachments_already_present, summary.attachments_missing
    );
    println!(
        "  people: {} new, chats: {} new, encrypted files stored: {}",
        summary.handles_added, summary.chats_added, summary.blobs_stored
    );
    if summary.hash_mismatches > 0 {
        println!(
            "  WARNING: {} file(s) did not match their recorded SHA-256 and were not stored",
            summary.hash_mismatches
        );
    }
    println!("  selection: {}", describe_selection(plan));
    print_notes(
        "notes kept with the custody record",
        &extraction.record.notes,
    );
    print_notes("notes from the vault", &summary.notes);
    Ok(ExitCode::SUCCESS)
}

fn print_notes(heading: &str, notes: &[String]) {
    const SHOWN: usize = 15;
    if notes.is_empty() {
        return;
    }
    println!("  {heading} ({}):", notes.len());
    for note in notes.iter().take(SHOWN) {
        println!("    - {note}");
    }
    if notes.len() > SHOWN {
        println!("    ... `evault vault info` lists them all");
    }
}

/// What the user selected, in words, for the custody record.
fn describe_selection(plan: &ImportPlan<'_>) -> String {
    let mut parts = Vec::new();
    if !plan.contacts.is_empty() {
        parts.push(format!(
            "every chat with {}",
            plan.contacts
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !plan.chats.is_empty() {
        parts.push(format!("chats {}", plan.chats.join(", ")));
    }
    if parts.is_empty() {
        parts.push("all chats".to_string());
    }
    format!(
        "{}; {}; times shown in {}",
        parts.join(" and "),
        plan.range.describe(plan.tz),
        plan.tz
    )
}

/// The folders a working folder must stay out of.
fn source_roots(source: &SourceArgs) -> Vec<&Path> {
    let mut roots = Vec::new();
    if let Some(b) = &source.backup {
        roots.push(b.as_path());
    }
    if let Some(db) = &source.chat_db
        && let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty())
    {
        roots.push(parent);
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_never_escape() {
        assert_eq!(safe_file_name("Library/SMS/sms.db"), "sms.db");
        assert_eq!(safe_file_name("a/.."), "file");
        assert_eq!(safe_file_name("a/"), "file");
        assert_eq!(safe_file_name("IMG_0001.PNG"), "IMG_0001.PNG");
    }

    #[test]
    fn host_is_described() {
        let host = host_description();
        assert!(host.ends_with(std::env::consts::ARCH));
    }
}
