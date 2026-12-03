//! The one error type every command rejects with: `{ code, message }`, where `message` is a
//! plain-language sentence for a stressed, non-technical reader. Messages never carry a
//! passphrase, a backup password or key material.

use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};
use vault_core::VaultError;

/// What kind of problem a command hit (`desktop::ErrorCode` in `ipc-types.ts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCode {
    /// The case passphrase is not right.
    WrongPassphrase,
    /// The backup password is not right.
    WrongPassword,
    /// The backup is encrypted and no password was given.
    PasswordRequired,
    /// The command needs an unlocked case.
    NoCaseOpen,
    /// A case, source, message, document or job is not there.
    NotFound,
    /// Something with that name is already there.
    AlreadyExists,
    /// macOS needs Full Disk Access before Messages or backups can be read.
    NeedsFullDiskAccess,
    /// A format this build does not read.
    Unsupported,
    /// Another job of the same kind is still running.
    Busy,
    /// The person stopped the job.
    Cancelled,
    /// An argument was not acceptable.
    InvalidInput,
    /// Reading or writing a file failed.
    Io,
    /// Anything else.
    Internal,
    /// A recording is longer than 3 hours (or over 1 GiB), so it is not listened to.
    TooLong,
    /// The files that tell voices apart are not on this computer.
    SpeakersMissing,
    /// The speech files are not on this computer.
    ModelMissing,
    /// A file is not audio this app can read.
    UnsupportedAudio,
    /// A recording could not be decoded (damaged).
    Decode,
    /// The case is locked.
    Locked,
}

/// A command failure: a code for the UI's logic and a sentence for the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    /// What kind of problem it is.
    pub code: ErrorCode,
    /// What happened, in plain words.
    pub message: String,
}

/// Result type of every command.
pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    /// An error with this code and message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        ApiError {
            code,
            message: message.into(),
        }
    }

    /// `InvalidInput` with this message.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message)
    }

    /// `NotFound` with this message.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    /// `Internal` with this message.
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    /// `NoCaseOpen`, worded for the person.
    pub fn no_case() -> Self {
        Self::new(
            ErrorCode::NoCaseOpen,
            "No case is open. Open or start a case first.",
        )
    }

    /// `Cancelled` with this message.
    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Cancelled, message)
    }

    /// An I/O failure while doing `what` (e.g. "save the exhibit").
    pub fn io(what: &str, err: &io::Error) -> Self {
        if err.kind() == io::ErrorKind::PermissionDenied {
            return Self::new(
                ErrorCode::Io,
                format!(
                    "This computer did not allow Evidence Vault to {what}. Check that the folder \
                     is yours and not locked, then try again."
                ),
            );
        }
        Self::new(
            ErrorCode::Io,
            format!("Could not {what}: {}.", trim_period(&err.to_string())),
        )
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

/// Turns a lower-case fragment ("the passphrase is empty") into a sentence.
pub fn sentence(text: &str) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let mut out = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
        None => return String::new(),
    };
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

fn trim_period(text: &str) -> &str {
    text.trim().trim_end_matches('.')
}

impl From<VaultError> for ApiError {
    fn from(err: VaultError) -> Self {
        match err {
            VaultError::WrongPassphrase => ApiError::new(
                ErrorCode::WrongPassphrase,
                "That passphrase doesn't open this case. Check for caps lock and try again.",
            ),
            VaultError::FolderNotEmpty(_) => ApiError::new(
                ErrorCode::AlreadyExists,
                "That folder already has files in it. Choose another name or folder for the case.",
            ),
            VaultError::NotAVault(_) => ApiError::not_found(
                "There is no case in that folder. Choose the folder that holds vault.json.",
            ),
            VaultError::UnsupportedVersion(v) => ApiError::new(
                ErrorCode::Unsupported,
                format!(
                    "This case was made by a newer version of Evidence Vault (format {v}). \
                     Update the app to open it."
                ),
            ),
            VaultError::NotFound(what) => ApiError::not_found(format!(
                "That item is not in this case ({}).",
                trim_period(&what)
            )),
            VaultError::InvalidInput(what) => ApiError::invalid(sentence(&what)),
            VaultError::RecordConflict(_) => ApiError::new(
                ErrorCode::AlreadyExists,
                "This import is already in the case with different details. Nothing was changed.",
            ),
            VaultError::Io(e) => ApiError::io("read or write the case files", &e),
            VaultError::BlobMissing(_) | VaultError::BlobTampered(_) => ApiError::internal(
                "A stored file in this case is missing or damaged. Use \"Check this case\" in \
                 Settings to see which.",
            ),
            other => ApiError::internal(format!(
                "Something in the case could not be read or saved ({}). Nothing was changed.",
                trim_period(&other.to_string())
            )),
        }
    }
}

