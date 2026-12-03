//! The desktop backend end to end, calling the command functions directly (no webview):
//! create a case, find and unlock an encrypted fixture backup, list conversations, import,
//! add documents, review the timeline, tag, make a tagged exhibit with context and documents,
//! verify, lock, try a wrong passphrase, and delete the case.
//!
//! All data is fictional: "Alex Example" (+1 555 0100), "Jordan Sample", example.com.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use desktop::commands::secret;
use desktop::types::{
    ContextMode, ExportSpec, ImportSelection, LockReason, MacMessagesState, NextStep, Settings,
    SourceSpec, TimelineKind, UiExhibitSelection, UiPageDirection, UiTimelineItem, UiTimelineQuery,
};
use desktop::{Core, CoreOptions, ErrorCode, EventSink};
use ingest_imessage::testkit::{
    Scenario, attachments, chats, guids, write_address_book, write_attachment_files, write_sms_db,
};
use serde_json::Value;
use vault_core::hash::{sha256_bytes, sha256_file};
use vault_core::{KdfParams, SourceKind};

const PASSPHRASE: &str = "fictional case passphrase for Alex Example";
const BACKUP_PASSWORD: &str = "fictional-backup-password";
const TZ: &str = "America/Chicago";
const WAIT: Duration = Duration::from_secs(180);

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

// ------------------------------------------------------------------------- helpers

/// Collects events and window titles.
struct TestSink {
    tx: Mutex<Sender<(String, Value)>>,
    titles: Mutex<Vec<String>>,
}

impl EventSink for TestSink {
    fn emit(&self, event: &str, payload: Value) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }

    fn set_title(&self, title: &str) {
        if let Ok(mut t) = self.titles.lock() {
            t.push(title.to_string());
        }
    }
}

struct App {
    core: Arc<Core>,
    sink: Arc<TestSink>,
    rx: Receiver<(String, Value)>,
    opts: CoreOptions,
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

impl App {
    fn new() -> App {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().to_path_buf();
        let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
        opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
        opts.backup_root = Some(root.join("Backup"));
        opts.mac_messages_dir = Some(root.join("Messages"));
        opts.ocr = false;
        fs::create_dir_all(root.join("Backup")).expect("mkdir");
        let (tx, rx) = channel();
        let sink = Arc::new(TestSink {
            tx: Mutex::new(tx),
            titles: Mutex::new(Vec::new()),
        });
        let core = Core::new(opts.clone(), sink.clone()).expect("core");
        App {
            core,
            sink,
            rx,
            opts,
            _tmp: tmp,
            root,
        }
    }

    /// Waits for `done_event` of `job`; returns it and every progress payload before it.
    fn wait(&self, done_event: &str, job: &str) -> (Value, Vec<Value>) {
        let deadline = Instant::now() + WAIT;
        let mut progress = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let (event, payload) = self
                .rx
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no {done_event} for {job} in time"));
            if payload["job"] != job {
                continue;
            }
            if event == done_event {
                return (payload, progress);
            }
            progress.push(payload);
        }
    }

    fn work_entries(&self) -> Vec<PathBuf> {
        fs::read_dir(&self.opts.work_root)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default()
    }

    /// Waits until no job is running (a job thread removes itself just after its done event).
    fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.core.jobs_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Writes an encrypted fixture backup with the Messages database, contacts and one picture.
fn write_fixture_backup(root: &Path) -> PathBuf {
    let scratch = root.join("fixture-src");
    fs::create_dir_all(&scratch).expect("mkdir");
    write_sms_db(&scratch.join("sms.db"), Scenario::Standard).expect("sms.db");
    write_address_book(&scratch.join("AddressBook.sqlitedb")).expect("address book");
    let files = write_attachment_files(&scratch.join("home")).expect("attachments");
    let sms = fs::read(scratch.join("sms.db")).expect("read");
    let ab = fs::read(scratch.join("AddressBook.sqlitedb")).expect("read");
    let png = fs::read(files.png).expect("read");
    let png_rel = attachments::PNG_PATH.trim_start_matches("~/").to_string();
    let device = ios_backup::testkit::sample_device();
    let dir = root
        .join("Backup")
        .join(device.udid.clone().unwrap_or_default());
    ios_backup::testkit::write_backup(
        &dir,
        Some(BACKUP_PASSWORD),
        &device,
        &[
            ("HomeDomain", "Library/SMS/sms.db", &sms),
            (
                "HomeDomain",
                "Library/AddressBook/AddressBook.sqlitedb",
                &ab,
            ),
            ("MediaDomain", &png_rel, &png),
        ],
    )
    .expect("backup");
    dir
}

fn timeline_query(limit: u32) -> UiTimelineQuery {
    UiTimelineQuery {
        limit,
        ..UiTimelineQuery::default()
    }
}

fn item_id(item: &UiTimelineItem) -> String {
    match item {
        UiTimelineItem::Message(m) => m.guid.clone(),
        UiTimelineItem::Document(d) => d.id.clone(),
        UiTimelineItem::Recording(r) => r.id.clone(),
    }
}

/// Every item of the timeline for `q`, paging forward `limit` at a time.
fn all_items(core: &Core, mut q: UiTimelineQuery) -> Vec<UiTimelineItem> {
    let mut out = Vec::new();
    loop {
        let page = core.timeline(q.clone()).expect("timeline");
        out.extend(page.items);
        match page.next_cursor {
            Some(c) => q.cursor = Some(c),
            None => return out,
        }
    }
}

/// Every file under `dir`, recursively.
fn walkdir_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in fs::read_dir(&d).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

fn parse_sums(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(h, n)| (n.to_string(), h.to_string()))
        .collect()
}

