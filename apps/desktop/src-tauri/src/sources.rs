//! Message sources: finding backups and the Mac's Messages database, opening one into a
//! session (decrypting what is needed into a private work folder), listing its
//! conversations, and the import job.
//!
//! The opening and attachment logic is copied from `apps/cli/src/source.rs` (the CLI is not
//! restructured in Phase 2): same custody record, same `-wal` handling, same backup
//! attachment lookup.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use ingest_imessage::{
    AttachmentSource, FetchResult, FsAttachmentSource, IngestOptions, ThreadSummary,
};
use ingest_whatsapp::{BackupMedia, WhatsAppApp};
use ios_backup::{Backup, BackupSummary, well_known};
use tempfile::TempDir;
use vault_core::{
    DeviceInfo, ExtractionRecord, HashedFile, ImportSummary, MessageExtraction, SecretString,
    SourceKind, snapshot_sqlite,
};

use crate::core::{Core, JobCtx, JobKind};
use crate::error::{ApiError, ApiResult, ErrorCode, needs_full_disk_access};
use crate::types::{
    ChatExportChoices, ChatExportInfo, DiscoveredSources, FoundBackup, ImportDone, ImportProgress,
    ImportSelection, ImportStage, JobStarted, MacMessages, MacMessagesState, RecordingImportCounts,
    SourceSessionInfo, SourceSpec, path_string,
};
use crate::util::{TOOL_NAME, TOOL_VERSION, host_description, lock, parse_tz, safe_file_name};

/// Steps shown when macOS blocks Messages.
pub const FULL_DISK_ACCESS_STEPS: [&str; 3] = [
    "Open System Settings, then Privacy & Security, then Full Disk Access.",
    "Turn on Evidence Vault in the list (use + to add it if it isn't there).",
    "Quit and reopen Evidence Vault, then come back to this step.",
];

// ------------------------------------------------------------------------- discovery

impl Core {
    /// Where backups are looked for.
    fn backup_root(&self) -> Option<PathBuf> {
        match &self.opts.backup_root {
            Some(root) => Some(root.clone()),
            None => ios_backup::default_backup_root(),
        }
    }

    /// The Mac Messages folder (`~/Library/Messages`).
    fn mac_messages_dir(&self) -> Option<PathBuf> {
        if let Some(dir) = &self.opts.mac_messages_dir {
            return Some(dir.clone());
        }
        if !cfg!(target_os = "macos") {
            return None;
        }
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Messages"))
    }

    /// `sources_discover()`.
    pub fn sources_discover(&self) -> DiscoveredSources {
        let root = self.backup_root();
        let mut blocked = false;
        let mut backups = match &root {
            Some(r) => match fs::read_dir(r) {
                // macOS guards the backups folder like ~/Library/Messages: without Full Disk
                // Access it cannot be listed. Say so rather than "no backups found".
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    blocked = cfg!(target_os = "macos");
                    Vec::new()
                }
                _ => ios_backup::discover(r).unwrap_or_default(),
            },
            // The default folder may also be hidden from even a plain look.
            None => {
                blocked = cfg!(target_os = "macos")
                    && self.opts.backup_root.is_none()
                    && ios_backup::candidate_backup_roots().iter().any(|p| {
                        fs::metadata(p).is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
                    });
                Vec::new()
            }
        };
        // Windows has two backup folders (iTunes from Apple's website, and Apple Devices or
        // Microsoft Store iTunes): list the backups in every one that exists.
        if self.opts.backup_root.is_none() {
            for other in ios_backup::candidate_backup_roots() {
                if Some(&other) != root.as_ref() && other.is_dir() {
                    backups.extend(ios_backup::discover(&other).unwrap_or_default());
                }
            }
            backups.sort_by(|a, b| {
                b.last_backup_utc
                    .cmp(&a.last_backup_utc)
                    .then_with(|| a.path.cmp(&b.path))
            });
        }
        DiscoveredSources {
            backups: backups.iter().map(found_backup).collect(),
            backup_root: root.as_deref().map(path_string),
            backups_need_full_disk_access: blocked,
            backup_help_steps: if blocked {
                FULL_DISK_ACCESS_STEPS
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            } else {
                Vec::new()
            },
            mac_messages: self.mac_messages(),
        }
    }

    fn mac_messages(&self) -> MacMessages {
        let Some(dir) = self.mac_messages_dir() else {
            return MacMessages {
                path: None,
                state: MacMessagesState::NotFound,
                help_steps: Vec::new(),
            };
        };
        let db = dir.join("chat.db");
        let state = match fs::File::open(&db) {
            Ok(_) => MacMessagesState::Readable,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                MacMessagesState::NeedsFullDiskAccess
            }
            // The folder itself can be hidden by the same permission.
            Err(_) if fs::read_dir(&dir).is_err() && dir.exists() => {
                MacMessagesState::NeedsFullDiskAccess
            }
            Err(_) => MacMessagesState::NotFound,
        };
        MacMessages {
            path: (state != MacMessagesState::NotFound).then(|| path_string(&db)),
            help_steps: if state == MacMessagesState::NeedsFullDiskAccess {
                FULL_DISK_ACCESS_STEPS
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            } else {
                Vec::new()
            },
            state,
        }
    }
}

fn found_backup(b: &BackupSummary) -> FoundBackup {
    let mut problems: Vec<String> = Vec::new();
    if let Some(state) = b.snapshot_state.as_deref().filter(|s| *s != "finished") {
        problems.push(format!(
            "This backup did not finish (its state is \"{state}\"). Messages may be missing; \
             make a new backup if you can."
        ));
    }
    if let Some(p) = &b.problem {
        problems.push(format!("Part of this backup could not be read: {p}."));
    }
    FoundBackup {
        path: path_string(&b.path),
        device: b.device.clone(),
        encrypted: b.encrypted,
        last_backup_utc: b.last_backup_utc,
        problem: (!problems.is_empty()).then(|| problems.join(" ")),
    }
}

// ------------------------------------------------------------------------- sessions

