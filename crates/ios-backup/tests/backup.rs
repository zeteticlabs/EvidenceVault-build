//! End-to-end tests over fixtures written by the `testkit` feature. All data is fictional.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ios_backup::testkit::{sample_device, write_backup};
use ios_backup::{Backup, BackupError, FileKind, SecretString, discover, file_id, well_known};
use vault_core::hash::{sha256_bytes, sha256_file};

const PASSWORD: &str = "test-password";

fn files() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let big: Vec<u8> = (0..(2 * 1024 * 1024 + 9))
        .map(|i| (i * 7 % 256) as u8)
        .collect();
    vec![
        (
            "HomeDomain",
            "Library/SMS/sms.db",
            b"SQLite format 3\0 fictional chat with Jordan Sample +1 555 0142".to_vec(),
        ),
        (
            "HomeDomain",
            "Library/AddressBook/AddressBook.sqlitedb",
            b"fictional address book: Alex Example, alex@example.com".to_vec(),
        ),
        (
            "MediaDomain",
            "Library/SMS/Attachments/ab/11/AAAA-1111/IMG_0001.HEIC",
            big,
        ),
        (
            "MediaDomain",
            "Library/SMS/Attachments/cd/22/BBBB-2222/note.txt",
            b"0123456789abcdef".to_vec(),
        ),
        ("HomeDomain", "Library/Notes/empty.txt", Vec::new()),
    ]
}

fn write(dir: &Path, password: Option<&str>) -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let files = files();
    let refs: Vec<(&str, &str, &[u8])> = files
        .iter()
        .map(|(d, p, b)| (*d, *p, b.as_slice()))
        .collect();
    write_backup(dir, password, &sample_device(), &refs).unwrap();
    files
}