// ------------------------------------------------------------------------ full flow

#[test]
fn full_flow_from_backup_to_exhibit_to_wipe() -> TestResult {
    let app = App::new();
    let core = &app.core;

    // First launch.
    assert!(core.app_state().first_run);
    core.acknowledge_disclaimer()?;
    assert!(!core.app_state().first_run);

    // A new case inside a chosen parent folder.
    let parent = app.root.join("Cases");
    fs::create_dir_all(&parent)?;
    let short = core
        .vault_create(&parent, "Example v. Example", &secret("short".into()))
        .expect_err("short passphrase");
    assert_eq!(short.code, ErrorCode::InvalidInput);
    let case = core.vault_create(&parent, "Example v. Example", &secret(PASSPHRASE.into()))?;
    let case_dir = PathBuf::from(&case.path);
    assert_eq!(case_dir, parent.join("Example v. Example"));
    assert!(case_dir.join("vault.json").is_file());
    let again = core
        .vault_create(&parent, "Example v. Example", &secret(PASSPHRASE.into()))
        .expect_err("same name");
    assert_eq!(again.code, ErrorCode::AlreadyExists);
    assert_eq!(
        core.app_state().unlocked.map(|c| c.case_name).as_deref(),
        Some("Example v. Example")
    );
    assert_eq!(core.app_state().recent_vaults[0].path, case.path);
    assert_eq!(core.case_overview()?.next_step, NextStep::BringInMessages);

    // Discover the encrypted fixture backup.
    let backup_dir = write_fixture_backup(&app.root);
    let found = core.sources_discover();
    assert_eq!(found.backups.len(), 1);
    let b = &found.backups[0];
    assert!(b.encrypted);
    assert_eq!(
        b.device.device_name.as_deref(),
        Some("Alex Example's iPhone")
    );
    assert_eq!(PathBuf::from(&b.path), backup_dir);
    assert_eq!(found.mac_messages.state, MacMessagesState::NotFound);

    // Open it: no password, a wrong one, then the right one.
    let spec = SourceSpec::Backup {
        path: b.path.clone(),
    };
    let e = core.source_open(&spec, None).expect_err("needs password");
    assert_eq!(e.code, ErrorCode::PasswordRequired);
    let e = core
        .source_open(&spec, Some(secret("not the password".into())))
        .expect_err("wrong password");
    assert_eq!(e.code, ErrorCode::WrongPassword);
    assert!(
        app.work_entries().is_empty(),
        "a failed open leaves no work folder"
    );
    let session = core.source_open(&spec, Some(secret(BACKUP_PASSWORD.into())))?;
    assert_eq!(session.kind, SourceKind::IosBackup { encrypted: true });
    assert!(
        session
            .label
            .starts_with("Alex Example's iPhone, backed up "),
        "{}",
        session.label
    );
    assert_eq!(
        app.work_entries().len(),
        1,
        "one private work folder per open source"
    );

    // Conversations, most messages first, with contact names.
    let threads = core.source_threads(&session.session)?;
    assert!(threads.len() >= 3);
    assert!(
        threads
            .windows(2)
            .all(|w| w[0].message_count >= w[1].message_count)
    );
    let alex = threads
        .iter()
        .find(|t| t.chat_guid == chats::ALEX)
        .ok_or("Alex's chat")?;
    assert!(
        alex.participants
            .iter()
            .any(|p| p.display_name.as_deref() == Some("Alex Example"))
    );

    // Import Alex's chat and the group chat.
    let job = core.import_start(
        &session.session,
        ImportSelection {
            chat_guids: vec![chats::ALEX.into(), chats::GROUP.into()],
            ..ImportSelection::default()
        },
    )?;
    let (done, progress) = app.wait("import-done", &job.job);
    assert!(done["error"].is_null(), "{done}");
    let summary = &done["summary"];
    assert!(
        summary["messages_added"].as_u64().unwrap_or(0) >= 10,
        "{summary}"
    );
    assert!(
        summary["attachments_added"].as_u64().unwrap_or(0) >= 1,
        "{summary}"
    );
    let stages: Vec<&str> = progress
        .iter()
        .filter_map(|p| p["stage"].as_str())
        .collect();
    for stage in [
        "Opening",
        "ReadingContacts",
        "CopyingAttachments",
        "Saving",
        "Checking",
    ] {
        assert!(
            stages.contains(&stage),
            "missing stage {stage} in {stages:?}"
        );
    }
    app.settle();

    // Closing the source deletes its decrypted copies.
    core.source_close(&session.session);
    assert!(app.work_entries().is_empty(), "{:?}", app.work_entries());
    let e = core.source_threads(&session.session).expect_err("closed");
    assert_eq!(e.code, ErrorCode::NotFound);

    let home = core.case_overview()?;
    // The guided path: messages are in, documents are next (docs/OVERNIGHT.md section 1.2).
    assert_eq!(home.next_step, NextStep::AddDocuments);
    assert_eq!(home.path.next, Some(desktop::types::PathStepId::Documents));
    assert!(home.overnight.is_none());
    assert!(home.overview.message_count >= 10);
    assert_eq!(home.overview.records.len(), 1);

    // Documents (OCR off in tests: the OCR path is covered by ingest-docs).
    let samples = ingest_docs::testkit::write_samples(&app.root.join("docs"))?;
    let odd = app.root.join("docs").join("old-format.doc");
    fs::write(&odd, b"not a supported format")?;
    let mut paths: Vec<String> = samples
        .all()
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    paths.push(odd.display().to_string());
    let job = core.documents_import(paths)?;
    let (done, progress) = app.wait("docs-done", &job.job);
    assert!(done["error"].is_null(), "{done}");
    let added = done["summary"]["documents_added"].as_u64().unwrap_or(0);
    assert!(added >= 9, "{done}");
    assert_eq!(
        done["summary"]["document_ids"].as_array().map(Vec::len),
        done["documents"].as_array().map(Vec::len)
    );
    assert!(
        done["skipped"]
            .as_array()
            .is_some_and(|s| s.iter().any(|f| f["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("old-format.doc")))),
        "{}",
        done["skipped"]
    );
    assert!(progress.iter().any(|p| p["current"].is_string()));
    for d in done["documents"].as_array().ok_or("documents")? {
        let text = d["text"].as_str().unwrap_or("");
        assert!(text.chars().count() <= 301, "preview is trimmed");
    }
    app.settle();
    assert!(
        app.work_entries().is_empty(),
        "document work folder removed"
    );

    // Same files again: nothing new.
    let job = core.documents_import(vec![samples.txt.display().to_string()])?;
    let (done, _) = app.wait("docs-done", &job.job);
    assert_eq!(done["summary"]["documents_added"], 0);
    assert_eq!(done["summary"]["documents_already_present"], 1);
    app.settle();

    // Timeline: everything, in pages of 7, oldest first, undated documents last.
    let home = core.case_overview()?;
    let everything = all_items(core, timeline_query(7));
    assert_eq!(
        everything.len() as u64,
        home.overview.message_count + home.overview.document_count
    );
    let first_page = core.timeline(timeline_query(7))?;
    assert_eq!(first_page.total, everything.len() as u64);
    assert!(first_page.prev_cursor.is_none());
    let json = serde_json::to_value(&first_page)?;
    let first = &json["items"][0];
    assert!(
        first.get("Message").is_some() || first.get("Document").is_some(),
        "{first}"
    );
    let mut seen_undated = false;
    let mut last_time = None;
    for item in &everything {
        let t = match item {
            UiTimelineItem::Message(m) => Some(m.sent_utc),
            UiTimelineItem::Document(d) => d.document_date_utc,
            UiTimelineItem::Recording(r) => r.recorded_utc,
        };
        match t {
            Some(t) => {
                assert!(!seen_undated, "dated item after an undated one");
                assert!(last_time.is_none_or(|l| l <= t));
                last_time = Some(t);
            }
            None => seen_undated = true,
        }
    }
    // Backward from the end gives the same last page.
    let back = core.timeline(UiTimelineQuery {
        direction: UiPageDirection::Backward,
        ..timeline_query(3)
    })?;
    let tail: Vec<String> = everything[everything.len() - 3..]
        .iter()
        .map(item_id)
        .collect();
    assert_eq!(back.items.iter().map(item_id).collect::<Vec<_>>(), tail);
    assert!(back.next_cursor.is_none());

    // Search covers messages and documents.
    let hits = all_items(
        core,
        UiTimelineQuery {
            text: Some("pickup".into()),
            ..timeline_query(50)
        },
    );
    assert!(
        hits.iter().any(|i| matches!(i, UiTimelineItem::Message(_))),
        "message hit"
    );
    assert!(
        hits.iter()
            .any(|i| matches!(i, UiTimelineItem::Document(_))),
        "document hit"
    );
    // Searching as you type: the start of a word, and part of a phone number, find messages.
    for typed in ["pick", "traff", "555-01"] {
        let hits = all_items(
            core,
            UiTimelineQuery {
                text: Some(typed.into()),
                ..timeline_query(50)
            },
        );
        assert!(
            hits.iter().any(|i| matches!(i, UiTimelineItem::Message(_))),
            "no message for {typed:?}"
        );
    }
    let docs_only = all_items(
        core,
        UiTimelineQuery {
            kinds: vec![TimelineKind::Document],
            ..timeline_query(50)
        },
    );
    assert_eq!(docs_only.len() as u64, home.overview.document_count);
    let bad = core
        .timeline(UiTimelineQuery {
            cursor: Some("not-a-cursor".into()),
            ..timeline_query(5)
        })
        .expect_err("bad cursor");
    assert_eq!(bad.code, ErrorCode::InvalidInput);

    // Context around a message, and its whole day.
    let ctx = core.message_context(guids::ME_CONFIRMS, &ContextMode::Around { n: 1 })?;
    assert!(ctx.messages.iter().any(|m| m.guid == guids::ME_CONFIRMS));
    assert!(ctx.messages.len() <= 3);
    assert_eq!(
        ctx.chat.as_ref().map(|c| c.guid.as_str()),
        Some(chats::ALEX)
    );
    let day = core.message_context(guids::ME_CONFIRMS, &ContextMode::Day { tz: TZ.into() })?;
    assert!(day.messages.iter().any(|m| m.guid == guids::ME_CONFIRMS));
    let image_ctx = core.message_context(guids::IMAGE, &ContextMode::Around { n: 0 })?;
    assert!(
        !image_ctx.attachments.is_empty(),
        "attachments come with the context"
    );
    let e = core
        .message_context("no-such-guid", &ContextMode::Around { n: 1 })
        .expect_err("unknown");
    assert_eq!(e.code, ErrorCode::NotFound);

    // Tags and notes on a message and a document.
    assert!(core.tag_add(guids::ALEX_ASKS, "Missed Exchange")?);
    assert!(!core.tag_add(guids::ALEX_ASKS, "Missed Exchange")?);
    let undated = docs_only.iter().find_map(|i| match i {
        UiTimelineItem::Document(d) if d.document_date_utc.is_none() => Some(d.clone()),
        _ => None,
    });
    let some_doc = docs_only
        .iter()
        .find_map(|i| match i {
            UiTimelineItem::Document(d) => Some(d.clone()),
            UiTimelineItem::Message(_) | UiTimelineItem::Recording(_) => None,
        })
        .ok_or("a document")?;
    assert!(core.tag_add(&some_doc.id, "For exhibit")?);
    assert_eq!(
        core.tags_for(&some_doc.id)?,
        vec!["For exhibit".to_string()]
    );
    let tags = core.tags_list()?;
    let missed = tags
        .iter()
        .find(|t| t.tag == "Missed Exchange")
        .ok_or("tag")?;
    assert!(missed.preset);
    assert_eq!(missed.count, 1);
    let custom = tags
        .iter()
        .find(|t| t.tag == "For exhibit")
        .ok_or("custom tag")?;
    assert!(!custom.preset);
    let note = core.note_add(guids::ALEX_ASKS, "First message after the new schedule.")?;
    assert_eq!(core.notes_for(guids::ALEX_ASKS)?, vec![note]);
    assert_eq!(
        core.note_add(guids::ALEX_ASKS, "   ")
            .expect_err("empty")
            .code,
        ErrorCode::InvalidInput
    );
    let tagged = core.timeline(UiTimelineQuery {
        tag: Some("Missed Exchange".into()),
        ..timeline_query(10)
    })?;
    assert_eq!(tagged.total, 1);

    // A date set by hand on a document with none.
    if let Some(d) = &undated {
        let updated = core.document_set_date(&d.id, "2025-03-09T18:00:00Z")?;
        assert_eq!(updated.date_source, Some(vault_core::DateSource::UserSet));
        assert!(updated.document_date_utc.is_some());
    }
    let full = core.document_get(&some_doc.id)?;
    assert_eq!(full.id, some_doc.id);
    let people = core.people()?;
    assert!(people.chats.iter().any(|c| c.guid == chats::GROUP));

    // Exhibit: the tagged message with ±2 context, plus the tagged document.
    let spec = ExportSpec {
        selection: UiExhibitSelection {
            tags: vec!["Missed Exchange".into()],
            context: 2,
            ..UiExhibitSelection::default()
        },
        document_ids: vec![some_doc.id.clone()],
        exhibit_label: "A".into(),
        bates_start: 1,
        timezone: TZ.into(),
        include_image_appendix: true,
        title: None,
        out_dir: None,
        // The stamped copies and the chronology are checked in tests/exhibit_outputs.rs.
        stamped_copies: false,
        chronology_docx: false,
        chronology_xlsx: false,
        chronology_private_notes: false,
        print_tag_names: false,
        recording_ids: Vec::new(),
        include_recording_audio: true,
        print_recording_titles: false,
    };
    let preview = core.export_preview(&spec)?;
    assert_eq!(preview.selected_messages, 1);
    assert!(
        preview.context_messages >= 1 && preview.context_messages <= 4,
        "{preview:?}"
    );
    assert!(
        preview.gaps >= 1,
        "messages after the context are left out: {preview:?}"
    );
    assert_eq!(preview.documents, 1);
    assert_eq!(preview.bates_prefix, "EX-A-");
    let e = core
        .export_preview(&ExportSpec {
            exhibit_label: "../A".into(),
            ..spec.clone()
        })
        .expect_err("bad label");
    assert_eq!(e.code, ErrorCode::InvalidInput);

    let out = app.root.join("Exhibits");
    fs::create_dir_all(&out)?;
    let run = |spec: &ExportSpec| -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let job = core.export_run(ExportSpec {
            out_dir: Some(out.display().to_string()),
            ..spec.clone()
        })?;
        let (done, progress) = app.wait("export-done", &job.job);
        let stages: Vec<&str> = progress
            .iter()
            .filter_map(|p| p["stage"].as_str())
            .collect();
        for stage in ["Gathering", "Rendering", "Writing", "Hashing"] {
            assert!(stages.contains(&stage), "missing {stage}: {stages:?}");
        }
        app.settle();
        Ok(done)
    };
    let done = run(&spec)?;
    assert!(done["error"].is_null(), "{done}");
    let result = &done["result"];
    let dir = PathBuf::from(result["out_dir"].as_str().ok_or("out_dir")?);
    assert_eq!(dir, out.join("Exhibit A"));
    assert_eq!(result["bates_first"], "EX-A-0001");
    let kinds: Vec<&str> = result["files"]
        .as_array()
        .ok_or("files")?
        .iter()
        .filter_map(|f| f["kind"].as_str())
        .collect();
    // Every file in the folder is listed, so the person hands over all of it.
    assert_eq!(
        kinds,
        ["Pdf", "CustodyJson", "Csv", "Document", "Checksums"]
    );
    let listed: Vec<String> = result["files"]
        .as_array()
        .ok_or("files")?
        .iter()
        .filter_map(|f| f["path"].as_str().map(str::to_string))
        .collect();
    let mut on_disk = Vec::new();
    for entry in walkdir_files(&dir) {
        on_disk.push(entry.display().to_string());
    }
    let mut listed_sorted = listed.clone();
    listed_sorted.sort();
    on_disk.sort();
    assert_eq!(listed_sorted, on_disk);
    let sums_entry = &result["files"][4];
    assert_eq!(
        sums_entry["sha256"].as_str().unwrap_or(""),
        sha256_bytes(&fs::read(dir.join(desktop::SUMS_FILE))?).0
    );
    let pdf_path = dir.join("Exhibit A.pdf");
    let pdf = fs::read(&pdf_path)?;
    assert!(pdf.starts_with(b"%PDF"));
    assert_eq!(
        sha256_bytes(&pdf).0,
        result["pdf_sha256"].as_str().unwrap_or("")
    );
    // SHA256SUMS describes every file on disk, the document copy included.
    let sums = parse_sums(&fs::read_to_string(dir.join(desktop::SUMS_FILE))?);
    assert!(sums.len() >= 4, "{sums:?}");
    for (name, hash) in &sums {
        let (actual, _) = sha256_file(&dir.join(name))?;
        assert_eq!(&actual.0, hash, "{name}");
    }
    let doc_copy = sums
        .keys()
        .find(|n| n.starts_with("documents/D-1 "))
        .ok_or("document copy")?;
    assert_eq!(sums[doc_copy], some_doc.sha256.0);
    let custody: Value = serde_json::from_slice(&fs::read(dir.join(desktop::CUSTODY_FILE))?)?;
    assert!(custody["packet"].is_object(), "tagged packet recorded");
    assert_eq!(custody["documents"].as_array().map(Vec::len), Some(1));
    assert_eq!(custody["vault"]["verified_before_export"], true);
    let roles: Vec<&str> = custody["messages"]
        .as_array()
        .ok_or("messages")?
        .iter()
        .filter_map(|m| m["packet_role"].as_str())
        .collect();
    assert!(
        roles.contains(&"selected") && roles.contains(&"context"),
        "{roles:?}"
    );
    let csv = fs::read_to_string(dir.join(desktop::CSV_FILE))?;
    assert!(
        csv.lines()
            .next()
            .is_some_and(|h| h.contains("packet_role"))
    );
    // Tag names are hers: unless she turns them on, no file in the exhibit carries them.
    assert!(
        !csv.contains("Missed Exchange"),
        "tag name in the spreadsheet"
    );
    let custody_text = fs::read_to_string(dir.join(desktop::CUSTODY_FILE))?;
    assert!(
        !custody_text.contains("Missed Exchange"),
        "tag name in the custody record"
    );
    assert_eq!(custody["packet"]["selected_by_tags"], serde_json::json!([]));

    // A second exhibit into the same folder never overwrites the first.
    let done = run(&spec)?;
    assert_eq!(
        done["result"]["out_dir"].as_str().map(PathBuf::from),
        Some(out.join("Exhibit A (2)"))
    );
    assert_eq!(
        sha256_bytes(&fs::read(&pdf_path)?).0,
        result["pdf_sha256"].as_str().unwrap_or("")
    );

    // When she asks for them, the tag names are printed.
    let done = run(&ExportSpec {
        exhibit_label: "T".into(),
        print_tag_names: true,
        ..spec.clone()
    })?;
    assert!(done["error"].is_null(), "{done}");
    let tagged_dir = PathBuf::from(done["result"]["out_dir"].as_str().ok_or("out_dir")?);
    assert!(fs::read_to_string(tagged_dir.join(desktop::CSV_FILE))?.contains("Missed Exchange"));

    // A documents-only exhibit and a whole-conversation exhibit both work.
    let done = run(&ExportSpec {
        selection: UiExhibitSelection::default(),
        exhibit_label: "B".into(),
        ..spec.clone()
    })?;
    assert!(done["error"].is_null(), "{done}");
    let done = run(&ExportSpec {
        selection: UiExhibitSelection {
            chat_guids: vec![chats::ALEX.into()],
            ..UiExhibitSelection::default()
        },
        document_ids: Vec::new(),
        exhibit_label: "C".into(),
        ..spec.clone()
    })?;
    assert!(done["error"].is_null(), "{done}");
    let home = core.case_overview()?;
    assert_eq!(home.exhibits_made, 5);
    // Exhibits are made, but the overnight review has not run: the path still points there.
    assert_eq!(home.next_step, NextStep::PrepareOvernight);
    assert_eq!(
        home.path.steps[4].detail.as_deref(),
        Some("5 exhibits made")
    );

    // Verify, lock, wrong passphrase, unlock.
    let report = core.vault_verify()?;
    assert!(report.is_ok(), "{report:?}");
    // The UI takes the verdict from `ok`, which covers the document checks too.
    let wire = serde_json::to_value(&report)?;
    assert_eq!(wire["ok"], true);
    assert!(
        wire["documents_checked"].as_u64().is_some_and(|n| n >= 1),
        "{wire}"
    );
    assert!(wire["documents_altered"].is_array());
    assert!(wire["documents_without_bytes"].is_array());
    core.lock_case(LockReason::User);
    assert!(core.app_state().unlocked.is_none());
    assert_eq!(
        core.timeline(timeline_query(5)).expect_err("locked").code,
        ErrorCode::NoCaseOpen
    );
    let e = core
        .vault_open(&case_dir, &secret("wrong passphrase".into()))
        .expect_err("wrong");
    assert_eq!(e.code, ErrorCode::WrongPassphrase);
    assert!(e.message.contains("passphrase"));
    let e = core
        .vault_open(&app.root, &secret(PASSPHRASE.into()))
        .expect_err("not a case");
    assert_eq!(e.code, ErrorCode::NotFound);
    core.vault_open(&case_dir, &secret(PASSPHRASE.into()))?;

    // Delete: a wrong passphrase deletes nothing and keeps the case open.
    let e = core
        .case_wipe(&case_dir, &secret("wrong passphrase".into()))
        .expect_err("wrong");
    assert_eq!(e.code, ErrorCode::WrongPassphrase);
    assert!(case_dir.join("vault.db").is_file());
    assert!(core.app_state().unlocked.is_some());
    let report = core.case_wipe(&case_dir, &secret(PASSPHRASE.into()))?;
    assert!(report.files_removed >= 3, "{report:?}");
    assert!(report.bytes_removed > 0);
    assert!(!case_dir.exists());
    let state = core.app_state();
    assert!(state.unlocked.is_none());
    assert!(state.recent_vaults.iter().all(|r| r.path != case.path));
    // The exhibit files made earlier are the person's: untouched.
    assert!(pdf_path.is_file());
    assert!(
        backup_dir.join("Manifest.plist").is_file(),
        "the backup is never touched"
    );
    Ok(())
}

// ------------------------------------------------------------------------ the rest

#[test]
fn settings_persist_and_discreet_mode_sets_the_title() -> TestResult {
    let app = App::new();
    let mut s = app.core.settings();
    assert_eq!(s.auto_lock_minutes, 5);
    assert_eq!(s.context_messages, 10);
    s.discreet_mode = true;
    s.default_timezone = TZ.into();
    s.look = desktop::types::Look::Chambers;
    app.core.settings_set(s.clone())?;
    assert_eq!(app.core.window_title(), desktop::DISCREET_TITLE);
    assert_eq!(
        app.sink
            .titles
            .lock()
            .map(|t| t.last().cloned())
            .ok()
            .flatten()
            .as_deref(),
        Some("Notes")
    );
    let bad = Settings {
        default_timezone: "Nowhere/Land".into(),
        ..s.clone()
    };
    assert_eq!(
        app.core.settings_set(bad).expect_err("bad zone").code,
        ErrorCode::InvalidInput
    );

    // A new start reads them back; the file holds no secrets.
    let again = Core::new(app.opts.clone(), Arc::new(desktop::NullSink))?;
    assert_eq!(again.settings(), s);
    assert_eq!(again.window_title(), "Notes");
    let text = fs::read_to_string(app.opts.config_dir.join(desktop::config::CONFIG_FILE))?;
    assert!(text.contains("\"look\": \"chambers\""), "{text}");
    Ok(())
}

#[test]
fn idle_lock_closes_sources_and_tells_the_window() -> TestResult {
    let app = App::new();
    let core = &app.core;
    let parent = app.root.join("Cases");
    fs::create_dir_all(&parent)?;
    core.vault_create(&parent, "Idle case", &secret(PASSPHRASE.into()))?;
    let backup = write_fixture_backup(&app.root);
    core.source_open(
        &SourceSpec::Backup {
            path: backup.display().to_string(),
        },
        Some(secret(BACKUP_PASSWORD.into())),
    )?;
    assert_eq!(app.work_entries().len(), 1);

    let mut s = core.settings();
    s.auto_lock_minutes = 1;
    core.settings_set(s)?;
    core.activity();
    assert!(!core.check_idle(Instant::now() + Duration::from_secs(30)));
    assert!(core.app_state().unlocked.is_some());
    assert!(core.check_idle(Instant::now() + Duration::from_secs(61)));
    assert!(core.app_state().unlocked.is_none());
    assert!(
        app.work_entries().is_empty(),
        "decrypted copies removed at lock"
    );
    let (event, payload) = app.rx.recv_timeout(Duration::from_secs(5))?;
    assert_eq!(event, "locked");
    assert_eq!(payload["reason"], "Idle");

    // 0 means never.
    core.vault_open(&parent.join("Idle case"), &secret(PASSPHRASE.into()))?;
    let mut s = core.settings();
    s.auto_lock_minutes = 0;
    core.settings_set(s)?;
    assert!(!core.check_idle(Instant::now() + Duration::from_secs(86_400)));
    Ok(())
}

#[test]
fn start_up_sweeps_stale_work_folders_and_shutdown_cleans_up() -> TestResult {
    let app = App::new();
    let stale = app.opts.work_root.join("evault-source-left-by-a-crash");
    fs::create_dir_all(stale.join("source"))?;
    fs::write(
        stale.join("source").join("sms.db"),
        b"fictional decrypted copy",
    )?;
    let core = Core::new(app.opts.clone(), Arc::new(desktop::NullSink))?;
    assert!(!stale.exists());

    let backup = write_fixture_backup(&app.root);
    let parent = app.root.join("Cases");
    fs::create_dir_all(&parent)?;
    core.vault_create(&parent, "Sweep case", &secret(PASSPHRASE.into()))?;
    core.source_open(
        &SourceSpec::Backup {
            path: backup.display().to_string(),
        },
        Some(secret(BACKUP_PASSWORD.into())),
    )?;
    assert!(!app.work_entries().is_empty());
    core.shutdown();
    assert!(app.work_entries().is_empty());
    Ok(())
}

#[test]
fn mac_messages_states_and_loose_databases() -> TestResult {
    let app = App::new();
    let messages = app.root.join("Messages");
    fs::create_dir_all(&messages)?;
    assert_eq!(
        app.core.sources_discover().mac_messages.state,
        MacMessagesState::NotFound
    );

    write_sms_db(&messages.join("chat.db"), Scenario::Standard)?;
    let found = app.core.sources_discover();
    assert_eq!(found.mac_messages.state, MacMessagesState::Readable);
    assert!(found.mac_messages.help_steps.is_empty());

    // The Mac's own database opens as a source (no contacts in the fixture home folder),
    // once a case is unlocked.
    let parent = app.root.join("Cases");
    fs::create_dir_all(&parent)?;
    app.core
        .vault_create(&parent, "Mac case", &secret(PASSPHRASE.into()))?;
    let session = app.core.source_open(&SourceSpec::MacMessages, None)?;
    assert_eq!(session.label, "Messages on this Mac");
    assert_eq!(session.kind, SourceKind::MacMessagesDb);
    assert!(!app.core.source_threads(&session.session)?.is_empty());
    app.core.source_close(&session.session);

    // A loose sms.db.
    let loose = app.root.join("loose").join("sms.db");
    fs::create_dir_all(loose.parent().ok_or("parent")?)?;
    write_sms_db(&loose, Scenario::Standard)?;
    let session = app.core.source_open(
        &SourceSpec::MessagesDb {
            path: loose.display().to_string(),
        },
        None,
    )?;
    assert_eq!(session.kind, SourceKind::RawMessagesDb);
    app.core.source_close(&session.session);

    // A folder that is not a backup.
    let e = app
        .core
        .source_open(
            &SourceSpec::Backup {
                path: app.root.join("loose").display().to_string(),
            },
            None,
        )
        .expect_err("not a backup");
    assert_eq!(e.code, ErrorCode::InvalidInput);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let db = messages.join("chat.db");
        fs::set_permissions(&db, fs::Permissions::from_mode(0o000))?;
        // Root can read anything; the check only means something for a normal user.
        if fs::File::open(&db).is_err() {
            let found = app.core.sources_discover();
            assert_eq!(
                found.mac_messages.state,
                MacMessagesState::NeedsFullDiskAccess
            );
            assert_eq!(found.mac_messages.help_steps.len(), 3);
            let e = app
                .core
                .source_open(&SourceSpec::MacMessages, None)
                .expect_err("blocked");
            assert_eq!(e.code, ErrorCode::NeedsFullDiskAccess);
        }
        fs::set_permissions(&db, fs::Permissions::from_mode(0o600))?;
    }
    assert!(app.work_entries().is_empty());
    Ok(())
}

#[test]
fn jobs_can_be_stopped_and_only_one_of_a_kind_runs() -> TestResult {
    let app = App::new();
    let core = &app.core;
    let parent = app.root.join("Cases");
    fs::create_dir_all(&parent)?;
    core.vault_create(&parent, "Busy case", &secret(PASSPHRASE.into()))?;
    let dir = app.root.join("many");
    fs::create_dir_all(&dir)?;
    for i in 0..600 {
        fs::write(
            dir.join(format!("note-{i:04}.txt")),
            format!("Fictional note {i} about the exchange."),
        )?;
    }
    let job = core.documents_import(vec![dir.display().to_string()])?;
    let busy = core
        .documents_import(vec![dir.display().to_string()])
        .expect_err("busy");
    assert_eq!(busy.code, ErrorCode::Busy);
    core.job_cancel(&job.job);
    let (done, _) = app.wait("docs-done", &job.job);
    assert_eq!(done["error"]["code"], "Cancelled", "{done}");
    app.settle();
    assert_eq!(
        core.case_overview()?.overview.document_count,
        0,
        "nothing half-saved"
    );
    assert!(app.work_entries().is_empty());

    // Nothing chosen.
    assert_eq!(
        core.documents_import(Vec::new()).expect_err("empty").code,
        ErrorCode::InvalidInput
    );
    // No case open.
    core.lock_case(LockReason::User);
    assert_eq!(
        core.documents_import(vec![dir.display().to_string()])
            .expect_err("locked")
            .code,
        ErrorCode::NoCaseOpen
    );
    Ok(())
}

#[test]
fn ipc_shapes_match_the_ui() -> TestResult {
    // What the UI sends.
    let spec: SourceSpec = serde_json::from_str(r#"{"Backup":{"path":"/x"}}"#)?;
    assert_eq!(spec, SourceSpec::Backup { path: "/x".into() });
    let spec: SourceSpec = serde_json::from_str(r#""MacMessages""#)?;
    assert_eq!(spec, SourceSpec::MacMessages);
    let mode: ContextMode = serde_json::from_str(r#"{"Day":{"tz":"America/Chicago"}}"#)?;
    assert_eq!(mode, ContextMode::Day { tz: TZ.into() });
    let q: UiTimelineQuery = serde_json::from_str(
        r#"{"text":null,"chat_guids":[],"handle_keys":[],"kinds":["Document"],"since":null,
            "until":"2025-03-04T15:42:00Z","tag":null,"cursor":null,"direction":"Backward","limit":200}"#,
    )?;
    assert_eq!(q.kinds, vec![TimelineKind::Document]);
    assert_eq!(q.direction, UiPageDirection::Backward);
    let export: ExportSpec = serde_json::from_str(
        r#"{"selection":{"chat_guids":[],"handle_keys":[],"since":null,"until":null,"tags":["For exhibit"],"context":10},
            "document_ids":["d1"],"exhibit_label":"A","bates_start":1,"timezone":"America/Chicago",
            "include_image_appendix":true,"title":null,"out_dir":null}"#,
    )?;
    assert_eq!(export.selection.context, 10);
    let settings: Settings = serde_json::from_str(
        r#"{"auto_lock_minutes":5,"discreet_mode":false,"look":"plain","default_timezone":"UTC","context_messages":10}"#,
    )?;
    assert_eq!(settings.look, desktop::types::Look::Plain);
    // New installs start on Sky; a file saved before Sky existed keeps its look.
    assert_eq!(Settings::default().look, desktop::types::Look::Sky);
    let old: Settings = serde_json::from_str(
        r#"{"auto_lock_minutes":5,"discreet_mode":false,"look":"docket","default_timezone":"UTC","context_messages":10}"#,
    )?;
    assert_eq!(old.look, desktop::types::Look::Docket);
    assert_eq!(serde_json::to_value(desktop::types::Look::Sky)?, "sky");
    let sel: ImportSelection = serde_json::from_str(
        r#"{"chat_guids":["a"],"handle_keys":[],"since":"2025-01-01T06:00:00Z","until":null}"#,
    )?;
    assert_eq!(sel.chat_guids, ["a"]);

    // What the UI receives.
    let err = serde_json::to_value(desktop::ApiError::new(ErrorCode::WrongPassword, "x"))?;
    assert_eq!(
        err,
        serde_json::json!({"code": "WrongPassword", "message": "x"})
    );
    let locked = serde_json::to_value(desktop::types::Locked {
        reason: LockReason::Idle,
    })?;
    assert_eq!(locked, serde_json::json!({"reason": "Idle"}));
    assert_eq!(
        serde_json::to_value(MacMessagesState::NeedsFullDiskAccess)?,
        "NeedsFullDiskAccess"
    );
    Ok(())
}

#[test]
fn a_locked_case_opens_no_source_and_keeps_no_decrypted_copy() -> TestResult {
    let app = App::new();
    let core = &app.core;
    let backup = write_fixture_backup(&app.root);
    let spec = SourceSpec::Backup {
        path: backup.display().to_string(),
    };
    // No case unlocked yet: nothing is opened or decrypted.
    let e = core
        .source_open(&spec, Some(secret(BACKUP_PASSWORD.into())))
        .expect_err("no case");
    assert_eq!(e.code, ErrorCode::NoCaseOpen);
    assert!(app.work_entries().is_empty(), "{:?}", app.work_entries());

    let parent = app.root.join("Cases");
    fs::create_dir_all(&parent)?;
    core.vault_create(&parent, "Lock race case", &secret(PASSPHRASE.into()))?;
    let info = core.source_open(&spec, Some(secret(BACKUP_PASSWORD.into())))?;
    assert!(!app.work_entries().is_empty());
    core.lock_case(LockReason::User);
    assert!(
        app.work_entries().is_empty(),
        "lock deletes the decrypted copies"
    );
    // After the lock: listing conversations and opening again are both refused.
    assert_eq!(
        core.source_threads(&info.session).expect_err("locked").code,
        ErrorCode::NoCaseOpen
    );
    assert_eq!(
        core.source_open(&spec, Some(secret(BACKUP_PASSWORD.into())))
            .expect_err("locked")
            .code,
        ErrorCode::NoCaseOpen
    );
    assert!(app.work_entries().is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_backups_folder_macos_will_not_list_is_reported_as_needing_permission() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new();
    let root = app.root.join("Backup");
    write_fixture_backup(&app.root);
    let found = app.core.sources_discover();
    assert_eq!(found.backups.len(), 1);
    assert!(!found.backups_need_full_disk_access);
    assert!(found.backup_help_steps.is_empty());

    fs::set_permissions(&root, fs::Permissions::from_mode(0o000))?;
    let listable = fs::read_dir(&root).is_ok();
    let found = app.core.sources_discover();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
    if listable {
        // Running with privileges that ignore folder permissions: nothing to check.
        return Ok(());
    }
    assert!(found.backups.is_empty());
    assert!(found.backups_need_full_disk_access);
    assert_eq!(
        found.backup_help_steps.len(),
        desktop::FULL_DISK_ACCESS_STEPS.len()
    );
    let wire = serde_json::to_value(&found)?;
    assert_eq!(wire["backups_need_full_disk_access"], true);
    Ok(())
}