/// An opened source: its decrypted copies live in `work` until the session is dropped.
pub struct Session {
    prepared: Prepared,
    threads: Option<Vec<ThreadSummary>>,
    /// Voice Memos found in a backup (read when it was opened).
    pub(crate) voice_memos: Option<ingest_recordings::VoiceMemosFound>,
    /// Why the Voice Memos list in a backup could not be read, when it could not.
    pub(crate) voice_memos_error: Option<String>,
    // Declared last so the folder is deleted after everything that reads from it.
    work: TempDir,
}

impl Session {
    fn work(&self) -> &Path {
        self.work.path()
    }
}

/// A source made ready inside the work folder.
struct Prepared {
    /// The Messages database to read (a copy in the work folder). `None` for a backup that
    /// holds WhatsApp but no Messages database.
    sms_db: Option<PathBuf>,
    /// The contacts database to read, if there is one.
    address_book: Option<PathBuf>,
    /// The custody record so far: source kind, path, device, source hashes, notes.
    record: ExtractionRecord,
    /// Where attachment bytes come from.
    origin: Origin,
    /// WhatsApp (and WhatsApp Business) found in a backup, each imported as its own record.
    whatsapp: Vec<WhatsAppPrepared>,
}

/// One WhatsApp app's database copied out of a backup.
struct WhatsAppPrepared {
    app: WhatsAppApp,
    /// The decrypted `ChatStorage.sqlite` in the work folder.
    chat_storage: PathBuf,
    /// The phone's contacts, copied for this app's names.
    address_book: Option<PathBuf>,
    /// The custody record so far (the backup's own files plus WhatsApp's database).
    record: ExtractionRecord,
    /// Chat GUIDs listed for this app (filled by `source_threads`).
    chat_guids: Option<HashSet<String>>,
}

impl WhatsAppPrepared {
    fn threads(&self, scratch: &Path) -> ApiResult<Vec<ThreadSummary>> {
        let mut listed = ingest_whatsapp::list_threads(
            &self.chat_storage,
            self.address_book.as_deref(),
            scratch,
        )?;
        for t in &mut listed {
            t.chat_guid = app_chat_guid(self.app, &t.chat_guid);
        }
        Ok(listed)
    }
}

/// WhatsApp Business chats get their own GUIDs (`whatsapp:business:<jid>`), so a person she
/// chatted with in both apps is two conversations, not one.
pub(crate) const BUSINESS_GUID_PREFIX: &str = "whatsapp:business:";

/// The case's GUID for a chat GUID from `ingest-whatsapp` (`whatsapp:<jid>`).
fn app_chat_guid(app: WhatsAppApp, guid: &str) -> String {
    match (app, guid.strip_prefix(ingest_whatsapp::CHAT_GUID_PREFIX)) {
        (WhatsAppApp::Business, Some(jid)) => format!("{BUSINESS_GUID_PREFIX}{jid}"),
        _ => guid.to_string(),
    }
}

/// The reverse of [`app_chat_guid`].
fn crate_chat_guid(app: WhatsAppApp, guid: &str) -> String {
    match (app, guid.strip_prefix(BUSINESS_GUID_PREFIX)) {
        (WhatsAppApp::Business, Some(jid)) => {
            format!("{}{jid}", ingest_whatsapp::CHAT_GUID_PREFIX)
        }
        _ => guid.to_string(),
    }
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

    fn take_notes(&self) -> Vec<String> {
        match self {
            Origin::Backup(b) => b.notes.take(),
            Origin::Folder(_) => Vec::new(),
        }
    }

    fn backup(&self) -> Option<&Backup> {
        match self {
            Origin::Backup(b) => Some(&b.backup),
            Origin::Folder(_) => None,
        }
    }
}