/// Every file under `root` with its SHA-256 and size, keyed by relative path.
fn tree_hashes(root: &Path) -> BTreeMap<PathBuf, (String, u64)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, (String, u64)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let (hash, size) = sha256_file(&path).unwrap();
                out.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    (hash.0, size),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn round_trip(password: Option<&str>) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backup");
    let work = tmp.path().join("work");
    let files = write(&dir, password);
    let before = tree_hashes(&dir);

    let backup = Backup::open(&dir, password.map(SecretString::from), &work).unwrap();
    assert_eq!(backup.is_encrypted(), password.is_some());
    assert_eq!(backup.info(), &sample_device());
    assert!(backup.warnings().is_empty(), "{:?}", backup.warnings());
    assert!(backup.manifest_db_path().starts_with(&work));

    let hashes = backup.source_hashes();
    let names: Vec<&str> = hashes.iter().map(|h| h.logical_path.as_str()).collect();
    for want in [
        "Info.plist",
        "Manifest.plist",
        "Status.plist",
        "Manifest.db",
    ] {
        assert!(names.contains(&want), "{names:?}");
        let on_disk = sha256_file(&dir.join(want)).unwrap().0;
        let recorded = hashes.iter().find(|h| h.logical_path == want).unwrap();
        assert_eq!(recorded.sha256, on_disk, "{want}");
    }
    let decrypted = hashes
        .iter()
        .find(|h| h.logical_path == "Manifest.db (decrypted)");
    assert_eq!(decrypted.is_some(), password.is_some());
    if let Some(d) = decrypted {
        assert_eq!(d.sha256, sha256_file(backup.manifest_db_path()).unwrap().0);
    }

    for (i, (domain, rel, bytes)) in files.iter().enumerate() {
        let entry = backup.find(domain, rel).unwrap().expect("entry");
        assert_eq!(entry.file_id, file_id(domain, rel));
        assert_eq!(entry.kind, FileKind::File);
        assert_eq!(entry.size, Some(bytes.len() as u64));
        assert_eq!(entry.has_file_key, password.is_some());
        let dest = work.join("out").join(format!("{i}.bin"));
        let detailed = backup.extract_detailed(&entry, &dest).unwrap();
        assert_eq!(&fs::read(&dest).unwrap(), bytes, "{domain}/{rel}");
        assert_eq!(detailed.plaintext.sha256, sha256_bytes(bytes));
        assert_eq!(detailed.plaintext.size_bytes, bytes.len() as u64);
        assert_eq!(detailed.plaintext.logical_path, format!("{domain}/{rel}"));
        assert_eq!(detailed.note, None, "{domain}/{rel}");
        match &detailed.ciphertext {
            Some(ct) => {
                let stored = dir.join(&entry.file_id[..2]).join(&entry.file_id);
                assert_eq!(ct.sha256, sha256_file(&stored).unwrap().0);
                assert_eq!(ct.size_bytes, (bytes.len() as u64 / 16 + 1) * 16);
            }
            None => assert!(password.is_none()),
        }
        // `extract` gives the same plaintext hash.
        let again = backup.extract(&entry, &work.join("again.bin")).unwrap();
        assert_eq!(again, detailed.plaintext);
    }

    // Listing and folder rows.
    let attachments = backup
        .list(
            well_known::SMS_ATTACHMENTS_DOMAIN,
            well_known::SMS_ATTACHMENTS_PREFIX,
        )
        .unwrap();
    let attachment_files: Vec<_> = attachments
        .iter()
        .filter(|e| e.kind == FileKind::File)
        .map(|e| e.relative_path.as_str())
        .collect();
    assert_eq!(
        attachment_files,
        vec![
            "Library/SMS/Attachments/ab/11/AAAA-1111/IMG_0001.HEIC",
            "Library/SMS/Attachments/cd/22/BBBB-2222/note.txt",
        ]
    );
    assert!(
        attachments
            .iter()
            .any(|e| e.kind == FileKind::Directory
                && e.relative_path == "Library/SMS/Attachments/ab")
    );
    let whole_domain = backup.list("HomeDomain", "").unwrap();
    assert!(whole_domain.iter().any(|e| e.relative_path.is_empty()));
    assert_eq!(
        backup.domains().unwrap(),
        vec!["HomeDomain".to_string(), "MediaDomain".to_string()]
    );
    let folder = backup.find("HomeDomain", "Library/SMS").unwrap().unwrap();
    assert!(matches!(
        backup.extract(&folder, &work.join("folder")),
        Err(BackupError::NotAFile(_))
    ));
    assert!(backup.find("HomeDomain", "Library/none").unwrap().is_none());

    // Device paths as sms.db records them.
    let by_device = backup
        .find_device_path("~/Library/SMS/Attachments/cd/22/BBBB-2222/note.txt")
        .unwrap()
        .unwrap();
    assert_eq!(by_device.domain, "MediaDomain");
    let by_var = backup
        .find_device_path("/var/mobile/Library/SMS/Attachments/cd/22/BBBB-2222/note.txt")
        .unwrap()
        .unwrap();
    assert_eq!(by_var.file_id, by_device.file_id);

    drop(backup);
    assert_eq!(before, tree_hashes(&dir), "backup folder changed");
}

#[test]
fn plain_round_trip() {
    round_trip(None);
}

#[test]
fn encrypted_round_trip() {
    round_trip(Some(PASSWORD));
}

#[test]
fn non_ascii_password() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, Some("pässwörd-ß-東京"));
    let backup = Backup::open(
        &dir,
        Some(SecretString::from("pässwörd-ß-東京")),
        &tmp.path().join("w"),
    )
    .unwrap();
    assert!(
        backup
            .find("HomeDomain", "Library/SMS/sms.db")
            .unwrap()
            .is_some()
    );
}

#[test]
fn wrong_password() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, Some(PASSWORD));
    let before = tree_hashes(&dir);
    let err = Backup::open(
        &dir,
        Some(SecretString::from("not-the-password")),
        &tmp.path().join("w"),
    )
    .unwrap_err();
    assert!(matches!(err, BackupError::WrongPassword), "{err}");
    assert!(!err.to_string().contains("not-the-password"));
    assert_eq!(before, tree_hashes(&dir));
}

#[test]
fn missing_password() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, Some(PASSWORD));
    let err = Backup::open(&dir, None, &tmp.path().join("w")).unwrap_err();
    assert!(matches!(err, BackupError::PasswordRequired), "{err}");
}

