//! `vault.json`: the unencrypted description of a vault. It holds no secrets: only the case
//! name, when it was made, and the KDF salt and parameters needed to rederive the keys.

use std::fs;
use std::io::Write;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::crypto::KdfParams;
use crate::error::{Result, VaultError};

/// File name of the vault description.
pub const VAULT_JSON: &str = "vault.json";
/// File name of the SQLCipher database.
pub const VAULT_DB: &str = "vault.db";
/// Folder holding encrypted attachment blobs.
pub const BLOBS_DIR: &str = "blobs";

/// Format marker written into every `vault.json`.
pub const FORMAT_NAME: &str = "ios-evidence-vault";
/// Current `vault.json` / schema version.
pub const FORMAT_VERSION: u32 = 1;

/// Argon2id settings plus the salt, as stored in `vault.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfConfig {
    /// Always `"argon2id"`.
    pub algorithm: String,
    /// Argon2 version number (19 = 0x13).
    pub version: u32,
    #[serde(flatten)]
    pub params: KdfParams,
    /// Random 16-byte salt, hex.
    pub salt_hex: String,
}

/// The contents of `vault.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultConfig {
    /// Always [`FORMAT_NAME`].
    pub format: String,
    pub format_version: u32,
    /// Random UUID for this case; also stored inside the encrypted database and checked on open.
    pub case_id: String,
    pub case_name: String,
    pub created_at_utc: DateTime<Utc>,
    pub kdf: KdfConfig,
    /// Human-readable description of how `vault.db` is encrypted.
    pub database_cipher: String,
    /// Human-readable description of how blobs are encrypted.
    pub blob_cipher: String,
}

impl VaultConfig {
    /// Reads and checks `vault.json` in `dir`.
    pub fn load(dir: &Path) -> Result<VaultConfig> {
        let path = dir.join(VAULT_JSON);
        let bytes = fs::read(&path)
            .map_err(|e| VaultError::NotAVault(format!("cannot read {}: {e}", path.display())))?;
        let config: VaultConfig = serde_json::from_slice(&bytes)
            .map_err(|e| VaultError::NotAVault(format!("{} is not valid: {e}", path.display())))?;
        if config.format != FORMAT_NAME {
            return Err(VaultError::NotAVault(format!(
                "{} has format {:?}",
                path.display(),
                config.format
            )));
        }
        if config.format_version != FORMAT_VERSION {
            return Err(VaultError::UnsupportedVersion(config.format_version));
        }
        if config.kdf.algorithm != "argon2id" || config.kdf.version != 0x13 {
            return Err(VaultError::InvalidKdfParams(format!(
                "unsupported KDF {} v{}",
                config.kdf.algorithm, config.kdf.version
            )));
        }
        Ok(config)
    }

    /// The decoded salt.
    pub fn salt(&self) -> Result<Vec<u8>> {
        let salt = hex::decode(&self.kdf.salt_hex)
            .map_err(|_| VaultError::InvalidKdfParams("salt is not hex".into()))?;
        if salt.len() < 8 {
            return Err(VaultError::InvalidKdfParams("salt is too short".into()));
        }
        Ok(salt)
    }

    /// Writes `vault.json` through a temp file and a rename.
    pub(crate) fn save(&self, dir: &Path) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(dir, VAULT_JSON, &bytes)
    }
}

/// Writes `bytes` to `dir/name` through a temp file in the same folder, then renames it.
pub(crate) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let suffix = hex::encode(crate::crypto::random_bytes::<8>()?);
    let tmp = dir.join(format!(".tmp-{suffix}-{name}"));
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    Ok(result?)
}