impl Core {
    /// `source_open(spec, password)`: opens the source once and keeps it as a session.
    ///
    /// Needs an unlocked case. If the case locks while the source is still being opened (an
    /// encrypted backup takes seconds), the decrypted copies are deleted and nothing is kept.
    pub fn source_open(
        &self,
        spec: &SourceSpec,
        password: Option<SecretString>,
    ) -> ApiResult<SourceSessionInfo> {
        let opened_in = self.generation();
        if !self.is_unlocked() {
            return Err(ApiError::no_case());
        }
        let work = tempfile::Builder::new()
            .prefix("evault-source-")
            .tempdir_in(&self.opts.work_root)
            .map_err(|e| ApiError::io("create a private work folder", &e))?;
        let tz = parse_tz(&self.settings().default_timezone).unwrap_or(chrono_tz::UTC);
        let (prepared, label, device) = match spec {
            SourceSpec::Backup { path } => {
                let path = PathBuf::from(path);
                let prepared = prepare_backup(&path, password, work.path())?;
                let device = prepared.record.device.clone();
                let label = backup_label(device.as_ref(), tz);
                (prepared, label, device)
            }
            SourceSpec::MacMessages => {
                let dir = self.mac_messages_dir().ok_or_else(|| {
                    ApiError::new(
                        ErrorCode::Unsupported,
                        "Messages on this computer can only be read on a Mac.",
                    )
                })?;
                // A chosen Messages folder (tests) never borrows this Mac's own contacts.
                let contacts = if self.opts.mac_messages_dir.is_some() {
                    None
                } else {
                    mac_address_book()
                };
                let prepared = prepare_chat_db(
                    &dir.join("chat.db"),
                    Some(&dir),
                    contacts.as_deref(),
                    work.path(),
                )?;
                (prepared, "Messages on this Mac".to_string(), None)
            }
            SourceSpec::MessagesDb { path } => {
                let path = PathBuf::from(path);
                let prepared = prepare_chat_db(&path, None, None, work.path())?;
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "messages file".into());
                (prepared, format!("Messages file \"{name}\""), None)
            }
        };
        // Voice Memos are looked for once, when a backup opens (copies the small databases).
        // A list that cannot be read is kept as an error, never shown as "no Voice Memos".
        let (voice_memos, voice_memos_error) = match prepared
            .origin
            .backup()
            .map(|b| ingest_recordings::find_voice_memos(b, work.path(), tz))
        {
            Some(Ok(found)) => (Some(found), None),
            Some(Err(e)) => (None, Some(e.to_string())),
            None => (None, None),
        };
        let info = SourceSessionInfo {
            voice_memos: voice_memos
                .as_ref()
                .map_or(0, |v| v.recordings.len() as u64),
            session: format!("src-{}", uuid::Uuid::new_v4().simple()),
            label,
            kind: prepared.record.source_kind.clone(),
            device,
            has_messages: prepared.sms_db.is_some(),
            whatsapp: prepared
                .whatsapp
                .iter()
                .map(|w| w.app.label().to_string())
                .collect(),
        };
        let session = Session {
            prepared,
            threads: None,
            voice_memos,
            voice_memos_error,
            work,
        };
        self.keep_session(opened_in, &info.session, session)?;
        Ok(info)
    }

    /// Stores a freshly opened session, unless the case was locked since `opened_in`: then
    /// the session (and its decrypted work folder) is dropped at once.
    pub(crate) fn keep_session(&self, opened_in: u64, id: &str, session: Session) -> ApiResult<()> {
        let mut sessions = lock(&self.sessions);
        // `lock_case` moves the generation on before it empties `sessions`, so checking it
        // while holding `sessions` means a lock either sees this session or refuses it here.
        if self.generation() != opened_in || !self.is_unlocked() {
            drop(sessions);
            drop(session);
            return Err(ApiError::new(
                ErrorCode::NoCaseOpen,
                "The case was locked while the source was opening, so it was closed again. \
                 Unlock the case and choose it again.",
            ));
        }
        sessions.insert(id.to_string(), Arc::new(Mutex::new(session)));
        Ok(())
    }

    pub(crate) fn session(&self, id: &str) -> ApiResult<Arc<Mutex<Session>>> {
        lock(&self.sessions)
            .get(id)
            .cloned()
            .ok_or_else(|| ApiError::not_found("That source was closed. Please choose it again."))
    }

    /// `source_threads(session)`: conversations ranked by message count, with contact names.
    pub fn source_threads(&self, id: &str) -> ApiResult<Vec<ThreadSummary>> {
        if !self.is_unlocked() {
            return Err(ApiError::no_case());
        }
        let session = self.session(id)?;
        let mut s = lock(&session);
        if let Some(threads) = &s.threads {
            return Ok(threads.clone());
        }
        let scratch = s.work().join("threads");
        fs::create_dir_all(&scratch).map_err(|e| ApiError::io("create a work folder", &e))?;
        let listed = list_all_threads(&mut s.prepared, &scratch);
        let _ = fs::remove_dir_all(&scratch);
        let mut threads = listed?;
        // Messages and WhatsApp side by side, most messages first.
        threads.sort_by_key(|t| std::cmp::Reverse(t.message_count));
        s.threads = Some(threads.clone());
        Ok(threads)
    }

    /// `chat_export_preview(path)`: what a WhatsApp "Export chat" file holds, so she can say
    /// which name is hers before anything is imported.
    pub fn chat_export_preview(&self, path: &Path) -> ApiResult<ChatExportInfo> {
        if !self.is_unlocked() {
            return Err(ApiError::no_case());
        }
        let mut preview = ingest_whatsapp::preview_chat_export(path)?;
        // No date settles the order: start from how this computer writes dates (the phone is
        // most likely set up the same way), and the screen asks her to confirm.
        if preview.date_order_guessed
            && let Some(order) = crate::util::system_date_order()
            && order != ingest_whatsapp::DateOrder::YearFirst
            && order != preview.date_order
        {
            preview.date_order = order;
            preview.date_order_note = format!(
                "No date in the file tells day/month from month/day (every day is 12 or less), \
                 so dates were read the way this computer writes them ({}). Check a date you \
                 remember.",
                match order {
                    ingest_whatsapp::DateOrder::DayFirst => "day/month",
                    _ => "month/day",
                }
            );
        }
        let same_chat_from_backup = self
            .with_vault(|open| same_chat_in_backup(&open.vault, &preview))
            .unwrap_or(None);
        Ok(ChatExportInfo {
            same_chat_from_backup,
            path: path_string(path),
            file_name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            preview,
            warning: ingest_whatsapp::CHAT_EXPORT_WARNING.to_string(),
            time_zone: crate::util::system_timezone(),
        })
    }

    /// `chat_export_import(path, choices)`: imports a WhatsApp chat export as its own
    /// (weaker) record, with her name, time zone and date order. Events as for `import_start`.
    pub fn chat_export_import(
        self: &Arc<Self>,
        path: PathBuf,
        choices: ChatExportChoices,
    ) -> ApiResult<JobStarted> {
        self.with_vault(|_| Ok(()))?;
        let tz = match choices.time_zone.as_deref() {
            Some(name) => parse_tz(name)?,
            None => parse_tz(&crate::util::system_timezone()).unwrap_or(chrono_tz::UTC),
        };
        self.start_job(JobKind::Import, move |core, ctx| {
            let result = run_chat_export_import(core, ctx, &path, choices, tz);
            let done = match result {
                Ok(summary) => ImportDone {
                    job: ctx.id.clone(),
                    summary: Some(summary),
                    recordings: None,
                    error: None,
                },
                Err(err) => ImportDone {
                    job: ctx.id.clone(),
                    summary: None,
                    recordings: None,
                    error: Some(err),
                },
            };
            core.emit("import-done", &done);
        })
    }

    /// `source_close(session)`: forgets the session; its work folder is deleted as soon as
    /// no import uses it.
    pub fn source_close(&self, id: &str) {
        let removed = lock(&self.sessions).remove(id);
        drop(removed);
    }

    /// `import_start(session, selection)`.
    pub fn import_start(
        self: &Arc<Self>,
        id: &str,
        selection: ImportSelection,
    ) -> ApiResult<JobStarted> {
        self.with_vault(|_| Ok(()))?;
        if selection.chat_guids.is_empty()
            && selection.handle_keys.is_empty()
            && selection.recordings.is_empty()
        {
            return Err(ApiError::invalid(
                "Choose at least one conversation or recording.",
            ));
        }
        if let (Some(a), Some(b)) = (selection.since, selection.until)
            && a >= b
        {
            return Err(ApiError::invalid(
                "The start date is after the end date. Check the dates and try again.",
            ));
        }
        let session = self.session(id)?;
        self.start_job(JobKind::Import, move |core, ctx| {
            let result = run_import(core, ctx, &session, &selection);
            let done = match result {
                Ok((summary, recordings)) => ImportDone {
                    job: ctx.id.clone(),
                    summary: Some(summary),
                    recordings,
                    error: None,
                },
                Err(err) => ImportDone {
                    job: ctx.id.clone(),
                    summary: None,
                    recordings: None,
                    error: Some(err),
                },
            };
            core.emit("import-done", &done);
        })
    }
}

