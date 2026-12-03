//! Small helpers: time zones, host description, safe names, new-file writes and mutexes that
//! survive a panicked worker.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use crate::error::{ApiError, ApiResult};

/// Name written into extraction records and exhibit certificates made by the app.
pub const TOOL_NAME: &str = "iOS Evidence Vault (desktop)";
/// Version written next to it.
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// `true`, for `#[serde(default = "crate::util::default_true")]`.
pub(crate) fn default_true() -> bool {
    true
}

/// Locks a mutex, carrying on with the data if a worker thread panicked while holding it.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// This computer's IANA time zone, or `UTC` when it cannot be read.
pub fn system_timezone() -> String {
    iana_time_zone::get_timezone()
        .ok()
        .filter(|z| z.parse::<Tz>().is_ok())
        .unwrap_or_else(|| "UTC".to_string())
}

/// How this computer writes short dates (day/month or month/day), when it can be read
/// (Windows: the region's short-date format).
pub fn system_date_order() -> Option<ingest_whatsapp::DateOrder> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{GetLocaleInfoEx, LOCALE_SSHORTDATE};
        let mut buf = [0u16; 80];
        let len = i32::try_from(buf.len()).ok()?;
        // SAFETY: a null locale name means the user's default locale; `buf` is writable and
        // `len` is its length in UTF-16 units, as the API asks.
        let written =
            unsafe { GetLocaleInfoEx(std::ptr::null(), LOCALE_SSHORTDATE, buf.as_mut_ptr(), len) };
        let written = usize::try_from(written).ok().filter(|n| *n > 0)?;
        let pattern = String::from_utf16_lossy(buf.get(..written.saturating_sub(1))?);
        date_order_of_pattern(&pattern)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The order of a short-date pattern such as `M/d/yyyy`, `dd.MM.yyyy` or `yyyy-MM-dd`.
pub fn date_order_of_pattern(pattern: &str) -> Option<ingest_whatsapp::DateOrder> {
    use ingest_whatsapp::DateOrder;
    pattern.chars().find_map(|c| match c {
        'd' => Some(DateOrder::DayFirst),
        'M' => Some(DateOrder::MonthFirst),
        'y' => Some(DateOrder::YearFirst),
        _ => None,
    })
}

/// Parses an IANA zone name, worded for the person on failure.
pub fn parse_tz(name: &str) -> ApiResult<Tz> {
    name.trim().parse::<Tz>().map_err(|_| {
        ApiError::invalid(format!(
            "\"{}\" is not a time zone this app knows. Pick one from the list, for example \
             America/Chicago.",
            name.trim()
        ))
    })
}

/// `Nov 30, 2026` in `tz`.
pub fn short_date(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz).format("%b %-d, %Y").to_string()
}

/// `macOS 27.2 (26C5) aarch64`, `windows x86_64`.
pub fn host_description() -> String {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let detail = match os {
        "macos" => macos_version().map(|v| format!("macOS {v}")),
        _ => None,
    };
    format!("{} {arch}", detail.unwrap_or_else(|| os.to_string()))
}

fn macos_version() -> Option<String> {
    let value = plist::Value::from_file("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let dict = value.as_dictionary()?;
    let version = dict.get("ProductVersion")?.as_string()?;
    Some(
        match dict.get("ProductBuildVersion").and_then(|b| b.as_string()) {
            Some(build) => format!("{version} ({build})"),
            None => version.to_string(),
        },
    )
}

/// The last path segment, made safe to use as a file name.
pub(crate) fn safe_file_name(relative: &str) -> String {
    match relative.rsplit(['/', '\\']).next() {
        Some(name) if !name.is_empty() && name != "." && name != ".." => name.to_string(),
        _ => "file".to_string(),
    }
}

/// A case name turned into a folder name: no path separators, reserved or control
/// characters, no leading dots, at most 80 characters.
pub(crate) fn folder_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let cleaned = cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        "Case".to_string()
    } else {
        cleaned.to_string()
    }
}

/// `parent/base`, or `parent/base (2)`, `(3)`, ... whichever does not exist yet.
pub(crate) fn unique_dir(parent: &Path, base: &str) -> PathBuf {
    let first = parent.join(base);
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| parent.join(format!("{base} ({n})")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Writes a file that must not exist yet, then syncs it.
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Creates a folder only its owner can enter (on Unix).
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Cuts `text` to `max` characters, adding `…` when cut.
pub(crate) fn preview(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

/// `1 message`, `3 messages`.
pub(crate) fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_date_patterns() {
        use ingest_whatsapp::DateOrder;
        assert_eq!(
            date_order_of_pattern("M/d/yyyy"),
            Some(DateOrder::MonthFirst)
        );
        assert_eq!(
            date_order_of_pattern("dd/MM/yyyy"),
            Some(DateOrder::DayFirst)
        );
        assert_eq!(date_order_of_pattern("dd.MM.yy"), Some(DateOrder::DayFirst));
        assert_eq!(
            date_order_of_pattern("yyyy-MM-dd"),
            Some(DateOrder::YearFirst)
        );
        assert_eq!(date_order_of_pattern(""), None);
    }

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(folder_name("Example v. Example"), "Example v. Example");
        assert_eq!(folder_name("../../etc"), "-..-etc");
        assert_eq!(folder_name("a/b:c"), "a-b-c");
        assert_eq!(folder_name("   "), "Case");
        assert_eq!(folder_name("..."), "Case");
        assert_eq!(folder_name(&"x".repeat(200)).len(), 80);
    }

    #[test]
    fn file_names_never_escape() {
        assert_eq!(safe_file_name("Library/SMS/sms.db"), "sms.db");
        assert_eq!(safe_file_name("a/.."), "file");
        assert_eq!(safe_file_name("a\\b.txt"), "b.txt");
    }

    #[test]
    fn unique_dirs_count_up() {
        let tmp = tempfile::tempdir().expect("tmp");
        let a = unique_dir(tmp.path(), "Exhibit A");
        fs::create_dir(&a).expect("mkdir");
        let b = unique_dir(tmp.path(), "Exhibit A");
        assert_eq!(b, tmp.path().join("Exhibit A (2)"));
    }

    #[test]
    fn previews_cut_on_characters() {
        assert_eq!(preview("héllo", 2), "hé…");
        assert_eq!(preview("hi", 5), "hi");
    }

    #[test]
    fn zones() {
        assert!(parse_tz("America/Chicago").is_ok());
        assert!(parse_tz("Mars/Base").is_err());
        assert!(parse_tz(&system_timezone()).is_ok());
    }
}