#[test]
fn password_for_plain_backup_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, None);
    let backup = Backup::open(
        &dir,
        Some(SecretString::from("anything")),
        &tmp.path().join("w"),
    )
    .unwrap();
    assert!(!backup.is_encrypted());
}

/// Rewrites Manifest.plist's BackupKeyBag with `f(original)`.
fn tamper_keybag(dir: &Path, f: impl Fn(&[u8]) -> Vec<u8>) {
    let path = dir.join("Manifest.plist");
    let mut value = plist::Value::from_file(&path).unwrap();
    let dict = value.as_dictionary_mut().unwrap();
    let bag = dict
        .get("BackupKeyBag")
        .unwrap()
        .as_data()
        .unwrap()
        .to_vec();
    dict.insert("BackupKeyBag".into(), plist::Value::Data(f(&bag)));
    value.to_file_binary(&path).unwrap();
}

#[test]
fn corrupt_keybag_is_an_error_not_a_panic() {
    type Tamper = Box<dyn Fn(&[u8]) -> Vec<u8>>;
    let cases: Vec<(&str, Tamper)> = vec![
        ("cut in half", Box::new(|b| b[..b.len() / 2].to_vec())),
        ("cut mid-record", Box::new(|b| b[..b.len() - 3].to_vec())),
        ("empty", Box::new(|_| Vec::new())),
        ("garbage", Box::new(|_| vec![0xFF; 100])),
        (
            "huge length",
            Box::new(|b| {
                let mut v = b.to_vec();
                v[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
                v
            }),
        ),
        (
            "flipped wrapped key",
            Box::new(|b| {
                let mut v = b.to_vec();
                let at = v.windows(4).rposition(|w| w == b"WPKY").unwrap();
                v[at + 20] ^= 0x55;
                v
            }),
        ),
    ];
    for (name, f) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("b");
        write(&dir, Some(PASSWORD));
        tamper_keybag(&dir, f);
        let res = Backup::open(
            &dir,
            Some(SecretString::from(PASSWORD)),
            &tmp.path().join("w"),
        );
        let err = res.expect_err(name);
        assert!(
            matches!(
                err,
                BackupError::Corrupt(_)
                    | BackupError::WrongPassword
                    | BackupError::UnsupportedBackup(_)
            ),
            "{name}: {err}"
        );
    }
}

#[test]
fn corrupt_manifest_db_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    for password in [None, Some(PASSWORD)] {
        let dir = tmp.path().join(format!("b-{}", password.is_some()));
        write(&dir, password);
        let db = dir.join("Manifest.db");
        let mut bytes = fs::read(&db).unwrap();
        bytes.truncate(100); // not a multiple of 16, and not a database
        fs::write(&db, bytes).unwrap();
        let err = Backup::open(
            &dir,
            password.map(SecretString::from),
            &tmp.path().join("w"),
        )
        .unwrap_err();
        assert!(matches!(err, BackupError::Corrupt(_)), "{err}");
    }
}

#[test]
fn damaged_encrypted_file_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, Some(PASSWORD));
    let id = file_id("HomeDomain", "Library/SMS/sms.db");
    let stored = dir.join(&id[..2]).join(&id);
    let mut bytes = fs::read(&stored).unwrap();
    bytes.pop();
    fs::write(&stored, bytes).unwrap();
    let work = tmp.path().join("w");
    let backup = Backup::open(&dir, Some(SecretString::from(PASSWORD)), &work).unwrap();
    let entry = backup
        .find("HomeDomain", "Library/SMS/sms.db")
        .unwrap()
        .unwrap();
    let dest = work.join("sms.db");
    assert!(matches!(
        backup.extract(&entry, &dest),
        Err(BackupError::Corrupt(_))
    ));
    assert!(!dest.exists(), "partial output left behind");
}

