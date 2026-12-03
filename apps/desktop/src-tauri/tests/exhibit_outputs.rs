//! Make an exhibit's newer outputs, driven through `Core`: the transcript of a voice note under
//! its attachment in the PDF (with "Machine-made transcript: check it against the audio." and
//! the notice), the transcripts in the custody JSON, the copies of the documents with page
//! numbers (on unless turned off), and the list of events for Word and Excel (her private notes
//! only when she asks). Every file is in `SHA256SUMS`.
//!
//! Everything here is fictional: "Alex Example", Sam, Riley, +1 555 0100, example.com.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use desktop::types::{ExportFileKind, ExportResult, ExportSpec, UiExhibitSelection};
use desktop::{CUSTODY_FILE, Core, CoreOptions, EventSink, SUMS_FILE};
use serde_json::Value;
use vault_core::hash::sha256_bytes;
use vault_core::testkit::{fast_kdf, sample_document_import, sample_extraction};
use vault_core::{Attachment, KdfParams, SecretString, Transcript, TranscriptSegment, Vault};

const PASSPHRASE: &str = "fictional passphrase for Alex Example";
const WAIT: Duration = Duration::from_secs(180);
const ALEX_CHAT: &str = "iMessage;-;+15550100";
const VOICE: &[u8] = b"OggS fictional voice note from Alex Example";
const SPOKEN_1: &str = "Running ten minutes late.";
const SPOKEN_2: &str = "Riley left the blue backpack in my car.";
const PRIVATE_NOTE: &str = "Fictional private note: ask Sam whether he saw the pickup.";

// ------------------------------------------------------------------ events

struct ChannelSink(Mutex<Sender<(String, Value)>>);

impl EventSink for ChannelSink {
    fn emit(&self, event: &str, payload: Value) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send((event.to_string(), payload));
        }
    }
}

fn new_core(root: &Path) -> (Arc<Core>, Receiver<(String, Value)>) {
    let (tx, rx) = channel();
    let mut opts = CoreOptions::new(root.join("config"), root.join("work"));
    opts.kdf = KdfParams::INSECURE_FAST_FOR_TESTS;
    opts.backup_root = Some(root.join("Backup"));
    opts.ocr = false;
    opts.models_dir = root.join("models");
    let core = Core::new(opts, Arc::new(ChannelSink(Mutex::new(tx)))).expect("core");
    (core, rx)
}

// ------------------------------------------------------------------ fictional case

fn transcript() -> Transcript {
    Transcript {
        text: format!("{SPOKEN_1} {SPOKEN_2}"),
        language: Some("en".into()),
        segments: vec![
            TranscriptSegment {
                start_ms: 400,
                end_ms: 2_100,
                text: SPOKEN_1.into(),
            },
            TranscriptSegment {
                start_ms: 64_300,
                end_ms: 67_900,
                text: SPOKEN_2.into(),
            },
        ],
        engine: "sherpa-onnx 2.0.3".into(),
        model_id: "parakeet-v3-int8".into(),
        duration_ms: 68_000,
        created_utc: Utc.with_ymd_and_hms(2024, 3, 12, 9, 0, 0).unwrap(),
        incomplete: false,
    }
}

