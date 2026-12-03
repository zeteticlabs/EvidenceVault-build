//! End-to-end tests: the real `evault` binary against fictional plain and encrypted iPhone
//! backups (and a loose Messages database) built with the crates' testkits.
//!
//! All data is fictional: "Alex Example" (+15550100), "Jordan Sample", example.com emails.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use ingest_imessage::testkit::{
    Scenario, attachments, chats, guids, write_address_book, write_attachment_files, write_sms_db,
};
use vault_core::hash::{sha256_bytes, sha256_file};

const PASSPHRASE: &str = "fictional test passphrase for Alex Example";
const BACKUP_PASSWORD: &str = "fictional-backup-password";
const TZ: &str = "America/Los_Angeles";

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

// ------------------------------------------------------------------------ helpers

/// Runs the binary with no secrets in its environment except the ones given, and no
/// terminal on stdin (so it can never sit waiting at a prompt).
fn evault(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_evault"));
    cmd.args(args)
        .env_remove("EVAULT_PASSPHRASE")
        .env_remove("EVAULT_BACKUP_PASSWORD")
        .stdin(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.output().expect("the evault binary runs")
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Asserts success and returns stdout and stderr.
fn ok(out: Output) -> (String, String) {
    let (stdout, stderr) = text(&out);
    assert!(
        out.status.success(),
        "evault failed\n--- stdout\n{stdout}\n--- stderr\n{stderr}"
    );
    (stdout, stderr)
}

/// Asserts failure and returns stdout and stderr.
fn fails(out: Output) -> (String, String) {
    let (stdout, stderr) = text(&out);
    assert!(
        !out.status.success(),
        "evault should have failed\n--- stdout\n{stdout}\n--- stderr\n{stderr}"
    );
    (stdout, stderr)
}

fn no_secrets(outputs: &[&str]) {
    for o in outputs {
        assert!(!o.contains(PASSPHRASE), "the vault passphrase was printed");
        assert!(
            !o.contains(BACKUP_PASSWORD),
            "the backup password was printed"
        );
    }
}

fn s(p: &Path) -> &str {
    p.to_str().expect("test paths are UTF-8")
}

/// Every file under `root`: relative path -> (sha256, size, modified time).
fn tree(root: &Path) -> BTreeMap<PathBuf, (String, u64, Option<SystemTime>)> {
    fn walk(
        root: &Path,
        dir: &Path,
        out: &mut BTreeMap<PathBuf, (String, u64, Option<SystemTime>)>,
    ) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let (hash, size) = sha256_file(&path).unwrap();
                let modified = fs::metadata(&path).unwrap().modified().ok();
                out.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    (hash.0, size, modified),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn is_empty_dir(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|mut d| d.next().is_none())
        .unwrap_or(true)
}

/// The fictional source files every fixture is made from.
struct Sources {
    sms: Vec<u8>,
    address_book: Vec<u8>,
    png: Vec<u8>,
    /// MediaDomain relative path of the PNG.
    png_relative: String,
}

fn sources(scratch: &Path) -> Sources {
    fs::create_dir_all(scratch).unwrap();
    write_sms_db(&scratch.join("sms.db"), Scenario::Standard).unwrap();
    write_address_book(&scratch.join("AddressBook.sqlitedb")).unwrap();
    let files = write_attachment_files(&scratch.join("home")).unwrap();
    Sources {
        sms: fs::read(scratch.join("sms.db")).unwrap(),
        address_book: fs::read(scratch.join("AddressBook.sqlitedb")).unwrap(),
        png: fs::read(files.png).unwrap(),
        png_relative: attachments::PNG_PATH.trim_start_matches("~/").to_string(),
    }
}

/// Writes a backup with the Messages database, the contacts database and one attachment.
fn write_fixture_backup(dir: &Path, password: Option<&str>, src: &Sources) {
    ios_backup::testkit::write_backup(
        dir,
        password,
        &ios_backup::testkit::sample_device(),
        &[
            ("HomeDomain", "Library/SMS/sms.db", &src.sms),
            (
                "HomeDomain",
                "Library/AddressBook/AddressBook.sqlitedb",
                &src.address_book,
            ),
            ("MediaDomain", &src.png_relative, &src.png),
        ],
    )
    .unwrap();
}

// -------------------------------------------------------------------- full flows

#[test]
fn plain_backup_end_to_end() -> TestResult {
    end_to_end(None)
}

#[test]
fn encrypted_backup_end_to_end() -> TestResult {
    end_to_end(Some(BACKUP_PASSWORD))
}

fn end_to_end(password: Option<&str>) -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let src = sources(&root.join("scratch"));
    let backups_root = root.join("Backup");
    let backup = backups_root.join("00008130-000A1B2C3D4E5F60");
    write_fixture_backup(&backup, password, &src);
    let before = tree(&backup);

    let vault = root.join("case.evault");
    let work = root.join("work");
    let out = root.join("exhibits");
    let vault_env = [("EVAULT_PASSPHRASE", PASSPHRASE)];
    let mut both_env = vec![("EVAULT_PASSPHRASE", PASSPHRASE)];
    if let Some(pw) = password {
        both_env.push(("EVAULT_BACKUP_PASSWORD", pw));
    }
    let mut printed: Vec<String> = Vec::new();

    // 1. The backup is listed.
    let (stdout, stderr) = ok(evault(
        &["backups", "--root", s(&backups_root), "--tz", TZ],
        &[],
    ));
    assert!(stdout.contains("Alex Example's iPhone"), "{stdout}");
    assert!(stdout.contains("iPhone16,2") && stdout.contains("iOS 18.1"));
    assert!(
        stdout.contains("backed up 2026-11-30 10:45 PST"),
        "{stdout}"
    );
    let encrypted_line = if password.is_some() {
        "encrypted: yes"
    } else {
        "encrypted: no"
    };
    assert!(stdout.contains(encrypted_line), "{stdout}");
    printed.extend([stdout, stderr]);

    // 2. A vault is created (cheap test KDF; the passphrase comes from the environment).
    let (stdout, stderr) = ok(evault(
        &[
            "vault",
            "create",
            s(&vault),
            "--case",
            "In re Example",
            "--insecure-fast-kdf-for-tests",
        ],
        &vault_env,
    ));
    assert!(stdout.contains("Created case vault \"In re Example\""));
    printed.extend([stdout, stderr]);

    // 3. Threads, most messages first.
    if password.is_some() {
        let (_, stderr) = fails(evault(
            &["threads", "--backup", s(&backup), "--work-dir", s(&work)],
            &[],
        ));
        assert!(stderr.contains("EVAULT_BACKUP_PASSWORD"), "{stderr}");
        let (_, stderr) = fails(evault(
            &["threads", "--backup", s(&backup), "--work-dir", s(&work)],
            &[("EVAULT_BACKUP_PASSWORD", "not the password")],
        ));
        assert!(stderr.contains("not correct"), "{stderr}");
        assert!(
            is_empty_dir(&work),
            "work folder left behind after a failure"
        );
    }
    let (stdout, stderr) = ok(evault(
        &[
            "threads",
            "--backup",
            s(&backup),
            "--work-dir",
            s(&work),
            "--tz",
            TZ,
        ],
        &both_env,
    ));
    let alex = stdout.find("1. Alex Example (9 messages)").expect(&stdout);
    let group = stdout
        .find("2. Family Logistics (4 messages, group)")
        .expect(&stdout);
    assert!(alex < group);
    assert!(stdout.contains(chats::ALEX) && stdout.contains(chats::CLINIC));
    assert!(is_empty_dir(&work), "threads left its work folder behind");
    printed.extend([stdout, stderr]);

    // 4. Import only conversations with Alex Example.
    let (stdout, stderr) = ok(evault(
        &[
            "import",
            "--vault",
            s(&vault),
            "--backup",
            s(&backup),
            "--contact",
            "+1 555-0100",
            "--since",
            "2024-03-01",
            "--work-dir",
            s(&work),
            "--tz",
            TZ,
        ],
        &both_env,
    ));
    assert_eq!(stderr.matches("not legal advice").count(), 1, "{stderr}");
    assert!(stderr.contains("Temporary decrypted files deleted."));
    let messages_added: usize = stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("messages:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|n| n.parse().ok())
        .expect(&stdout);
    assert!(messages_added >= 13, "{stdout}");
    assert!(stdout.contains("attachments: 3 new"), "{stdout}");
    assert!(stdout.contains("2 missing from the source"), "{stdout}");
    assert!(is_empty_dir(&work), "import left decrypted files behind");
    printed.extend([stdout, stderr]);

    // 5. Search.
    let (stdout, stderr) = ok(evault(
        &["search", "--vault", s(&vault), "soccer bag", "--tz", TZ],
        &vault_env,
    ));
    assert!(stdout.contains("Bring the soccer bag too."), "{stdout}");
    assert!(stdout.contains("1 message(s)."), "{stdout}");
    let guid = stdout
        .lines()
        .find_map(|l| l.trim().strip_prefix("message "))
        .and_then(|rest| rest.split_whitespace().next())
        .expect(&stdout)
        .to_string();
    printed.extend([stdout, stderr]);
    let (stdout, _) = ok(evault(
        &[
            "search",
            "--vault",
            s(&vault),
            "appointment",
            "--contact",
            "Alex Example",
        ],
        &vault_env,
    ));
    assert!(
        stdout.contains("No messages match."),
        "the clinic chat was not imported"
    );
    let (_, stderr) = fails(evault(
        &[
            "search",
            "--vault",
            s(&vault),
            "x",
            "--contact",
            "+15550199",
        ],
        &vault_env,
    ));
    assert!(stderr.contains("no one in this vault matches"), "{stderr}");

    // 6. Tag the message (overlay only).
    let (stdout, _) = ok(evault(
        &["tag", "--vault", s(&vault), &guid, "Missed Exchange"],
        &vault_env,
    ));
    assert!(stdout.contains("Tagged message"), "{stdout}");
    let (stdout, _) = ok(evault(&["vault", "tags", s(&vault)], &vault_env));
    assert!(
        stdout.contains("Missed Exchange  (built-in, 1 message(s))"),
        "{stdout}"
    );

    // 7. Export Exhibit A.
    let (stdout, stderr) = ok(evault(
        &[
            "export",
            "--vault",
            s(&vault),
            "--contact",
            "+15550100",
            "--exhibit",
            "A",
            "--tz",
            TZ,
            "--appendix",
            "--out",
            s(&out),
        ],
        &vault_env,
    ));
    assert_eq!(stderr.matches("not legal advice").count(), 1, "{stderr}");
    printed.extend([stdout.clone(), stderr]);
    check_exhibit(&out, &stdout, messages_added, &src, password.is_some())?;

    // Exhibits are never overwritten.
    let (_, stderr) = fails(evault(
        &[
            "export",
            "--vault",
            s(&vault),
            "--contact",
            "+15550100",
            "--exhibit",
            "A",
            "--out",
            s(&out),
        ],
        &vault_env,
    ));
    assert!(stderr.contains("never overwritten"), "{stderr}");

    // 8. Verify passes.
    let (stdout, _) = ok(evault(&["verify", "--vault", s(&vault)], &vault_env));
    assert!(stdout.contains("Result: OK"), "{stdout}");

    // A wrong passphrase is refused without echoing it.
    let (stdout, stderr) = fails(evault(
        &["verify", "--vault", s(&vault)],
        &[("EVAULT_PASSPHRASE", "a wrong fictional guess")],
    ));
    assert!(stderr.contains("wrong passphrase"), "{stderr}");
    assert!(
        !stdout.contains("a wrong fictional guess") && !stderr.contains("a wrong fictional guess")
    );

    // 9. The source backup is byte-for-byte unchanged, and nothing secret was printed.
    assert_eq!(before, tree(&backup), "the source backup changed");
    let refs: Vec<&str> = printed.iter().map(String::as_str).collect();
    no_secrets(&refs);

    // 10. A tampered stored file makes verify (and export) fail.
    let blob = fs::read_dir(vault.join("blobs"))?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e == "bin"))
        .expect("the vault holds encrypted blobs");
    let mut bytes = fs::read(&blob)?;
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    fs::write(&blob, bytes)?;
    let out_verify = evault(&["verify", "--vault", s(&vault)], &vault_env);
    assert_eq!(out_verify.status.code(), Some(1));
    let (stdout, _) = text(&out_verify);
    assert!(stdout.contains("ALTERED OR DAMAGED") && stdout.contains("Result: FAILED"));
    let (_, stderr) = fails(evault(
        &[
            "export",
            "--vault",
            s(&vault),
            "--contact",
            "+15550100",
            "--exhibit",
            "B",
            "--out",
            s(&root.join("exhibits-after-tamper")),
        ],
        &vault_env,
    ));
    assert!(stderr.contains("failed verification"), "{stderr}");
    assert!(!root.join("exhibits-after-tamper").exists());
    Ok(())
}