fn import_progress(core: &Core, ctx: &JobCtx, stage: ImportStage, done: u64, total: u64) {
    core.emit(
        "import-progress",
        &ImportProgress {
            job: ctx.id.clone(),
            stage,
            done,
            total,
            message: None,
        },
    );
}

fn stopped() -> ApiError {
    ApiError::cancelled("Stopped. Nothing from this run was saved.")
}

/// Every conversation in the session: Messages first, then each WhatsApp app (whose chat
/// GUIDs are remembered so an import knows which database each choice came from).
fn list_all_threads(prepared: &mut Prepared, scratch: &Path) -> ApiResult<Vec<ThreadSummary>> {
    let mut threads = match &prepared.sms_db {
        Some(db) => {
            ingest_imessage::list_threads_in(db, prepared.address_book.as_deref(), Some(scratch))?
        }
        None => Vec::new(),
    };
    for (i, wa) in prepared.whatsapp.iter_mut().enumerate() {
        let listed = wa.threads(&scratch.join(format!("whatsapp-{i}")))?;
        wa.chat_guids = Some(listed.iter().map(|t| t.chat_guid.clone()).collect());
        threads.extend(listed);
    }
    Ok(threads)
}

fn is_whatsapp_guid(guid: &str) -> bool {
    guid.starts_with(ingest_whatsapp::CHAT_GUID_PREFIX)
}

fn run_import(
    core: &Core,
    ctx: &JobCtx,
    session: &Mutex<Session>,
    selection: &ImportSelection,
) -> ApiResult<(vault_core::ImportSummary, Option<RecordingImportCounts>)> {
    import_progress(core, ctx, ImportStage::Opening, 0, 1);
    let mut s = lock(session);
    let tz = parse_tz(&core.settings().default_timezone).unwrap_or(chrono_tz::UTC);
    let ingest_dir = s.work().join(format!("ingest-{}", ctx.id));
    let messages_chosen = !selection.chat_guids.is_empty() || !selection.handle_keys.is_empty();
    let result = (|| {
        let summary = if messages_chosen {
            let extractions = read_selection(core, ctx, &mut s, selection, tz, &ingest_dir)?;
            Some(save_extractions(core, ctx, &extractions)?)
        } else {
            None
        };
        let recordings = if selection.recordings.is_empty() {
            None
        } else {
            Some(copy_voice_memos(
                core,
                ctx,
                &s,
                &selection.recordings,
                &ingest_dir.join("recordings"),
            )?)
        };
        let summary = match (summary, &recordings) {
            (Some(sum), _) => sum,
            (None, Some((record_id, _))) => vault_core::ImportSummary {
                record_id: record_id.clone(),
                record_added: true,
                ..Default::default()
            },
            (None, None) => return Err(ApiError::internal("Nothing was chosen.")),
        };
        Ok((summary, recordings.map(|(_, c)| c)))
    })();
    // The decrypted copies are in the vault (encrypted) now, or the import failed: either
    // way they go.
    let _ = fs::remove_dir_all(&ingest_dir);
    result
}

/// Copies the chosen Voice Memos out of the backup into the case (one custody record),
/// after the messages. Returns the record id and the counts.
fn copy_voice_memos(
    core: &Core,
    ctx: &JobCtx,
    s: &Session,
    keys: &[String],
    dir: &Path,
) -> ApiResult<(String, RecordingImportCounts)> {
    let (Some(found), Some(backup)) = (s.voice_memos.as_ref(), s.prepared.origin.backup()) else {
        return Err(ApiError::not_found(
            "This source has no Voice Memos recordings. Choose the source again.",
        ));
    };
    let chosen: Vec<&ingest_recordings::FoundVoiceMemo> = found
        .recordings
        .iter()
        .filter(|m| keys.contains(&m.key))
        .collect();
    if chosen.len() < keys.len() {
        return Err(ApiError::not_found(
            "One of the chosen recordings is not in this backup any more. Choose the source \
             again.",
        ));
    }
    fs::create_dir_all(dir).map_err(|e| ApiError::io("create a work folder", &e))?;
    let total = chosen.len() as u64;
    let mut items = Vec::new();
    let mut hashes = found.database_hashes.clone();
    let mut notes = Vec::new();
    for (i, m) in chosen.iter().enumerate() {
        if ctx.cancelled() {
            return Err(stopped());
        }
        core.emit(
            "import-progress",
            &ImportProgress {
                job: ctx.id.clone(),
                stage: ImportStage::CopyingRecordings,
                done: i as u64,
                total,
                message: Some(format!("Copying Voice Memos: {} of {total}", i + 1)),
            },
        );
        let name = m
            .entry
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or(&m.entry.relative_path)
            .to_string();
        let dest = dir.join(format!("{i}-{}", safe_file_name(&name)));
        let h = match ingest_recordings::extract_voice_memo(backup, m, &dest) {
            Ok(h) => h,
            Err(e) => {
                notes.push(format!(
                    "Voice Memos recording \"{}\" could not be copied: {e}.",
                    m.title
                ));
                continue;
            }
        };
        let mut time_note = m.time.note.clone();
        if m.recently_deleted {
            time_note = Some(match time_note {
                Some(n) => format!("{n}. In Recently Deleted on the phone"),
                None => "In Recently Deleted on the phone".into(),
            });
        }
        items.push(vault_core::NewRecording {
            sha256: h.sha256.clone(),
            extension: name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()),
            file_name: name,
            size_bytes: h.size_bytes,
            origin: vault_core::RecordingOrigin::VoiceMemos,
            title: m.title.clone(),
            recorded_utc: m.time.utc,
            time_source: m.time.source.as_str().to_string(),
            time_note,
            needs_time_check: m.time.needs_check,
            duration_ms: m.duration_ms,
            recently_deleted: m.recently_deleted,
            source_row_json: m.source_row_json.clone(),
            bytes_path: dest,
            source_path: m.key.clone(),
        });
        hashes.push(h);
    }
    import_progress(core, ctx, ImportStage::CopyingRecordings, total, total);
    let mut record = s.prepared.record.clone();
    record.id = uuid::Uuid::new_v4().to_string();
    record.extracted_at_utc = Utc::now();
    record.source_files.extend(hashes);
    record.selection = Some(format!(
        "{} from Voice Memos",
        crate::util::plural(items.len() as u64, "recording", "recordings")
    ));
    record.notes.extend(notes);
    if found.listed_not_in_backup > 0 {
        record.notes.push(format!(
            "{} listed in Voice Memos on the phone, but their sound is not in this backup.",
            crate::util::plural(found.listed_not_in_backup, "recording is", "recordings are")
        ));
    }
    let saved = core.with_vault_mut(|open| Ok(open.vault.import_recordings(&record, &items)?))?;
    Ok((
        saved.record_id,
        RecordingImportCounts {
            added: saved.added.len() as u64,
            already_present: saved.already_present,
            listed_not_in_backup: found.listed_not_in_backup,
        },
    ))
}