/// The sample case and documents, a transcribed voice note on Alex's first message, a tag and
/// a private note on that message.
fn build_case(root: &Path) -> PathBuf {
    let work = root.join("seed");
    let mut ex = sample_extraction(&work, "rec-exhibit");
    let path = work.join("PTT-20240301-WA0001.opus");
    fs::write(&path, VOICE).expect("write audio");
    ex.attachments.push(Attachment {
        guid: "ATT-VOICE".into(),
        message_guid: "MSG-0001".into(),
        device_path: None,
        transfer_name: Some("PTT-20240301-WA0001.opus".into()),
        mime_type: Some("audio/ogg".into()),
        uti: None,
        size_bytes: Some(VOICE.len() as u64),
        sha256: Some(sha256_bytes(VOICE)),
        local_path: Some(path),
        rendition: None,
        missing: false,
    });
    for m in &mut ex.messages {
        if m.guid == "MSG-0001" {
            m.attachment_guids.push("ATT-VOICE".into());
        }
    }
    let docs = sample_document_import(&root.join("seed-docs"), "rec-docs");
    let dir = root.join("Cases").join("Example v Example");
    fs::create_dir_all(root.join("Cases")).expect("mkdir");
    let mut v = Vault::create_with_params(
        &dir,
        "Example v. Example (fictional)",
        &SecretString::from(PASSPHRASE),
        fast_kdf(),
    )
    .expect("create vault");
    v.import_extraction(&ex).expect("import");
    v.import_documents(&docs).expect("documents");
    v.save_transcript(&sha256_bytes(VOICE), &transcript())
        .expect("transcript");
    v.add_tag("MSG-0001", "Missed Exchange").expect("tag");
    v.add_note("MSG-0001", PRIVATE_NOTE).expect("note");
    drop(v);
    dir
}

fn spec(out: &Path, label: &str) -> ExportSpec {
    ExportSpec {
        selection: UiExhibitSelection {
            chat_guids: vec![ALEX_CHAT.into()],
            ..UiExhibitSelection::default()
        },
        document_ids: vec!["DOC-PDF".into(), "DOC-NOTE".into()],
        exhibit_label: label.into(),
        bates_start: 1,
        timezone: "America/Chicago".into(),
        include_image_appendix: false,
        title: Some("Messages with Alex Example (fictional)".into()),
        out_dir: Some(out.display().to_string()),
        stamped_copies: true,
        chronology_docx: true,
        chronology_xlsx: true,
        chronology_private_notes: false,
        print_tag_names: true,
        recording_ids: Vec::new(),
        include_recording_audio: true,
        print_recording_titles: false,
    }
}

fn export(core: &Arc<Core>, rx: &Receiver<(String, Value)>, spec: ExportSpec) -> ExportResult {
    let job = core.export_run(spec).expect("start export").job;
    let deadline = Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let (name, payload) = rx.recv_timeout(left).expect("event in time");
        if name == "export-done" && payload["job"] == job.as_str() {
            assert!(payload["error"].is_null(), "{payload}");
            return serde_json::from_value(payload["result"].clone()).expect("result");
        }
    }
}

// ------------------------------------------------------------------ reading the files