#[test]
fn refuses_to_write_into_the_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, None);
    let before = tree_hashes(&dir);
    assert!(matches!(
        Backup::open(&dir, None, &dir.join("work")),
        Err(BackupError::WouldWriteToSource(_))
    ));
    let work = tmp.path().join("w");
    let backup = Backup::open(&dir, None, &work).unwrap();
    let entry = backup
        .find("HomeDomain", "Library/SMS/sms.db")
        .unwrap()
        .unwrap();
    for dest in [
        dir.join("copy.db"),
        dir.join("new-folder/copy.db"),
        work.join("../b/copy.db"),
    ] {
        assert!(
            matches!(
                backup.extract(&entry, &dest),
                Err(BackupError::WouldWriteToSource(_))
            ),
            "{}",
            dest.display()
        );
    }
    assert_eq!(before, tree_hashes(&dir));
}

#[test]
fn flat_layout_files_are_found() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    let files = write(&dir, None);
    let id = file_id("HomeDomain", "Library/SMS/sms.db");
    fs::rename(dir.join(&id[..2]).join(&id), dir.join(&id)).unwrap();
    let work = tmp.path().join("w");
    let backup = Backup::open(&dir, None, &work).unwrap();
    let entry = backup
        .find("HomeDomain", "Library/SMS/sms.db")
        .unwrap()
        .unwrap();
    let hashed = backup.extract(&entry, &work.join("sms.db")).unwrap();
    assert_eq!(hashed.sha256, sha256_bytes(&files[0].2));
}

#[test]
fn missing_payload_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, None);
    let id = file_id("HomeDomain", "Library/SMS/sms.db");
    fs::remove_file(dir.join(&id[..2]).join(&id)).unwrap();
    let work = tmp.path().join("w");
    let backup = Backup::open(&dir, None, &work).unwrap();
    let entry = backup
        .find("HomeDomain", "Library/SMS/sms.db")
        .unwrap()
        .unwrap();
    assert!(matches!(
        backup.extract(&entry, &work.join("x")),
        Err(BackupError::MissingFile(_))
    ));
}

#[test]
fn old_mbdb_backup_is_unsupported() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("b");
    write(&dir, None);
    fs::rename(dir.join("Manifest.db"), dir.join("Manifest.mbdb")).unwrap();
    assert!(matches!(
        Backup::open(&dir, None, &tmp.path().join("w")),
        Err(BackupError::UnsupportedBackup(_))
    ));
    assert!(matches!(
        Backup::open(&tmp.path().join("nowhere"), None, &tmp.path().join("w")),
        Err(BackupError::Io { .. })
    ));
}

#[test]
fn discover_lists_fixtures() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(&root.join("plain-backup"), None);

    let mut older = sample_device();
    older.device_name = Some("Jordan Sample's iPhone".into());
    older.udid = Some("00008030-00112233445566AA".into());
    older.last_backup_utc = chrono::DateTime::from_timestamp(1_750_000_000, 0);
    let refs: Vec<(&str, &str, &[u8])> = vec![("HomeDomain", "Library/SMS/sms.db", b"x")];
    write_backup(
        &root.join("encrypted-backup"),
        Some(PASSWORD),
        &older,
        &refs,
    )
    .unwrap();

    fs::create_dir(root.join("not-a-backup")).unwrap();
    fs::write(root.join("stray.txt"), b"hello").unwrap();
    let broken = root.join("broken");
    fs::create_dir(&broken).unwrap();
    fs::write(broken.join("Info.plist"), b"not a plist").unwrap();
    let before = tree_hashes(root);

    let found = discover(root).unwrap();
    assert_eq!(found.len(), 3, "{found:#?}");
    assert_eq!(found[0].path, root.join("plain-backup"));
    assert!(!found[0].encrypted);
    assert_eq!(found[0].device, sample_device());
    assert_eq!(found[0].snapshot_state.as_deref(), Some("finished"));
    assert!(found[0].problem.is_none());
    assert_eq!(found[1].path, root.join("encrypted-backup"));
    assert!(found[1].encrypted);
    assert_eq!(found[1].device, older);
    assert_eq!(found[2].path, broken);
    assert!(found[2].problem.is_some());
    assert_eq!(before, tree_hashes(root));
}