/// Reads the chosen Messages conversations and each WhatsApp app's chosen chats, one
/// extraction (one custody record) per database.
fn read_selection(
    core: &Core,
    ctx: &JobCtx,
    s: &mut Session,
    selection: &ImportSelection,
    tz: chrono_tz::Tz,
    ingest_dir: &Path,
) -> ApiResult<Vec<MessageExtraction>> {
    // Each record describes only the conversations it holds.
    let described = |chat_guids: &[String], handle_keys: &[String]| {
        let part = ImportSelection {
            chat_guids: chat_guids.to_vec(),
            handle_keys: handle_keys.to_vec(),
            ..selection.clone()
        };
        describe_selection(&part, s.threads.as_deref(), tz)
    };
    let (wa_guids, imsg_guids): (Vec<String>, Vec<String>) = selection
        .chat_guids
        .iter()
        .cloned()
        .partition(|g| is_whatsapp_guid(g));
    let mut out = Vec::new();
    if !imsg_guids.is_empty() || !selection.handle_keys.is_empty() {
        let Some(sms_db) = s.prepared.sms_db.clone() else {
            return Err(ApiError::not_found(
                "This source has no Messages database. Choose the source again.",
            ));
        };
        let mut record = s.prepared.record.clone();
        record.id = uuid::Uuid::new_v4().to_string();
        record.extracted_at_utc = Utc::now();
        record.selection = Some(described(&imsg_guids, &selection.handle_keys));
        let options = IngestOptions {
            chat_guids: imsg_guids,
            handles: selection.handle_keys.clone(),
            since: selection.since,
            until: selection.until,
        };
        if ctx.cancelled() {
            return Err(stopped());
        }
        import_progress(
            core,
            ctx,
            if s.prepared.address_book.is_some() {
                ImportStage::ReadingContacts
            } else {
                ImportStage::ReadingMessages
            },
            0,
            0,
        );
        let counted = counted(core, ctx, s.prepared.origin.source());
        let mut extraction = ingest_imessage::ingest(
            &sms_db,
            s.prepared.address_book.as_deref(),
            &options,
            &counted,
            &ingest_dir.join("messages"),
            record,
        )?;
        extraction
            .record
            .notes
            .extend(s.prepared.origin.take_notes());
        out.push(extraction);
    }
    if !wa_guids.is_empty() {
        let scratch = ingest_dir.join("whatsapp-list");
        let Some(backup) = s.prepared.origin.backup() else {
            return Err(ApiError::not_found(
                "This source has no WhatsApp database. Choose the source again.",
            ));
        };
        let mut matched: HashSet<&String> = HashSet::new();
        for (i, wa) in s.prepared.whatsapp.iter_mut().enumerate() {
            if wa.chat_guids.is_none() {
                let listed = wa.threads(&scratch.join(i.to_string()))?;
                wa.chat_guids = Some(listed.into_iter().map(|t| t.chat_guid).collect());
            }
            let known = wa.chat_guids.as_ref();
            let mine: Vec<String> = wa_guids
                .iter()
                .filter(|g| known.is_some_and(|k| k.contains(*g)))
                .cloned()
                .collect();
            if mine.is_empty() {
                continue;
            }
            matched.extend(wa_guids.iter().filter(|g| mine.contains(g)));
            if ctx.cancelled() {
                return Err(stopped());
            }
            import_progress(core, ctx, ImportStage::ReadingMessages, 0, 0);
            let mut record = wa.record.clone();
            record.id = uuid::Uuid::new_v4().to_string();
            record.extracted_at_utc = Utc::now();
            record.selection = Some(format!("{}: {}", wa.app.label(), described(&mine, &[])));
            let options = IngestOptions {
                chat_guids: mine.iter().map(|g| crate_chat_guid(wa.app, g)).collect(),
                handles: Vec::new(),
                since: selection.since,
                until: selection.until,
            };
            let media = BackupMedia::new(backup, wa.app);
            let counted = counted(core, ctx, &media);
            let mut extraction = ingest_whatsapp::ingest(
                &wa.chat_storage,
                wa.address_book.as_deref(),
                &options,
                &counted,
                &ingest_dir.join(format!("whatsapp-{i}")),
                record,
            )?;
            extraction.record.notes.extend(media.take_notes());
            for chat in &mut extraction.chats {
                chat.guid = app_chat_guid(wa.app, &chat.guid);
            }
            for m in &mut extraction.messages {
                if let Some(g) = m.chat_guid.as_mut() {
                    *g = app_chat_guid(wa.app, g);
                }
            }
            out.push(extraction);
        }
        if matched.len() < wa_guids.len() {
            return Err(ApiError::not_found(
                "One of the chosen conversations is not in this source any more. Choose the \
                 source again.",
            ));
        }
    }
    if ctx.cancelled() {
        return Err(stopped());
    }
    out.retain(|x| !x.messages.is_empty());
    if out.is_empty() {
        return Err(ApiError::invalid(
            "No messages matched these choices, so nothing was imported. Try a wider date \
             range or other conversations.",
        ));
    }
    Ok(out)
}