/// Checks the four exhibit files against each other and against the files on disk.
fn check_exhibit(
    out: &Path,
    stdout: &str,
    messages_added: usize,
    src: &Sources,
    encrypted: bool,
) -> TestResult {
    let pdf_path = out.join("Exhibit-A.pdf");
    let pdf = fs::read(&pdf_path)?;
    assert!(pdf.starts_with(b"%PDF-"));
    let custody: serde_json::Value =
        serde_json::from_slice(&fs::read(out.join("chain-of-custody.json"))?)?;

    // PDF hash, size and Bates range.
    let pages = lopdf::Document::load_mem(&pdf)?.get_pages().len();
    assert!(pages >= 2);
    assert_eq!(custody["pdf"]["sha256"], sha256_bytes(&pdf).0);
    assert_eq!(custody["pdf"]["size_bytes"], pdf.len());
    assert_eq!(custody["pdf"]["page_count"], pages);
    assert_eq!(custody["pdf"]["bates_first"], "EX-A-0001");
    let last = format!("EX-A-{pages:04}");
    assert_eq!(custody["pdf"]["bates_last"], last.as_str());
    assert!(
        stdout.contains(&format!("Bates EX-A-0001 to {last}")),
        "{stdout}"
    );
    assert_eq!(custody["pdf_file_name"], "Exhibit-A.pdf");
    assert_eq!(custody["vault"]["verified_before_export"], true);
    assert_eq!(custody["export"]["timezone"], TZ);

    // Source hashes in the custody record are the hashes of what was put in the backup.
    let record = &custody["extraction_records"][0];
    let files = record["source_files"].as_array().expect("source files");
    let find = |logical: &str| {
        files
            .iter()
            .find(|f| f["logical_path"] == logical)
            .unwrap_or_else(|| panic!("{logical} not in {files:?}"))
    };
    assert_eq!(
        find("HomeDomain/Library/SMS/sms.db")["sha256"],
        sha256_bytes(&src.sms).0
    );
    assert_eq!(
        find("HomeDomain/Library/AddressBook/AddressBook.sqlitedb")["sha256"],
        sha256_bytes(&src.address_book).0
    );
    assert!(files.iter().any(|f| f["logical_path"] == "Manifest.db"));
    assert_eq!(
        files.iter().any(|f| f["logical_path"]
            .as_str()
            .is_some_and(|p| p.starts_with("HomeDomain/Library/SMS/sms.db (encrypted"))),
        encrypted
    );
    assert_eq!(record["device"]["device_name"], "Alex Example's iPhone");
    assert_eq!(record["tool_name"], "iOS Evidence Vault (evault CLI)");
    assert!(record["host"].as_str().is_some_and(|h| !h.is_empty()));
    let selection = record["selection"].as_str().expect("selection");
    assert!(selection.contains("\"+1 555-0100\"") && selection.contains("2024-03-01 00:00 PST"));

    // The PNG attachment's hash matches the bytes put in the backup.
    let attachments = custody["attachments"].as_array().expect("attachments");
    let png = attachments
        .iter()
        .find(|a| a["guid"] == attachments::PNG_GUID)
        .expect("PNG listed");
    assert_eq!(png["sha256"], sha256_bytes(&src.png).0);
    assert_eq!(png["image_shown_in_pdf"], true);

    // The custody record says what this exhibit was cut to, apart from the import's selection.
    let exported = custody["export"]["selection"]
        .as_str()
        .expect("export selection");
    assert!(
        exported.contains("Alex Example (+15550100)") && exported.contains("all dates"),
        "{exported}"
    );
    // The owner's number from the backup is on the owner's messages.
    assert_eq!(custody["export"]["owner_handle"], "+1 (555) 010-0123");
    let owner_line = custody["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .find_map(|m| {
            m["sender"]
                .as_str()
                .filter(|s| s.starts_with("Device owner"))
        })
        .expect("an owner message");
    assert_eq!(owner_line, "Device owner (+1 (555) 010-0123)");

    // CSV: one row per message, all in Alex's chats, each with a Bates page.
    let csv_bytes = fs::read(out.join("messages.csv"))?;
    assert_eq!(
        custody["companion_files"][0]["sha256"],
        sha256_bytes(&csv_bytes).0
    );
    let mut reader = csv::Reader::from_reader(csv_bytes.as_slice());
    let header = reader.headers()?.clone();
    assert_eq!(
        header.iter().collect::<Vec<_>>(),
        export_engine_header().to_vec()
    );
    let chat_col = header.iter().position(|h| h == "chat_guid").unwrap();
    let bates_col = header.iter().position(|h| h == "bates_page").unwrap();
    let rows: Vec<csv::StringRecord> = reader.records().collect::<Result<_, _>>()?;
    assert_eq!(rows.len(), messages_added);
    assert_eq!(
        custody["messages"].as_array().map(Vec::len),
        Some(messages_added)
    );
    let handle_col = header.iter().position(|h| h == "raw_handle").unwrap();
    let direction_col = header.iter().position(|h| h == "direction").unwrap();
    for row in &rows {
        assert_ne!(&row[chat_col], chats::CLINIC);
        assert!(row[bates_col].starts_with("EX-A-"));
        if &row[direction_col] == "sent" {
            assert_eq!(&row[handle_col], "'+1 (555) 010-0123");
        }
    }

    // SHA256SUMS lists the three files with the hashes they have on disk.
    let sums = fs::read_to_string(out.join("SHA256SUMS"))?;
    let lines: Vec<&str> = sums.lines().collect();
    assert_eq!(lines.len(), 3, "{sums}");
    for line in lines {
        let (hash, name) = line.split_once("  ").expect("two-space separator");
        assert_eq!(sha256_file(&out.join(name))?.0.0, hash, "{name}");
    }
    assert!(sums.contains("  Exhibit-A.pdf\n") && sums.contains("  messages.csv\n"));
    Ok(())
}

