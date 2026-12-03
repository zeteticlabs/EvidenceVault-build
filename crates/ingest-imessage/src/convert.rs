//! Small conversions from `imessage-database` values to the shared model.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use imessage_database::message_types::variants::Tapback as DbTapback;
use imessage_database::tables::messages::models::Service as DbService;
use vault_core::hash::sha256_file;
use vault_core::{Rendition, Service, TapbackKind};

/// Seconds between the Unix epoch and the Apple epoch (2001-01-01 00:00:00 UTC).
const APPLE_EPOCH_UNIX_SECS: i64 = 978_307_200;
const NANOS_PER_SEC: i64 = 1_000_000_000;

/// Converts a Messages timestamp to UTC, keeping sub-second precision.
///
/// Modern rows store nanoseconds since 2001-01-01 UTC; rows written before macOS 10.13 / iOS 11
/// store whole seconds. Values of at least 10^12 are read as nanoseconds (the same rule
/// `imessage-database` uses).
pub(crate) fn apple_time(stamp: i64) -> Option<DateTime<Utc>> {
    let (secs, nanos) = if stamp.unsigned_abs() >= 1_000_000_000_000 {
        (
            stamp.div_euclid(NANOS_PER_SEC),
            stamp.rem_euclid(NANOS_PER_SEC),
        )
    } else {
        (stamp, 0)
    };
    DateTime::from_timestamp(
        secs.checked_add(APPLE_EPOCH_UNIX_SECS)?,
        u32::try_from(nanos).ok()?,
    )
}

/// Like [`apple_time`], but a stored `0` (never happened) is `None`.
pub(crate) fn optional_apple_time(stamp: i64) -> Option<DateTime<Utc>> {
    if stamp == 0 { None } else { apple_time(stamp) }
}

/// Maps a stored service name (`iMessage`, `SMS`, `RCS`, ...) to the model.
pub(crate) fn service(name: Option<&str>) -> Service {
    match DbService::from_name(name) {
        DbService::iMessage => Service::IMessage,
        DbService::SMS => Service::Sms,
        DbService::RCS => Service::Rcs,
        DbService::Satellite => Service::Other("Satellite (iMessageLite)".to_string()),
        DbService::Other(other) => Service::Other(other.to_string()),
        DbService::Unknown => Service::Other("unknown".to_string()),
    }
}

/// Maps an `imessage-database` tapback to the model.
pub(crate) fn tapback_kind(tapback: &DbTapback<'_>) -> TapbackKind {
    match tapback {
        DbTapback::Loved => TapbackKind::Love,
        DbTapback::Liked => TapbackKind::Like,
        DbTapback::Disliked => TapbackKind::Dislike,
        DbTapback::Laughed => TapbackKind::Laugh,
        DbTapback::Emphasized => TapbackKind::Emphasize,
        DbTapback::Questioned => TapbackKind::Question,
        DbTapback::Emoji(Some(emoji)) => TapbackKind::Emoji((*emoji).to_string()),
        DbTapback::Emoji(None) => TapbackKind::Other("emoji (not recorded)".to_string()),
        DbTapback::Sticker => TapbackKind::Sticker,
    }
}

/// True when the attachment is a still HEIC/HEIF image that a PDF cannot show directly.
pub(crate) fn is_heic(mime: Option<&str>, uti: Option<&str>, path: Option<&str>) -> bool {
    let mime = mime.unwrap_or_default().to_ascii_lowercase();
    let uti = uti.unwrap_or_default().to_ascii_lowercase();
    let ext = path
        .and_then(|p| Path::new(p).extension())
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(mime.as_str(), "image/heic" | "image/heif")
        || matches!(uti.as_str(), "public.heic" | "public.heif")
        || matches!(ext.as_str(), "heic" | "heif")
}

/// The macOS image tool, when this computer has it.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn sips_path() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let sips = PathBuf::from("/usr/bin/sips");
        sips.is_file().then_some(sips)
    } else {
        None
    }
}

/// Converts `original` to JPEG at `out`: with macOS `sips` (run directly, no shell), or with
/// the Windows image codecs. Returns `Ok(None)` when this computer has no HEIC converter.
pub(crate) fn heic_to_jpeg(original: &Path, out: &Path) -> Result<Option<Rendition>, String> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    #[cfg(windows)]
    let converted = windows_convert(original, out)?;
    #[cfg(not(windows))]
    let converted = sips_convert(original, out)?;
    if !converted {
        return Ok(None);
    }
    let (sha256, _) = sha256_file(out).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(Some(Rendition {
        path: out.to_path_buf(),
        mime_type: "image/jpeg".to_string(),
        sha256,
    }))
}

/// `false` when this PC has no HEIC codec.
#[cfg(windows)]
fn windows_convert(original: &Path, out: &Path) -> Result<bool, String> {
    use crate::heic_windows::{HeicError, heic_to_jpeg_bytes};
    let bytes = std::fs::read(original).map_err(|e| format!("{}: {e}", original.display()))?;
    match heic_to_jpeg_bytes(&bytes) {
        Ok(jpeg) => {
            std::fs::write(out, &jpeg).map_err(|e| format!("{}: {e}", out.display()))?;
            Ok(true)
        }
        Err(HeicError::NoCodec) => Ok(false),
        Err(HeicError::Failed(why)) => Err(why),
    }
}

/// `false` when `sips` is not available.
#[cfg(not(windows))]
fn sips_convert(original: &Path, out: &Path) -> Result<bool, String> {
    let Some(sips) = sips_path() else {
        return Ok(false);
    };
    let output = std::process::Command::new(sips)
        .arg("-s")
        .arg("format")
        .arg("jpeg")
        .arg(original)
        .arg("--out")
        .arg(out)
        .output()
        .map_err(|e| format!("could not run sips: {e}"))?;
    if !output.status.success() || !out.is_file() {
        return Err(format!(
            "sips could not convert {} ({})",
            original.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(true)
}

/// Removes the placeholder characters Messages puts where attachments and app balloons sit.
/// Text without placeholders is kept exactly as stored; text that had them is also trimmed
/// (the placeholders are usually separated from the words by a space or newline). Text that
/// is then empty becomes `None`.
pub(crate) fn clean_text(text: Option<String>) -> Option<String> {
    let text = text?;
    let is_placeholder = |c: char| c == '\u{FFFC}' || c == '\u{FFFD}';
    if !text.contains(is_placeholder) {
        return (!text.is_empty()).then_some(text);
    }
    let cleaned: String = text.chars().filter(|c| !is_placeholder(*c)).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Makes a string safe to use as one folder or file name.
pub(crate) fn safe_file_name(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    match cleaned.trim_matches('.') {
        "" => "_".to_string(),
        _ => cleaned,
    }
}