/// Saves each extraction as its own record, checks each was stored, and adds up what came in.
fn save_extractions(
    core: &Core,
    ctx: &JobCtx,
    extractions: &[MessageExtraction],
) -> ApiResult<ImportSummary> {
    let total: u64 = extractions.iter().map(|x| x.messages.len() as u64).sum();
    import_progress(core, ctx, ImportStage::Saving, 0, total);
    let mut summaries = Vec::new();
    for extraction in extractions {
        let summary =
            core.with_vault_mut(|open| Ok(open.vault.import_extraction(extraction)?))?;
        summaries.push(summary);
    }
    import_progress(core, ctx, ImportStage::Saving, total, total);
    import_progress(core, ctx, ImportStage::Checking, 0, 1);
    let stored = core.with_vault(|open| {
        let records = open.vault.extraction_records()?;
        Ok(summaries
            .iter()
            .all(|s| records.iter().any(|r| r.id == s.record_id)))
    })?;
    if !stored {
        return Err(ApiError::internal(
            "The import finished but its record could not be read back. Use \"Check this \
             case\" in Settings.",
        ));
    }
    import_progress(core, ctx, ImportStage::Checking, 1, 1);
    let mut summaries = summaries.into_iter();
    let mut sum = summaries
        .next()
        .ok_or_else(|| ApiError::internal("Nothing was saved."))?;
    for s in summaries {
        sum.record_added |= s.record_added;
        sum.handles_added += s.handles_added;
        sum.chats_added += s.chats_added;
        sum.messages_added += s.messages_added;
        sum.messages_already_present += s.messages_already_present;
        sum.messages_changed += s.messages_changed;
        sum.attachments_added += s.attachments_added;
        sum.attachments_already_present += s.attachments_already_present;
        sum.blobs_stored += s.blobs_stored;
        sum.attachments_missing += s.attachments_missing;
        sum.hash_mismatches += s.hash_mismatches;
        sum.notes.extend(s.notes);
    }
    Ok(sum)
}

/// Imports a WhatsApp "Export chat" file into the open case.
fn run_chat_export_import(
    core: &Core,
    ctx: &JobCtx,
    path: &Path,
    choices: ChatExportChoices,
    tz: chrono_tz::Tz,
) -> ApiResult<ImportSummary> {
    let owner_name = choices.owner_name;
    import_progress(core, ctx, ImportStage::Opening, 0, 1);
    let work = tempfile::Builder::new()
        .prefix("evault-source-")
        .tempdir_in(&core.opts.work_root)
        .map_err(|e| ApiError::io("create a private work folder", &e))?;
    let mut record = new_record(SourceKind::WhatsAppChatExport, path, None, Vec::new());
    record.selection = Some(format!(
        "the whole chat in this WhatsApp chat export; {}; chosen in the desktop app",
        match &owner_name {
            Some(n) => format!("she said she is \"{n}\""),
            None => "she said she is none of the names in it".to_string(),
        }
    ));
    let options = ingest_whatsapp::ChatExportOptions {
        owner_name,
        time_zone: tz,
        date_order: choices.date_order,
        since: None,
        until: None,
    };
    if ctx.cancelled() {
        return Err(stopped());
    }
    import_progress(core, ctx, ImportStage::ReadingMessages, 0, 0);
    let extraction = ingest_whatsapp::ingest_chat_export(path, &options, work.path(), record)?;
    if ctx.cancelled() {
        return Err(stopped());
    }
    if extraction.messages.is_empty() {
        return Err(ApiError::invalid(
            "No messages were found in this chat export, so nothing was imported.",
        ));
    }
    save_extractions(core, ctx, std::slice::from_ref(&extraction))
}

/// What was imported, in words, for the custody record.
fn describe_selection(
    sel: &ImportSelection,
    threads: Option<&[ThreadSummary]>,
    tz: chrono_tz::Tz,
) -> String {
    let mut parts = Vec::new();
    if !sel.chat_guids.is_empty() {
        let names: Vec<String> = sel
            .chat_guids
            .iter()
            .map(|g| {
                threads
                    .and_then(|ts| ts.iter().find(|t| &t.chat_guid == g))
                    .map(|t| format!("{} ({g})", t.label()))
                    .unwrap_or_else(|| g.clone())
            })
            .collect();
        parts.push(format!("conversations {}", names.join(", ")));
    }
    if !sel.handle_keys.is_empty() {
        parts.push(format!("every chat with {}", sel.handle_keys.join(", ")));
    }
    let fmt = |t: chrono::DateTime<Utc>| {
        format!(
            "{} ({})",
            t.with_timezone(&tz).format("%Y-%m-%d %H:%M %Z"),
            t.format("%Y-%m-%dT%H:%M:%SZ")
        )
    };
    let range = match (sel.since, sel.until) {
        (None, None) => "all dates".to_string(),
        (Some(a), None) => format!("from {}", fmt(a)),
        (None, Some(b)) => format!("before {}", fmt(b)),
        (Some(a), Some(b)) => format!("from {} to before {}", fmt(a), fmt(b)),
    };
    format!(
        "{}; {range}; chosen in the desktop app",
        parts.join(" and ")
    )
}

fn counted<'a>(core: &'a Core, ctx: &'a JobCtx, inner: &'a dyn AttachmentSource) -> Counted<'a> {
    Counted {
        inner,
        core,
        ctx,
        count: Cell::new(0),
        last: Cell::new(Instant::now()),
    }
}

/// Counts attachments fetched, for progress, and stops fetching once cancelled.
struct Counted<'a> {
    inner: &'a dyn AttachmentSource,
    core: &'a Core,
    ctx: &'a JobCtx,
    count: Cell<u64>,
    last: Cell<Instant>,
}

impl AttachmentSource for Counted<'_> {
    fn fetch(&self, device_path: &str, dest_dir: &Path) -> FetchResult {
        if self.ctx.cancelled() {
            return Err("stopped by the person".into());
        }
        let n = self.count.get() + 1;
        self.count.set(n);
        if n == 1 || self.last.get().elapsed() >= Duration::from_millis(150) {
            self.last.set(Instant::now());
            self.core.emit(
                "import-progress",
                &ImportProgress {
                    job: self.ctx.id.clone(),
                    stage: ImportStage::CopyingAttachments,
                    done: n,
                    total: 0,
                    message: Some(format!("{n} attachments copied so far")),
                },
            );
        }
        self.inner.fetch(device_path, dest_dir)
    }
}