/// The CSV header the export engine promises (kept here so a change is noticed).
fn export_engine_header() -> [&'static str; 15] {
    [
        "bates_page",
        "local_time",
        "utc_time",
        "sender_name",
        "raw_handle",
        "direction",
        "service",
        "text",
        "edited",
        "unsent",
        "attachments",
        "chat_guid",
        "message_ref",
        "message_guid",
        "source_rowid",
    ]
}

// ---------------------------------------------------------------- Mac chat.db path

#[test]
fn chat_db_import_reads_a_snapshot_and_leaves_the_source_alone() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    // A home-like tree: home/Library/SMS/sms.db with Attachments beside it.
    let home = root.join("home");
    write_attachment_files(&home)?;
    let db = home.join("Library/SMS/sms.db");
    write_sms_db(&db, Scenario::Standard)?;
    let contacts = root.join("contacts");
    fs::create_dir_all(&contacts)?;
    write_address_book(&contacts.join("AddressBook.sqlitedb"))?;
    let before_home = tree(&home);
    let before_contacts = tree(&contacts);

    let vault = root.join("case.evault");
    let work = root.join("work");
    let env = [("EVAULT_PASSPHRASE", PASSPHRASE)];
    ok(evault(
        &[
            "vault",
            "create",
            s(&vault),
            "--case",
            "In re Example",
            "--insecure-fast-kdf-for-tests",
        ],
        &env,
    ));

    let (stdout, _) = ok(evault(
        &[
            "threads",
            "--chat-db",
            s(&db),
            "--address-book",
            s(&contacts.join("AddressBook.sqlitedb")),
        ],
        &[],
    ));
    assert!(stdout.contains("1. Alex Example (9 messages)"), "{stdout}");

    let (stdout, _) = ok(evault(
        &[
            "import",
            "--vault",
            s(&vault),
            "--chat-db",
            s(&db),
            "--address-book",
            s(&contacts.join("AddressBook.sqlitedb")),
            "--chat",
            chats::ALEX,
            "--work-dir",
            s(&work),
        ],
        &env,
    ));
    assert!(stdout.contains("messages:    9 new") || stdout.contains("messages:    10 new"));
    assert!(stdout.contains("attachments: 3 new"), "{stdout}");
    assert!(is_empty_dir(&work));

    // Importing the same chat again adds nothing.
    let (stdout, _) = ok(evault(
        &[
            "import",
            "--vault",
            s(&vault),
            "--chat-db",
            s(&db),
            "--chat",
            chats::ALEX,
            "--work-dir",
            s(&work),
        ],
        &env,
    ));
    assert!(stdout.contains("messages:    0 new"), "{stdout}");

    // A work folder inside the source folder is refused.
    let (_, stderr) = fails(evault(
        &[
            "import",
            "--vault",
            s(&vault),
            "--chat-db",
            s(&db),
            "--chat",
            chats::ALEX,
            "--work-dir",
            s(&home.join("Library/SMS/tmp")),
        ],
        &env,
    ));
    assert!(stderr.contains("inside the source"), "{stderr}");

    // An unknown chat stops the import before anything is stored.
    let (_, stderr) = fails(evault(
        &[
            "import",
            "--vault",
            s(&vault),
            "--chat-db",
            s(&db),
            "--chat",
            "iMessage;-;+15550177",
        ],
        &env,
    ));
    assert!(stderr.contains("no chat with GUID"), "{stderr}");

    assert_eq!(before_home, tree(&home), "the Messages folder changed");
    assert_eq!(
        before_contacts,
        tree(&contacts),
        "the contacts folder changed"
    );
    let (stdout, _) = ok(evault(&["verify", "--vault", s(&vault)], &env));
    assert!(stdout.contains("Result: OK"));
    Ok(())
}

