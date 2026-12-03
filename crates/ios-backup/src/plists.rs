//! Reading the three top-level property lists of a backup folder:
//! `Info.plist` (device details), `Manifest.plist` (encryption, keybag) and
//! `Status.plist` (whether the backup finished).

use std::path::Path;

use chrono::{DateTime, Utc};
use plist::{Dictionary, Value};
use vault_core::model::DeviceInfo;

use crate::error::{BackupError, Result};

pub(crate) fn read_plist_dict(path: &Path) -> Result<Dictionary> {
    let value = Value::from_file(path).map_err(|source| BackupError::Plist {
        path: path.to_path_buf(),
        source,
    })?;
    match value {
        Value::Dictionary(dict) => Ok(dict),
        _ => Err(BackupError::Corrupt(format!(
            "{} is not a dictionary",
            path.display()
        ))),
    }
}

pub(crate) fn string(dict: &Dictionary, key: &str) -> Option<String> {
    match dict.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Integer(i) => Some(i.to_string()),
        _ => None,
    }
}

pub(crate) fn date(dict: &Dictionary, key: &str) -> Option<DateTime<Utc>> {
    let date = dict.get(key)?.as_date()?;
    Some(DateTime::<Utc>::from(std::time::SystemTime::from(date)))
}

/// What Manifest.plist says about encryption.
#[derive(Debug, Clone, Default)]
pub(crate) struct ManifestPlist {
    pub is_encrypted: bool,
    pub keybag: Option<Vec<u8>>,
    pub manifest_key: Option<Vec<u8>>,
    pub date: Option<DateTime<Utc>>,
    /// Device details from the `Lockdown` dictionary, used when Info.plist lacks them.
    pub lockdown: DeviceInfo,
}

pub(crate) fn parse_manifest(dict: &Dictionary) -> ManifestPlist {
    let data = |key: &str| dict.get(key).and_then(Value::as_data).map(<[u8]>::to_vec);
    let lockdown = dict
        .get("Lockdown")
        .and_then(Value::as_dictionary)
        .map(|l| DeviceInfo {
            device_name: string(l, "DeviceName"),
            product_type: string(l, "ProductType"),
            ios_version: string(l, "ProductVersion"),
            build_version: string(l, "BuildVersion"),
            serial_number: string(l, "SerialNumber"),
            udid: string(l, "UniqueDeviceID"),
            phone_number: None,
            last_backup_utc: None,
        })
        .unwrap_or_default();
    ManifestPlist {
        is_encrypted: dict
            .get("IsEncrypted")
            .and_then(Value::as_boolean)
            .unwrap_or(false),
        keybag: data("BackupKeyBag"),
        manifest_key: data("ManifestKey"),
        date: date(dict, "Date"),
        lockdown,
    }
}

/// Device details from Info.plist, with gaps filled from Manifest.plist's `Lockdown`
/// dictionary and the backup date from Status.plist or Manifest.plist.
pub(crate) fn device_info(
    info: Option<&Dictionary>,
    manifest: Option<&ManifestPlist>,
    status: Option<&Dictionary>,
) -> DeviceInfo {
    let get = |key: &str| info.and_then(|d| string(d, key));
    let lock = manifest.map(|m| m.lockdown.clone()).unwrap_or_default();
    DeviceInfo {
        device_name: get("Device Name")
            .or_else(|| get("Display Name"))
            .or(lock.device_name),
        product_type: get("Product Type").or(lock.product_type),
        ios_version: get("Product Version").or(lock.ios_version),
        build_version: get("Build Version").or(lock.build_version),
        serial_number: get("Serial Number").or(lock.serial_number),
        udid: get("Unique Identifier")
            .or_else(|| get("Target Identifier"))
            .or(lock.udid),
        phone_number: get("Phone Number"),
        last_backup_utc: info
            .and_then(|d| date(d, "Last Backup Date"))
            .or_else(|| status.and_then(|s| date(s, "Date")))
            .or_else(|| manifest.and_then(|m| m.date)),
    }
}

/// Status.plist's `SnapshotState` (a finished backup says `finished`).
pub(crate) fn snapshot_state(status: &Dictionary) -> Option<String> {
    string(status, "SnapshotState")
}