// ------------------------------------------------------------------- preparing sources

fn backup_label(device: Option<&DeviceInfo>, tz: chrono_tz::Tz) -> String {
    let name = device
        .and_then(|d| d.device_name.clone())
        .unwrap_or_else(|| "iPhone".into());
    match device.and_then(|d| d.last_backup_utc) {
        Some(t) => format!("{name}, backed up {}", crate::util::short_date(t, tz)),
        None => name,
    }
}

fn prepare_backup(path: &Path, password: Option<SecretString>, work: &Path) -> ApiResult<Prepared> {
    if fs::read_dir(path).is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied) {
        return Err(needs_full_disk_access("read iPhone backups"));
    }
    let summary = ios_backup::summarize(path).ok_or_else(|| {
        ApiError::invalid(if cfg!(windows) {
            "That folder is not an iPhone backup (it has no Info.plist or Manifest.plist). \
                 Choose the folder Apple Devices or iTunes made, named with a long string of \
                 letters and numbers."
        } else {
            "That folder is not an iPhone backup (it has no Info.plist or Manifest.plist). \
                 Choose the folder Finder made, named with a long string of letters and numbers."
        })
    })?;
    if summary.encrypted && password.is_none() {
        return Err(ApiError::new(
            ErrorCode::PasswordRequired,
            "This backup is protected with a backup password.",
        ));
    }
    let password = if summary.encrypted { password } else { None };
    let backup = Backup::open(path, password, &work.join("manifest"))?;

    let base_record = || {
        let mut record = new_record(
            backup.source_kind(),
            path,
            Some(backup.info().clone()),
            backup.source_hashes(),
        );
        record.notes.extend(backup.warnings().iter().cloned());
        record
    };
    let mut record = base_record();

    // WhatsApp and WhatsApp Business: each copied out now, imported as its own record.
    let mut whatsapp = Vec::new();
    for (i, app) in ingest_whatsapp::apps_in_backup(&backup)?
        .into_iter()
        .enumerate()
    {
        let mut wa_record = base_record();
        wa_record.notes.push(format!(
            "WhatsApp messages read from the {} app's database in this iPhone backup.",
            app.label()
        ));
        let dest = work.join(format!("whatsapp-{i}"));
        if let Some(found) =
            ingest_whatsapp::extract_from_backup(&backup, app, &dest, &mut wa_record)?
        {
            whatsapp.push(WhatsAppPrepared {
                app,
                chat_storage: found.chat_storage,
                address_book: found.address_book,
                record: wa_record,
                chat_guids: None,
            });
        }
    }

    let dest = work.join("source");
    let sms_db = extract_database(&backup, well_known::SMS_DB, &dest, &mut record)?;
    if sms_db.is_none() && whatsapp.is_empty() {
        return Err(ApiError::not_found(
            "This backup has no Messages or WhatsApp database. Was Messages turned off on the \
             phone, or is Messages in iCloud without a full download?",
        ));
    }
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
        whatsapp,
    })
}

/// Extracts one database and its `-wal` (when the backup has one) into `dest_dir`, listing
/// every hash (plaintext and, for encrypted backups, the stored ciphertext) in the record.
fn extract_database(
    backup: &Backup,
    (domain, relative): (&str, &str),
    dest_dir: &Path,
    record: &mut ExtractionRecord,
) -> ApiResult<Option<PathBuf>> {
    let Some(entry) = backup.find(domain, relative)? else {
        return Ok(None);
    };
    let name = safe_file_name(relative);
    let db_path = dest_dir.join(&name);
    let mut extract = |entry: &ios_backup::FileEntry, dest: &Path| -> ApiResult<()> {
        let ex = backup.extract_detailed(entry, dest)?;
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
    if let Some(wal_entry) = backup.find(domain, &wal)? {
        extract(&wal_entry, &dest_dir.join(format!("{name}-wal")))?;
    }
    Ok(Some(db_path))
}

/// A loose `chat.db` / `sms.db` (or the Mac's own): snapshotted into the work folder first.
fn prepare_chat_db(
    path: &Path,
    attachments_root: Option<&Path>,
    address_book: Option<&Path>,
    work: &Path,
) -> ApiResult<Prepared> {
    match fs::File::open(path) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            return Err(needs_full_disk_access("read Messages"));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(ApiError::not_found(
                "That messages file is not there any more. Choose it again.",
            ));
        }
        Err(e) => return Err(ApiError::io("open the messages file", &e)),
    }
    if !path.is_file() {
        return Err(ApiError::invalid("Choose a messages database file."));
    }
    let (sms_db, hashes) = snapshot_sqlite(path, &work.join("source")).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            needs_full_disk_access("read Messages")
        } else {
            ApiError::io("copy the messages database", &e)
        }
    })?;
    let kind = if path.file_name().is_some_and(|n| n == "chat.db") {
        SourceKind::MacMessagesDb
    } else {
        SourceKind::RawMessagesDb
    };
    let mut record = new_record(kind, path, None, hashes);
    let root = attachments_root
        .map(Path::to_path_buf)
        .or_else(|| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    if !root.join("Attachments").is_dir() {
        record.notes.push(format!(
            "No Attachments folder next to {}; attachments are listed but their files are \
             marked missing.",
            path.display()
        ));
    }
    if address_book.is_none() {
        record.notes.push(
            "No contacts database was read; people are shown by phone number or email only.".into(),
        );
    }
    Ok(Prepared {
        sms_db: Some(sms_db),
        address_book: address_book.map(Path::to_path_buf),
        record,
        origin: Origin::Folder(FsAttachmentSource::new(root)),
        whatsapp: Vec::new(),
    })
}