/// Text of a PDF (pdftotext when installed, else lopdf), whitespace collapsed.
fn pdf_text(path: &Path) -> String {
    let raw = Command::new("pdftotext")
        .args(["-enc", "UTF-8"])
        .arg(path)
        .arg("-")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_else(|| {
            let doc = lopdf::Document::load(path).expect("lopdf parses the PDF");
            let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
            doc.extract_text(&pages).expect("lopdf extracts text")
        });
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every XML part of an Office file, joined (enough to look for words).
fn office_text(path: &Path) -> String {
    let file = fs::File::open(path).expect("open office file");
    let mut zip = zip::ZipArchive::new(file).expect("an Office file is a zip");
    let mut all = String::new();
    for i in 0..zip.len() {
        let mut part = zip.by_index(i).expect("part");
        if part.name().expect("part name").ends_with(".xml") {
            let mut s = String::new();
            part.read_to_string(&mut s).expect("xml text");
            all.push_str(&s);
        }
    }
    all
}

fn files_of(result: &ExportResult, kind: ExportFileKind) -> Vec<PathBuf> {
    result
        .files
        .iter()
        .filter(|f| f.kind == kind)
        .map(|f| PathBuf::from(&f.path))
        .collect()
}

// ------------------------------------------------------------------ tests

#[test]
fn exhibit_carries_transcripts_stamped_copies_and_lists_of_events() {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path();
    let case = build_case(root);
    let (core, rx) = new_core(root);
    core.vault_open(&case, &SecretString::from(PASSPHRASE))
        .expect("open");
    let out = root.join("Exhibits");
    fs::create_dir_all(&out).expect("mkdir");

    let result = export(&core, &rx, spec(&out, "A"));
    let dir = PathBuf::from(&result.out_dir);

    // The PDF: the transcript under the voice note, with the line and the notice.
    let pdf = files_of(&result, ExportFileKind::Pdf);
    assert_eq!(pdf.len(), 1);
    let text = pdf_text(&pdf[0]);
    for needle in [
        "PTT-20240301-WA0001.opus",
        "Machine-made transcript: check it against the audio.",
        "Machine transcript made on this computer",
        "0:00",
        SPOKEN_1,
        "1:04",
        SPOKEN_2,
    ] {
        assert!(text.contains(needle), "PDF is missing {needle:?}:\n{text}");
    }

    // The custody record lists the transcript and says it is printed.
    let custody: Value =
        serde_json::from_slice(&fs::read(dir.join(CUSTODY_FILE)).expect("custody")).expect("json");
    assert_eq!(custody["format_version"], 4);
    let transcripts = custody["transcripts"].as_array().expect("transcripts");
    assert_eq!(transcripts.len(), 1);
    let t = &transcripts[0];
    assert_eq!(t["attachment_sha256"], sha256_bytes(VOICE).0);
    assert_eq!(t["model_id"], "parakeet-v3-int8");
    assert_eq!(t["engine"], "sherpa-onnx 2.0.3");
    assert_eq!(t["text"], format!("{SPOKEN_1} {SPOKEN_2}"));
    assert_eq!(t["incomplete"], false);
    assert_eq!(t["content_sha256"], transcript().content_sha256().0);
    assert!(
        t["notice"]
            .as_str()
            .unwrap_or_default()
            .contains("Machine transcript")
    );
    assert_eq!(
        t["exhibit_line"],
        "Machine-made transcript: check it against the audio."
    );
    assert_eq!(custody["counts"]["transcripts"], 1);
    let voice = custody["attachments"]
        .as_array()
        .expect("attachments")
        .iter()
        .find(|a| a["sha256"] == sha256_bytes(VOICE).0)
        .expect("voice note listed");
    assert_eq!(voice["transcript_in_pdf"], true);
    assert_eq!(custody["vault"]["transcripts_checked"], 1);
    assert_eq!(custody["vault"]["transcript_digest_matches"], true);

    // The copies with page numbers: one per document, numbered on from the PDF.
    let copies = files_of(&result, ExportFileKind::DocumentCopy);
    assert_eq!(copies.len(), 2, "{:?}", result.files);
    for c in &copies {
        assert!(c.is_file());
        assert_eq!(
            c.parent()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str()),
            Some("Exhibit A documents")
        );
    }
    let listed = custody["document_copies"]["copies"]
        .as_array()
        .expect("copies listed");
    assert_eq!(listed.len(), 2);
    let stamped: Vec<&Value> = listed.iter().filter(|c| c["stamped"] == true).collect();
    assert!(!stamped.is_empty(), "{listed:?}");
    assert_eq!(
        custody["document_copies"]["bates_first"],
        format!("EX-A-{:04}", result.page_count + 1)
    );
    // The originals are still copied as they are.
    assert_eq!(files_of(&result, ExportFileKind::Document).len(), 2);

    // The list of events: Word and Excel, with the transcript and the tag, no private note.
    let docx = files_of(&result, ExportFileKind::ChronologyDocx);
    let xlsx = files_of(&result, ExportFileKind::ChronologyXlsx);
    assert_eq!((docx.len(), xlsx.len()), (1, 1));
    assert_eq!(
        docx[0].file_name().and_then(|n| n.to_str()),
        Some("Exhibit A chronology.docx")
    );
    assert_eq!(
        xlsx[0].file_name().and_then(|n| n.to_str()),
        Some("Exhibit A chronology.xlsx")
    );
    for office in [&docx[0], &xlsx[0]] {
        let words = office_text(office);
        assert!(words.contains("blue backpack"), "{}", office.display());
        assert!(words.contains("Missed Exchange"), "{}", office.display());
        assert!(!words.contains("ask Sam whether"), "{}", office.display());
    }
    let chronology = custody["chronology_files"].as_array().expect("listed");
    assert_eq!(chronology.len(), 2);
    assert!(
        chronology
            .iter()
            .all(|c| c["private_notes_included"] == false)
    );

    // SHA256SUMS covers every other file, each with the right fingerprint.
    let sums = fs::read_to_string(dir.join(SUMS_FILE)).expect("sums");
    let listed: BTreeSet<String> = sums
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(sha, name)| {
            let on_disk = sha256_bytes(&fs::read(dir.join(name)).expect("listed file"));
            assert_eq!(sha, on_disk.0, "{name}");
            name.to_string()
        })
        .collect();
    for f in &result.files {
        if f.kind == ExportFileKind::Checksums {
            continue;
        }
        let rel = Path::new(&f.path)
            .strip_prefix(&dir)
            .expect("inside the folder")
            .to_string_lossy()
            .replace('\\', "/");
        assert!(listed.contains(&rel), "{rel} not in SHA256SUMS");
        assert_eq!(
            sha256_bytes(&fs::read(&f.path).expect("file")),
            f.sha256,
            "{rel}"
        );
    }
    assert_eq!(
        result.files.last().map(|f| f.kind),
        Some(ExportFileKind::Checksums)
    );

    // Private notes go in only when she asks.
    let with_notes = export(
        &core,
        &rx,
        ExportSpec {
            chronology_private_notes: true,
            ..spec(&out, "B")
        },
    );
    let docx = files_of(&with_notes, ExportFileKind::ChronologyDocx);
    assert!(office_text(&docx[0]).contains("ask Sam whether"));

    // Tag names stay off the list of events unless she asks for them.
    let no_tags = export(
        &core,
        &rx,
        ExportSpec {
            print_tag_names: false,
            ..spec(&out, "D")
        },
    );
    for office in files_of(&no_tags, ExportFileKind::ChronologyDocx)
        .iter()
        .chain(files_of(&no_tags, ExportFileKind::ChronologyXlsx).iter())
    {
        assert!(
            !office_text(office).contains("Missed Exchange"),
            "{}",
            office.display()
        );
    }

    // Copies with page numbers can be turned off; the lists of events are off unless asked.
    let plain = export(
        &core,
        &rx,
        ExportSpec {
            stamped_copies: false,
            chronology_docx: false,
            chronology_xlsx: false,
            ..spec(&out, "C")
        },
    );
    assert!(files_of(&plain, ExportFileKind::DocumentCopy).is_empty());
    assert!(files_of(&plain, ExportFileKind::ChronologyDocx).is_empty());
    assert!(files_of(&plain, ExportFileKind::ChronologyXlsx).is_empty());
    assert!(
        !Path::new(&plain.out_dir)
            .join("Exhibit C documents")
            .exists()
    );
}

#[test]
fn an_older_window_gets_stamped_copies_and_no_lists_of_events() {
    // The request as a window from before these options sends it.
    let old = serde_json::json!({
        "selection": {
            "chat_guids": [ALEX_CHAT],
            "handle_keys": [],
            "since": null,
            "until": null,
            "tags": [],
            "context": 0
        },
        "document_ids": [],
        "exhibit_label": "A",
        "bates_start": 1,
        "timezone": "America/Chicago",
        "include_image_appendix": false,
        "title": null,
        "out_dir": null
    });
    let spec: ExportSpec = serde_json::from_value(old).expect("old request still reads");
    assert!(
        spec.stamped_copies,
        "copies with page numbers are on by default"
    );
    assert!(!spec.chronology_docx && !spec.chronology_xlsx);
    assert!(!spec.chronology_private_notes);
    assert!(!spec.print_tag_names, "tag names are off unless she asks");
}