impl From<ios_backup::BackupError> for ApiError {
    fn from(err: ios_backup::BackupError) -> Self {
        use ios_backup::BackupError as E;
        match err {
            E::PasswordRequired => ApiError::new(
                ErrorCode::PasswordRequired,
                "This backup is protected with a backup password.",
            ),
            E::WrongPassword => ApiError::new(
                ErrorCode::WrongPassword,
                if cfg!(windows) {
                    "That backup password didn't work. It's the password you chose when you \
                     turned on encrypted backups in Apple Devices or iTunes, not your phone's \
                     passcode."
                } else {
                    "That backup password didn't work. It's the password you chose when you \
                     turned on encrypted backups in Finder, not your phone's passcode."
                },
            ),
            E::UnsupportedBackup(what) => ApiError::new(
                ErrorCode::Unsupported,
                format!(
                    "This backup can't be read by Evidence Vault ({}). Make a new backup with \
                     {} and try again.",
                    trim_period(&what),
                    if cfg!(windows) {
                        "Apple Devices or iTunes"
                    } else {
                        "Finder or Apple Devices"
                    }
                ),
            ),
            E::Corrupt(what) => ApiError::new(
                ErrorCode::Unsupported,
                format!(
                    "This backup looks damaged or incomplete ({}). Make a new backup and try \
                     again.",
                    trim_period(&what)
                ),
            ),
            E::Io { source, .. } if source.kind() == io::ErrorKind::PermissionDenied => {
                needs_full_disk_access("read the iPhone backup")
            }
            E::Io { context, source } => ApiError::new(
                ErrorCode::Io,
                format!(
                    "Could not read the backup ({}: {}).",
                    context,
                    trim_period(&source.to_string())
                ),
            ),
            other => ApiError::new(
                ErrorCode::Io,
                format!(
                    "Could not read the backup ({}).",
                    trim_period(&other.to_string())
                ),
            ),
        }
    }
}

impl From<ingest_imessage::IngestError> for ApiError {
    fn from(err: ingest_imessage::IngestError) -> Self {
        use ingest_imessage::IngestError as E;
        match err {
            E::Io { source, .. } if source.kind() == io::ErrorKind::PermissionDenied => {
                needs_full_disk_access("read Messages")
            }
            E::UnknownChat(_) => ApiError::not_found(
                "One of the chosen conversations is not in this source any more. Choose the \
                 source again.",
            ),
            other => ApiError::new(
                ErrorCode::Io,
                format!(
                    "The Messages database could not be read ({}).",
                    trim_period(&other.to_string())
                ),
            ),
        }
    }
}

impl From<ingest_whatsapp::WhatsAppError> for ApiError {
    fn from(err: ingest_whatsapp::WhatsAppError) -> Self {
        use ingest_whatsapp::WhatsAppError as E;
        match err {
            E::Backup(e) => e.into(),
            E::AddressBook(e) => e.into(),
            E::UnknownChat(_) => ApiError::not_found(
                "One of the chosen conversations is not in this source any more. Choose the \
                 source again.",
            ),
            E::UnknownOwner { owner, found } => ApiError::invalid(format!(
                "The name \"{owner}\" is not in this chat. The names in it are: {found}."
            )),
            E::Export { message, .. } => ApiError::invalid(format!(
                "This file could not be read as a WhatsApp chat export ({}). Choose the .zip \
                 or .txt file WhatsApp made with Export chat.",
                trim_period(&message)
            )),
            other => ApiError::new(
                ErrorCode::Io,
                format!(
                    "The WhatsApp database could not be read ({}).",
                    trim_period(&other.to_string())
                ),
            ),
        }
    }
}