/// The Mac's largest readable contacts database (the iCloud one under `Sources/` usually
/// holds the names). Ones macOS will not let us open are skipped: names are a convenience,
/// the messages are what matter.
fn mac_address_book() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let root = home.join("Library/Application Support/AddressBook");
    let mut candidates = vec![root.join("AddressBook-v22.abcddb")];
    if let Ok(entries) = fs::read_dir(root.join("Sources")) {
        for e in entries.flatten() {
            candidates.push(e.path().join("AddressBook-v22.abcddb"));
        }
    }
    candidates
        .into_iter()
        .filter(|p| fs::File::open(p).is_ok())
        .filter_map(|p| fs::metadata(&p).ok().map(|m| (m.len(), p)))
        .max_by_key(|(len, _)| *len)
        .map(|(_, p)| p)
}

/// A new custody record for this source.
pub(crate) fn new_record(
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

/// Names compared loosely: lowercase letters and digits only.
fn loose_name(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The display name of a one-to-one WhatsApp chat from the iPhone backup that looks like the
/// same chat as this export: a person in it has a name from the export (full name, or the
/// same first name), and its messages overlap the export's dates. `None` when there is none.
pub(crate) fn same_chat_in_backup(
    vault: &vault_core::Vault,
    preview: &ingest_whatsapp::ChatExportPreview,
) -> ApiResult<Option<String>> {
    let export_names: Vec<String> = preview
        .names
        .iter()
        .map(|n| loose_name(&n.name))
        .chain(preview.chat_name.iter().map(|n| loose_name(n)))
        .filter(|n| !n.is_empty())
        .collect();
    if export_names.is_empty() {
        return Ok(None);
    }
    let first = |n: &str| n.split(' ').next().unwrap_or("").to_string();
    let names: std::collections::HashMap<String, String> = vault
        .handles()?
        .into_iter()
        .filter_map(|h| h.display_name.map(|d| (h.key, d)))
        .collect();
    let mut candidates: Vec<(String, String)> = Vec::new();
    for chat in vault.chats()? {
        let from_backup = chat.guid.starts_with(ingest_whatsapp::CHAT_GUID_PREFIX)
            && !chat
                .guid
                .starts_with(&format!("{}export:", ingest_whatsapp::CHAT_GUID_PREFIX));
        if !from_backup || chat.is_group {
            continue;
        }
        for key in &chat.participants {
            let Some(display) = names.get(key) else {
                continue;
            };
            let d = loose_name(display);
            let matches = export_names
                .iter()
                .any(|e| *e == d || (!first(e).is_empty() && first(e) == first(&d)));
            if matches {
                candidates.push((chat.guid.clone(), display.to_string()));
                break;
            }
        }
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    let (Some(first_local), Some(last_local)) = (preview.first_local, preview.last_local) else {
        // No dates to compare: the same person is enough to ask.
        return Ok(candidates.into_iter().next().map(|(_, n)| n));
    };
    let messages = vault.review_messages()?;
    for (guid, name) in candidates {
        let dates = messages
            .iter()
            .filter(|m| m.chat_guid.as_deref() == Some(guid.as_str()))
            .map(|m| m.sent_utc.date_naive());
        let (mut lo, mut hi) = (None, None);
        for d in dates {
            lo = Some(lo.map_or(d, |l: chrono::NaiveDate| l.min(d)));
            hi = Some(hi.map_or(d, |h: chrono::NaiveDate| h.max(d)));
        }
        if let (Some(lo), Some(hi)) = (lo, hi) {
            // A day either side for time zones.
            let overlap = first_local.date() <= hi + chrono::Days::new(1)
                && last_local.date() + chrono::Days::new(1) >= lo;
            if overlap {
                return Ok(Some(name));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tests::unlocked_core;
    use crate::types::LockReason;

    /// A session over a fake decrypted copy in the core's work root.
    fn fake_session(core: &Core) -> (Session, PathBuf) {
        let work = tempfile::Builder::new()
            .prefix("evault-source-")
            .tempdir_in(&core.opts.work_root)
            .expect("work dir");
        let db = work.path().join("sms.db");
        fs::write(&db, b"SQLite format 3\0 fictional").expect("write");
        let record = new_record(SourceKind::RawMessagesDb, &db, None, Vec::new());
        let session = Session {
            prepared: Prepared {
                sms_db: Some(db),
                address_book: None,
                record,
                origin: Origin::Folder(FsAttachmentSource::new(work.path().to_path_buf())),
                whatsapp: Vec::new(),
            },
            threads: None,
            voice_memos: None,
            voice_memos_error: None,
            work,
        };
        let dir = session.work().to_path_buf();
        (session, dir)
    }

    #[test]
    fn business_chats_have_their_own_guids() {
        let jid = "15555550142@s.whatsapp.net";
        let plain = format!("whatsapp:{jid}");
        let business = app_chat_guid(WhatsAppApp::Business, &plain);
        assert_eq!(business, format!("whatsapp:business:{jid}"));
        assert_ne!(business, app_chat_guid(WhatsAppApp::WhatsApp, &plain));
        assert_eq!(crate_chat_guid(WhatsAppApp::Business, &business), plain);
        assert_eq!(crate_chat_guid(WhatsAppApp::WhatsApp, &plain), plain);
        assert!(is_whatsapp_guid(&business));
    }

    #[test]
    fn a_source_that_finishes_opening_after_a_lock_is_thrown_away() {
        let (_tmp, core) = unlocked_core();
        // The open starts while the case is unlocked...
        let opened_in = core.generation();
        let (session, dir) = fake_session(&core);
        // ...the person presses Lock now while it is still decrypting...
        core.lock_case(LockReason::User);
        // ...and when it finishes, nothing is kept.
        let err = core
            .keep_session(opened_in, "src-late", session)
            .expect_err("locked meanwhile");
        assert_eq!(err.code, ErrorCode::NoCaseOpen);
        assert!(!dir.exists(), "decrypted copy deleted");
        assert!(lock(&core.sessions).is_empty());
    }

    #[test]
    fn a_source_opened_while_unlocked_is_kept_until_the_lock() {
        let (_tmp, core) = unlocked_core();
        let (session, dir) = fake_session(&core);
        core.keep_session(core.generation(), "src-ok", session)
            .expect("kept");
        assert!(dir.exists());
        core.lock_case(LockReason::User);
        assert!(!dir.exists());
    }
}
