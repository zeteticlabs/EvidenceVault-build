//! Errors returned by the case vault.
//!
//! Messages never contain a passphrase, a derived key, or SQL that carries a key.

use std::io;
use std::path::PathBuf;

use crate::model::Sha256Hex;

/// Everything that can go wrong while creating, opening or using a vault.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// The passphrase does not unlock this vault.
    #[error("wrong passphrase for this case vault")]
    WrongPassphrase,

    /// `Vault::create` was pointed at a folder that already has files in it.
    #[error("folder is not empty, refusing to create a vault there: {0}")]
    FolderNotEmpty(PathBuf),

    /// The folder is not a case vault (missing or unreadable `vault.json` / `vault.db`).
    #[error("not a case vault: {0}")]
    NotAVault(String),

    /// `vault.json` names a format version this build does not understand.
    #[error("unsupported vault format version {0}")]
    UnsupportedVersion(u32),

    /// The KDF parameters are out of range.
    #[error("invalid key-derivation parameters: {0}")]
    InvalidKdfParams(String),

    /// A content hash is not 64 lowercase hex characters.
    #[error("not a SHA-256 hex digest: {0:?}")]
    InvalidHash(String),

    /// Bytes did not hash to the digest they were supposed to have.
    #[error("SHA-256 mismatch: expected {expected}, got {actual}")]
    HashMismatch {
        expected: Sha256Hex,
        actual: Sha256Hex,
    },

    /// A blob is not stored in the vault.
    #[error("blob not in the vault: {0}")]
    BlobMissing(Sha256Hex),

    /// A blob file failed authentication (altered, truncated or not ours).
    #[error("blob failed authentication (altered or damaged): {0}")]
    BlobTampered(Sha256Hex),

    /// A message, attachment or record the call refers to is not in the vault.
    #[error("not found in the vault: {0}")]
    NotFound(String),

    /// An argument is not acceptable (empty tag, empty note, ...).
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// An extraction record with this id is already stored with different content.
    #[error("extraction record {0} is already in the vault with different content")]
    RecordConflict(String),

    /// The vault's stored data is inconsistent (bad timestamp, bad JSON, mismatched ids).
    #[error("vault data is damaged: {0}")]
    Corrupt(String),

    /// A cryptographic primitive failed (should not happen with valid inputs).
    #[error("cryptographic failure: {0}")]
    Crypto(&'static str),

    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Result type used throughout the vault.
pub type Result<T> = std::result::Result<T, VaultError>;