impl From<ingest_docs::DocError> for ApiError {
    fn from(err: ingest_docs::DocError) -> Self {
        use ingest_docs::DocError as E;
        match err {
            E::NoPaths => ApiError::invalid("Choose at least one file."),
            E::Cancelled => ApiError::cancelled("Stopped. Files already read were not saved."),
            E::WorkDir { source, .. } => {
                ApiError::io("prepare a private work folder for the documents", &source)
            }
        }
    }
}

impl From<export_engine::ExportError> for ApiError {
    fn from(err: export_engine::ExportError) -> Self {
        use export_engine::ExportError as E;
        match err {
            E::InvalidRequest(what) => ApiError::invalid(sentence(&what)),
            other => ApiError::internal(format!(
                "The exhibit could not be made ({}). No files were written.",
                trim_period(&other.to_string())
            )),
        }
    }
}

/// `NeedsFullDiskAccess` with the steps in the message. Off macOS (no Full Disk Access there)
/// it is an `Io` error worded for Windows.
pub fn needs_full_disk_access(what: &str) -> ApiError {
    if !cfg!(target_os = "macos") {
        return ApiError::new(
            ErrorCode::Io,
            format!(
                "Windows did not let Evidence Vault open this folder to {what}. If it is in \
                 another person's Windows account, sign in as that person or copy the folder \
                 into your own Documents. If Windows Security showed a \"Controlled folder \
                 access\" message, allow Evidence Vault there. Then try again."
            ),
        );
    }
    ApiError::new(
        ErrorCode::NeedsFullDiskAccess,
        format!(
            "This Mac hasn't given Evidence Vault permission to {what} yet. Open System \
             Settings, then Privacy & Security, then Full Disk Access, turn on Evidence Vault, \
             then quit and reopen it."
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_serialize_as_pascal_case_strings() {
        let e = ApiError::new(ErrorCode::NeedsFullDiskAccess, "x");
        let json = serde_json::to_value(&e).expect("json");
        assert_eq!(json["code"], "NeedsFullDiskAccess");
        assert_eq!(json["message"], "x");
    }

    #[test]
    fn vault_errors_are_worded_for_people() {
        let e: ApiError = VaultError::WrongPassphrase.into();
        assert_eq!(e.code, ErrorCode::WrongPassphrase);
        let e: ApiError = VaultError::InvalidInput("the passphrase is empty".into()).into();
        assert_eq!(e.code, ErrorCode::InvalidInput);
        assert_eq!(e.message, "The passphrase is empty.");
        let e: ApiError = VaultError::NotAVault("x".into()).into();
        assert_eq!(e.code, ErrorCode::NotFound);
    }

    #[test]
    fn backup_errors_keep_their_codes() {
        let e: ApiError = ios_backup::BackupError::PasswordRequired.into();
        assert_eq!(e.code, ErrorCode::PasswordRequired);
        let e: ApiError = ios_backup::BackupError::WrongPassword.into();
        assert_eq!(e.code, ErrorCode::WrongPassword);
        let e: ApiError = ios_backup::BackupError::Io {
            context: "x".into(),
            source: io::Error::from(io::ErrorKind::PermissionDenied),
        }
        .into();
        if cfg!(target_os = "macos") {
            assert_eq!(e.code, ErrorCode::NeedsFullDiskAccess);
        } else {
            assert_eq!(e.code, ErrorCode::Io);
            assert!(e.message.contains("Windows did not let"));
            assert!(!e.message.contains("Mac"));
        }
        let e: ApiError = ios_backup::BackupError::WrongPassword.into();
        assert_eq!(
            e.message.contains("Finder"),
            cfg!(not(windows)),
            "{}",
            e.message
        );
    }

    #[test]
    fn sentences() {
        assert_eq!(sentence("abc"), "Abc.");
        assert_eq!(sentence("Done!"), "Done!");
        assert_eq!(sentence("  "), "");
    }
}
