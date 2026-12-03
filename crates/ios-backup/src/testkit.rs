//! Fixture writer for tests (feature `testkit`): builds a backup folder in Apple's format,
//! plain or encrypted exactly as iOS encrypts it, from fictional device details and files.
//!
//! Keys and salts are derived deterministically from the device UDID so fixtures are
//! reproducible. Iteration counts are deliberately low ([`TEST_DPIC`], [`TEST_ITER`]);
//! the reader always uses whatever counts the keybag records.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::time::SystemTime;

use chrono::{DateTime, TimeZone, Utc};
use plist::{Dictionary, Value};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use vault_core::model::DeviceInfo;

use crate::backup::file_id;
use crate::crypto::derive_passcode_key;
use crate::crypto::encrypt::{aes_wrap, encrypt_cbc_padded};
use crate::error::{BackupError, Result, io_ctx};
use crate::keybag::build_keybag;
use crate::mbfile::build_mbfile;

/// PBKDF2-HMAC-SHA256 rounds written into fixture keybags (real backups: 10,000,000).
pub const TEST_DPIC: u32 = 1_000;
/// PBKDF2-HMAC-SHA1 rounds written into fixture keybags (real backups: 10,000).
pub const TEST_ITER: u32 = 100;
/// Protection class used for fixture files.
pub const FILE_PROTECTION_CLASS: u32 = 3;
/// Protection class of the fixture ManifestKey (as on real devices).
pub const MANIFEST_PROTECTION_CLASS: u32 = 4;

/// A fictional device for fixtures.
pub fn sample_device() -> DeviceInfo {
    DeviceInfo {
        device_name: Some("Alex Example's iPhone".into()),
        product_type: Some("iPhone16,2".into()),
        ios_version: Some("18.1".into()),
        build_version: Some("22B83".into()),
        serial_number: Some("EXAMPLE0SERIAL".into()),
        udid: Some("00008130-000A1B2C3D4E5F60".into()),
        phone_number: Some("+1 (555) 010-0123".into()),
        last_backup_utc: Utc.with_ymd_and_hms(2026, 11, 30, 18, 45, 0).single(),
    }
}

