//! Where attachment bytes come from.
//!
//! The database only records a device path such as
//! `~/Library/SMS/Attachments/ab/11/<id>/IMG_0001.HEIC`. An [`AttachmentSource`] turns that into
//! a copy of the file inside the work folder. [`FsAttachmentSource`] reads a folder on this
//! computer (a Mac's `~/Library/Messages`, or an exported tree); the CLI implements the trait for
//! iPhone backups.

use std::fs;
use std::path::{Component, Path, PathBuf};

use vault_core::HashedFile;
use vault_core::hash::hash_file;

/// What [`AttachmentSource::fetch`] returns: `Ok(None)` when the file is not in the source,
/// `Ok(Some((local_copy, hash_of_local_copy)))` when it was copied, `Err` when it exists but could
/// not be read. Any error type converts into the boxed error (including `anyhow::Error`).
pub type FetchResult =
    std::result::Result<Option<(PathBuf, HashedFile)>, Box<dyn std::error::Error + Send + Sync>>;

/// Finds an attachment's original bytes and copies them into `dest_dir`.
pub trait AttachmentSource {
    /// Copies the file the device knows as `device_path` into `dest_dir` (which may not exist
    /// yet) and returns the copy's path and its SHA-256 (of the plaintext bytes). The
    /// `HashedFile::logical_path` should say where the file lives in its source.
    fn fetch(&self, device_path: &str, dest_dir: &Path) -> FetchResult;
}

/// Reads attachments from a folder on this computer.
///
/// `root` may be any of:
/// - a home-like folder that contains `Library/Messages/...` or `Library/SMS/...`;
/// - the `Messages` / `SMS` folder itself (it contains `Attachments/...`);
/// - the `Attachments` folder itself.
///
/// Device paths may start with `~/`, `/var/mobile/`, or `/Users/<name>/`; everything up to the
/// `Library/` component is dropped. Paths containing `..` are refused.
#[derive(Clone, Debug)]
pub struct FsAttachmentSource {
    /// The folder to search under.
    pub root: PathBuf,
}

impl FsAttachmentSource {
    /// A source rooted at `root` (see the type docs for what `root` may be).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FsAttachmentSource { root: root.into() }
    }

    /// The paths under `root` that `device_path` might live at, most specific first.
    pub fn candidates(&self, device_path: &str) -> Vec<PathBuf> {
        let relative = device_path
            .trim_start_matches("~/")
            .trim_start_matches('~')
            .trim_start_matches('/');
        let parts: Vec<&str> = relative.split('/').filter(|p| !p.is_empty()).collect();
        let mut out = Vec::new();
        let join = |from: usize| -> PathBuf {
            parts[from..]
                .iter()
                .fold(self.root.clone(), |acc, part| acc.join(part))
        };

        // Home-like root: keep everything from `Library/` on.
        if let Some(lib) = parts.iter().position(|p| *p == "Library") {
            out.push(join(lib));
            // `Messages` / `SMS` folder as root: drop `Library/<Messages|SMS>/`.
            if lib + 2 <= parts.len() {
                out.push(join(lib + 2));
            }
        }
        // `Attachments` folder as root.
        if let Some(att) = parts.iter().position(|p| *p == "Attachments") {
            out.push(join(att + 1));
        }
        // Finally, the path as given, relative to root.
        out.push(join(0));
        out.dedup();
        out
    }
}

fn has_parent_dir(path: &str) -> bool {
    Path::new(path)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

impl AttachmentSource for FsAttachmentSource {
    fn fetch(&self, device_path: &str, dest_dir: &Path) -> FetchResult {
        if has_parent_dir(device_path) {
            return Err(format!("refusing attachment path with '..': {device_path}").into());
        }
        let Some(found) = self
            .candidates(device_path)
            .into_iter()
            .find(|p| p.is_file())
        else {
            return Ok(None);
        };
        let file_name = found
            .file_name()
            .map(|n| n.to_owned())
            .unwrap_or_else(|| "attachment".into());
        fs::create_dir_all(dest_dir)?;
        let dest = dest_dir.join(file_name);
        fs::copy(&found, &dest)?;
        let hashed = hash_file(&dest, found.display().to_string())?;
        Ok(Some((dest, hashed)))
    }
}