// ------------------------------------------------------------------ small refusals

#[test]
fn secrets_are_never_prompted_for_without_a_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let vault = tmp.path().join("v");
    let (_, stderr) = fails(evault(
        &["vault", "create", s(&vault), "--case", "In re Example"],
        &[],
    ));
    assert!(stderr.contains("EVAULT_PASSPHRASE"), "{stderr}");
    assert!(!vault.exists(), "nothing is created without a passphrase");

    let (_, stderr) = fails(evault(
        &[
            "export",
            "--vault",
            s(&vault),
            "--exhibit",
            "../A",
            "--chat",
            "x",
            "--out",
            "o",
        ],
        &[],
    ));
    assert!(stderr.contains("exhibit label"), "{stderr}");
}

// ------------------------------------------------------------ WAL with a wrong Size

/// Sets the `Size` recorded in a plain backup's Manifest.db for one file, leaving its
/// stored bytes alone (live databases often disagree with their recorded size).
fn set_manifest_size(backup: &Path, relative: &str, size: i64) -> TestResult {
    let conn = rusqlite::Connection::open(backup.join("Manifest.db"))?;
    let blob: Vec<u8> = conn.query_row(
        "SELECT file FROM Files WHERE relativePath = ?1",
        [relative],
        |r| r.get(0),
    )?;
    let mut archive = plist::Value::from_reader(std::io::Cursor::new(blob))?;
    let objects = archive
        .as_dictionary_mut()
        .and_then(|d| d.get_mut("$objects"))
        .and_then(plist::Value::as_array_mut)
        .expect("an NSKeyedArchiver plist");
    let mut changed = false;
    for object in objects {
        if let Some(dict) = object.as_dictionary_mut()
            && dict.contains_key("Size")
        {
            dict.insert("Size".into(), plist::Value::Integer(size.into()));
            changed = true;
        }
    }
    assert!(changed, "no Size key in the MBFile");
    let mut bytes = Vec::new();
    archive.to_writer_binary(&mut bytes)?;
    conn.execute(
        "UPDATE Files SET file = ?1 WHERE relativePath = ?2",
        rusqlite::params![bytes, relative],
    )?;
    Ok(())
}

