//! WhatsApp in the desktop backend: an encrypted fixture backup that holds only WhatsApp
//! (no Messages database), its chats listed and imported as their own record, and a WhatsApp
//! "Export chat" file imported after she says which name is hers.
//!
//! All data is fictional: "Alex Example" (+1 555 0100 123), "Sam Parent", example names.

use std::fs;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use desktop::commands::secret;
use desktop::types::{
    ChatExportChoices, ImportSelection, SourceSpec, UiTimelineItem, UiTimelineQuery,
};
use desktop::{Core, CoreOptions, ErrorCode, EventSink};
use ingest_whatsapp::testkit::{jids, names, write_backup, write_iphone_export_zip};
use serde_json::Value;
use vault_core::{KdfParams, Service, SourceKind};

const PASSPHRASE: &str = "fictional case passphrase for Sam Parent";
const BACKUP_PASSWORD: &str = "fictional-backup-password";

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

struct Sink(Mutex<Sender<(String, Value)>>);

impl EventSink for Sink {
    fn emit(&self, event: &str, payload: Value) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }

    fn set_title(&self, _title: &str) {}
}

fn wait(rx: &Receiver<(String, Value)>, job: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (event, payload) = rx.recv_timeout(left).expect("import-done in time");
        if event == "import-done" && payload["job"] == job {
            return payload;
        }
    }
}

fn settle(core: &Core) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while core.jobs_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn messages(core: &Core) -> Vec<vault_core::Message> {
    let page = core
        .timeline(UiTimelineQuery {
            limit: 1000,
            ..UiTimelineQuery::default()
        })
        .expect("timeline");
    page.items
        .into_iter()
        .filter_map(|i| match i {
            UiTimelineItem::Message(m) => Some(m),
            UiTimelineItem::Document(_) | UiTimelineItem::Recording(_) => None,
        })
        .collect()
}

fn choices(owner: Option<&str>) -> ChatExportChoices {
    ChatExportChoices {
        owner_name: owner.map(str::to_string),
        time_zone: Some("America/New_York".into()),
        date_order: None,
    }
}

#[test]
fn whatsapp_from_a_backup_and_from_a_chat_export() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().to_path_buf();
    let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.backup_root = Some(root.join("Backup"));
    opts.mac_messages_dir = Some(root.join("Messages"));
    opts.ocr = false;
    let (tx, rx) = channel();
    let core = Core::new(opts, Arc::new(Sink(Mutex::new(tx))))?;
    core.acknowledge_disclaimer()?;
    let parent = root.join("Cases");
    fs::create_dir_all(&parent)?;
    core.vault_create(&parent, "Parent v. Example", &secret(PASSPHRASE.into()))?;

    // An encrypted backup with WhatsApp only.
    let backup_dir = root.join("Backup").join("00008101-WHATSAPP");
    write_backup(&backup_dir, Some(BACKUP_PASSWORD))?;
    let found = core.sources_discover();
    assert_eq!(found.backups.len(), 1);
    let spec = SourceSpec::Backup {
        path: found.backups[0].path.clone(),
    };
    let session = core.source_open(&spec, Some(secret(BACKUP_PASSWORD.into())))?;
    assert!(!session.has_messages);
    assert_eq!(session.whatsapp, vec!["WhatsApp".to_string()]);

    // Its chats are listed as WhatsApp, with the contact's name from the phone.
    let threads = core.source_threads(&session.session)?;
    assert!(threads.len() >= 2, "{threads:?}");
    assert!(threads.iter().all(|t| t.service == Service::WhatsApp));
    assert!(
        threads
            .windows(2)
            .all(|w| w[0].message_count >= w[1].message_count)
    );
    let alex_guid = format!("{}{}", ingest_whatsapp::CHAT_GUID_PREFIX, jids::ALEX);
    let alex = threads
        .iter()
        .find(|t| t.chat_guid == alex_guid)
        .ok_or("Alex's WhatsApp chat")?;
    assert_eq!(alex.label(), names::ALEX_CONTACT);

    // A chat that is not there is refused, nothing saved.
    let job = core.import_start(
        &session.session,
        ImportSelection {
            chat_guids: vec!["whatsapp:nobody@s.whatsapp.net".into()],
            ..ImportSelection::default()
        },
    )?;
    let done = wait(&rx, &job.job);
    assert_eq!(done["error"]["code"], "NotFound", "{done}");
    settle(&core);

    // Import Alex's chat.
    let job = core.import_start(
        &session.session,
        ImportSelection {
            chat_guids: vec![alex_guid.clone()],
            ..ImportSelection::default()
        },
    )?;
    let done = wait(&rx, &job.job);
    assert!(done["error"].is_null(), "{done}");
    assert!(done["summary"]["messages_added"].as_u64().unwrap_or(0) >= 5);
    assert!(done["summary"]["attachments_added"].as_u64().unwrap_or(0) >= 1);
    settle(&core);
    let msgs = messages(&core);
    assert!(!msgs.is_empty());
    assert!(msgs.iter().all(|m| m.service == Service::WhatsApp));
    let records = core.case_overview()?.overview.records;
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].source_kind,
        SourceKind::IosBackup { encrypted: true }
    );
    core.source_close(&session.session);

    // A chat export: preview, a name that is not in it, then hers.
    let export = write_iphone_export_zip(&root.join("Downloads"))?;
    let info = core.chat_export_preview(&export)?;
    assert!(info.warning.contains("weaker than a phone backup"));
    // Alex's chat from the backup starts in March 2025; this export is from January, so no
    // message would show twice and nothing is asked.
    assert_eq!(info.same_chat_from_backup, None, "{info:?}");
    // An export of the same chat over the same days is the same messages again: the screen
    // asks before a second copy doubles every message.
    let same = root
        .join("Downloads")
        .join("WhatsApp Chat - Alex Example.txt");
    fs::write(
        &same,
        "[3/1/25, 7:00:00\u{202f}AM] Alex Example: Pickup is at the school gate today.\n\
         [3/1/25, 7:05:00\u{202f}AM] Sam Parent: OK, see you there.\n",
    )?;
    let twice = core.chat_export_preview(&same)?;
    assert_eq!(
        twice.same_chat_from_backup.as_deref(),
        Some(names::ALEX_CONTACT),
        "{twice:?}"
    );
    assert!(
        info.preview
            .names
            .iter()
            .any(|n| n.name == names::EXPORT_OWNER)
    );
    let job = core.chat_export_import(export.clone(), choices(Some("Nobody Here")))?;
    let done = wait(&rx, &job.job);
    assert_eq!(done["error"]["code"], "InvalidInput", "{done}");
    settle(&core);
    let job = core.chat_export_import(export.clone(), choices(Some(names::EXPORT_OWNER)))?;
    let done = wait(&rx, &job.job);
    assert!(done["error"].is_null(), "{done}");
    assert!(done["summary"]["messages_added"].as_u64().unwrap_or(0) >= 5);
    settle(&core);
    let records = core.case_overview()?.overview.records;
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .any(|r| r.source_kind == SourceKind::WhatsAppChatExport)
    );
    assert!(
        messages(&core)
            .iter()
            .any(|m| m.is_from_me && m.service == Service::WhatsApp)
    );

    // A file that is not a chat export is refused in plain words.
    let junk = root.join("notes.txt");
    fs::write(&junk, "just a shopping list")?;
    let e = core.chat_export_preview(&junk).expect_err("not an export");
    assert_eq!(e.code, ErrorCode::InvalidInput);
    Ok(())
}