/// Writes a complete backup folder at `dir` (created if needed): `Info.plist`,
/// `Status.plist`, `Manifest.plist` (with `BackupKeyBag`, `ManifestKey`, `IsEncrypted`),
/// `Manifest.db` (`Files` table with an NSKeyedArchiver `MBFile` per row, plus folder rows)
/// and each file's payload at `<2-char prefix>/<fileID>`.
///
/// `files` are `(domain, relative path, bytes)`. With `password` the backup is encrypted as
/// iOS does it: per-file keys wrapped with class keys, class keys wrapped with the
/// password-derived key, Manifest.db encrypted with the ManifestKey, AES-256-CBC with a
/// zero IV and PKCS#7 padding throughout.
pub fn write_backup(
    dir: &Path,
    password: Option<&str>,
    device: &DeviceInfo,
    files: &[(&str, &str, &[u8])],
) -> Result<()> {
    fs::create_dir_all(dir).map_err(io_ctx(format!("cannot create {}", dir.display())))?;
    let udid = device.udid.clone().unwrap_or_else(|| "testkit".into());
    let seed = |label: &str| -> [u8; 32] {
        Sha256::digest(format!("ios-backup testkit/{udid}/{label}").as_bytes()).into()
    };
    let backup_time = device.last_backup_utc.unwrap_or_else(|| {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0)
            .single()
            .unwrap_or_default()
    });
    let mtime = backup_time.timestamp() - 86_400;

    // Keys (only used when encrypting).
    let class_keys: Vec<(u32, [u8; 32])> = (1..=11)
        .map(|c| (c, seed(&format!("class key {c}"))))
        .collect();
    let class_key = |class: u32| -> [u8; 32] {
        class_keys
            .iter()
            .find(|(c, _)| *c == class)
            .map(|(_, k)| *k)
            .unwrap_or_default()
    };
    let encrypted = password.is_some();

    // Manifest.db, built in plaintext first.
    let plain_db = dir.join(".testkit-Manifest-plain.db");
    let _ = fs::remove_file(&plain_db);
    {
        let conn = Connection::open(&plain_db)?;
        conn.execute_batch(
            "CREATE TABLE Files (fileID TEXT PRIMARY KEY, domain TEXT, relativePath TEXT, flags INTEGER, file BLOB);
             CREATE INDEX FilesDomainIdx ON Files(domain);
             CREATE INDEX FilesRelativePathIdx ON Files(relativePath);
             CREATE INDEX FilesFlagsIdx ON Files(flags);
             CREATE TABLE Properties (key TEXT PRIMARY KEY, value BLOB);",
        )?;
        let mut folders = BTreeSet::new();
        for (domain, rel, _) in files {
            folders.insert((domain.to_string(), String::new()));
            let mut parent = Path::new(rel).parent();
            while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
                folders.insert((domain.to_string(), p.to_string_lossy().into_owned()));
                parent = p.parent();
            }
        }
        let mut inode = 1000u64;
        for (domain, rel) in &folders {
            inode += 1;
            let blob = build_mbfile(rel, 0, 0o40755, FILE_PROTECTION_CLASS, mtime, inode, None);
            conn.execute(
                "INSERT INTO Files (fileID, domain, relativePath, flags, file) VALUES (?1, ?2, ?3, 2, ?4)",
                params![file_id(domain, rel), domain, rel, blob],
            )?;
        }
        for (domain, rel, data) in files {
            inode += 1;
            let id = file_id(domain, rel);
            let stored_dir = dir.join(&id[..2]);
            fs::create_dir_all(&stored_dir)
                .map_err(io_ctx(format!("cannot create {}", stored_dir.display())))?;
            let key_ns_data = if encrypted {
                let file_key = seed(&format!("file key {id}"));
                let mut ns = FILE_PROTECTION_CLASS.to_le_bytes().to_vec();
                ns.extend_from_slice(&aes_wrap(&class_key(FILE_PROTECTION_CLASS), &file_key));
                fs::write(stored_dir.join(&id), encrypt_cbc_padded(&file_key, data))
                    .map_err(io_ctx("cannot write fixture file"))?;
                Some(ns)
            } else {
                fs::write(stored_dir.join(&id), data)
                    .map_err(io_ctx("cannot write fixture file"))?;
                None
            };
            let blob = build_mbfile(
                rel,
                data.len() as u64,
                0o100644,
                FILE_PROTECTION_CLASS,
                mtime,
                inode,
                key_ns_data,
            );
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO Files (fileID, domain, relativePath, flags, file) VALUES (?1, ?2, ?3, 1, ?4)",
                params![id, domain, rel, blob],
            )?;
            if inserted == 0 {
                return Err(BackupError::Corrupt(format!(
                    "fixture lists {domain}/{rel} twice"
                )));
            }
        }
    }
    let db_bytes = fs::read(&plain_db).map_err(io_ctx("cannot read fixture Manifest.db"))?;
    fs::remove_file(&plain_db).map_err(io_ctx("cannot remove fixture scratch file"))?;

    // Manifest.plist (+ encrypted Manifest.db).
    let mut manifest = Dictionary::new();
    manifest.insert("Version".into(), Value::String("10.0".into()));
    manifest.insert("Date".into(), date_value(backup_time));
    manifest.insert("SystemDomainsVersion".into(), Value::String("24.0".into()));
    manifest.insert("WasPasscodeSet".into(), Value::Boolean(false));
    manifest.insert("IsEncrypted".into(), Value::Boolean(encrypted));
    manifest.insert("Applications".into(), Value::Dictionary(Dictionary::new()));
    let mut lockdown = Dictionary::new();
    let put = |d: &mut Dictionary, key: &str, value: &Option<String>| {
        if let Some(v) = value {
            d.insert(key.into(), Value::String(v.clone()));
        }
    };
    put(&mut lockdown, "DeviceName", &device.device_name);
    put(&mut lockdown, "ProductType", &device.product_type);
    put(&mut lockdown, "ProductVersion", &device.ios_version);
    put(&mut lockdown, "BuildVersion", &device.build_version);
    put(&mut lockdown, "SerialNumber", &device.serial_number);
    put(&mut lockdown, "UniqueDeviceID", &device.udid);
    manifest.insert("Lockdown".into(), Value::Dictionary(lockdown));

    if let Some(password) = password {
        let salt: [u8; 20] = seed("salt")[..20].try_into().unwrap_or_default();
        let dpsl: [u8; 20] = seed("dpsl")[..20].try_into().unwrap_or_default();
        let passcode_key = derive_passcode_key(
            password.as_bytes(),
            Some((&dpsl, TEST_DPIC)),
            &salt,
            TEST_ITER,
        );
        let keybag = build_keybag(
            &salt,
            TEST_ITER,
            &dpsl,
            TEST_DPIC,
            &passcode_key,
            &class_keys,
            &seed,
        );
        let manifest_db_key = seed("manifest key");
        let mut manifest_key = MANIFEST_PROTECTION_CLASS.to_le_bytes().to_vec();
        manifest_key.extend_from_slice(&aes_wrap(
            &class_key(MANIFEST_PROTECTION_CLASS),
            &manifest_db_key,
        ));
        manifest.insert("BackupKeyBag".into(), Value::Data(keybag));
        manifest.insert("ManifestKey".into(), Value::Data(manifest_key));
        fs::write(
            dir.join("Manifest.db"),
            encrypt_cbc_padded(&manifest_db_key, &db_bytes),
        )
        .map_err(io_ctx("cannot write fixture Manifest.db"))?;
    } else {
        fs::write(dir.join("Manifest.db"), &db_bytes)
            .map_err(io_ctx("cannot write fixture Manifest.db"))?;
    }
    write_plist(&dir.join("Manifest.plist"), manifest, true)?;

    // Info.plist (XML, as Finder writes it).
    let mut info = Dictionary::new();
    put(&mut info, "Device Name", &device.device_name);
    put(&mut info, "Display Name", &device.device_name);
    put(&mut info, "Product Type", &device.product_type);
    put(&mut info, "Product Version", &device.ios_version);
    put(&mut info, "Build Version", &device.build_version);
    put(&mut info, "Serial Number", &device.serial_number);
    put(&mut info, "Unique Identifier", &device.udid);
    put(&mut info, "Target Identifier", &device.udid);
    put(&mut info, "Phone Number", &device.phone_number);
    info.insert("Target Type".into(), Value::String("Device".into()));
    if let Some(t) = device.last_backup_utc {
        info.insert("Last Backup Date".into(), date_value(t));
    }
    write_plist(&dir.join("Info.plist"), info, false)?;

    // Status.plist.
    let mut status = Dictionary::new();
    status.insert("IsFullBackup".into(), Value::Boolean(false));
    status.insert("Version".into(), Value::String("3.3".into()));
    status.insert("BackupState".into(), Value::String("new".into()));
    status.insert("SnapshotState".into(), Value::String("finished".into()));
    status.insert("Date".into(), date_value(backup_time));
    status.insert(
        "UUID".into(),
        Value::String(hex::encode_upper(&seed("status uuid")[..16])),
    );
    write_plist(&dir.join("Status.plist"), status, true)?;
    Ok(())
}

fn date_value(t: DateTime<Utc>) -> Value {
    Value::Date(plist::Date::from(SystemTime::from(t)))
}

fn write_plist(path: &Path, dict: Dictionary, binary: bool) -> Result<()> {
    let value = Value::Dictionary(dict);
    let res = if binary {
        value.to_file_binary(path)
    } else {
        value.to_file_xml(path)
    };
    res.map_err(|source| BackupError::Plist {
        path: path.to_path_buf(),
        source,
    })
}