#[test]
fn wal_is_imported_even_when_the_manifest_says_it_is_empty() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let scratch = root.join("scratch");
    let src = sources(&scratch);

    // An sms.db whose newest change lives only in its write-ahead log.
    let live = scratch.join("live");
    fs::create_dir_all(&live)?;
    let db = live.join("sms.db");
    fs::write(&db, &src.sms)?;
    let conn = rusqlite::Connection::open(&db)?;
    conn.execute_batch("PRAGMA wal_autocheckpoint = 0;")?;
    conn.execute(
        "UPDATE message SET text = 'WALONLYWORD ' || text WHERE guid = ?1",
        [guids::ALEX_ASKS],
    )?;
    let main_bytes = fs::read(&db)?;
    let wal_bytes = fs::read(live.join("sms.db-wal"))?;
    drop(conn);
    assert!(!wal_bytes.is_empty());

    let backup = root.join("Backup").join("00008130-000A1B2C3D4E5F60");
    ios_backup::testkit::write_backup(
        &backup,
        None,
        &ios_backup::testkit::sample_device(),
        &[
            ("HomeDomain", "Library/SMS/sms.db", &main_bytes),
            ("HomeDomain", "Library/SMS/sms.db-wal", &wal_bytes),
            (
                "HomeDomain",
                "Library/AddressBook/AddressBook.sqlitedb",
                &src.address_book,
            ),
        ],
    )?;
    set_manifest_size(&backup, "Library/SMS/sms.db-wal", 0)?;

    let vault = root.join("case.evault");
    let env = [("EVAULT_PASSPHRASE", PASSPHRASE)];
    ok(evault(
        &[
            "vault",
            "create",
            s(&vault),
            "--case",
            "In re Example",
            "--insecure-fast-kdf-for-tests",
        ],
        &env,
    ));
    ok(evault(
        &[
            "import",
            "--vault",
            s(&vault),
            "--backup",
            s(&backup),
            "--contact",
            "+1 555-0100",
            "--work-dir",
            s(&root.join("work")),
            "--tz",
            TZ,
        ],
        &env,
    ));
    let (stdout, _) = ok(evault(
        &["search", "--vault", s(&vault), "WALONLYWORD"],
        &env,
    ));
    assert!(stdout.contains("WALONLYWORD"), "{stdout}");

    // The WAL's hash is in the custody record, with a note about the size disagreement.
    let (stdout, _) = ok(evault(&["vault", "info", s(&vault)], &env));
    let wal_line = format!(
        "sha256 {}  HomeDomain/Library/SMS/sms.db-wal",
        sha256_bytes(&wal_bytes)
    );
    assert!(stdout.contains(&wal_line), "{stdout}");
    assert!(
        stdout.contains("sms.db-wal: copied") && stdout.contains("records 0 bytes"),
        "{stdout}"
    );
    Ok(())
}
