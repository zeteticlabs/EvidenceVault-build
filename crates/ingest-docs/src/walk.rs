//! Turns the chosen files and folders into a list of files to read.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

/// Folder extensions that are packages (apps, libraries), not folders of documents.
const PACKAGE_EXTENSIONS: &[&str] = &[
    "app",
    "bundle",
    "framework",
    "plugin",
    "kext",
    "appex",
    "xpc",
    "photoslibrary",
];

/// File names that are system clutter, skipped without a note.
const CLUTTER: &[&str] = &["Thumbs.db", "desktop.ini", "Icon\r"];

/// Lists files in the order chosen (folders sorted by name), each once. Missing paths, skipped
/// packages and unreadable folders are added to `notes`.
pub(crate) fn collect(paths: &[PathBuf], notes: &mut Vec<String>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |path: PathBuf, out: &mut Vec<PathBuf>| {
        let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            out.push(path);
        }
    };

    for chosen in paths {
        // A path the user chose is followed even when it is a link.
        let meta = match std::fs::metadata(chosen) {
            Ok(meta) => meta,
            Err(e) => {
                notes.push(format!(
                    "Not found or not readable: {} ({e})",
                    chosen.display()
                ));
                continue;
            }
        };
        if meta.is_file() {
            push(chosen.clone(), &mut out);
            continue;
        }
        if !meta.is_dir() {
            notes.push(format!(
                "Not imported: {} (not a regular file or folder)",
                chosen.display()
            ));
            continue;
        }
        if let Some(inner) = apple_mail_mailbox(chosen) {
            push(inner, &mut out);
            continue;
        }
        if is_package(chosen) {
            notes.push(format!(
                "Skipped {} (an app or package, not a folder of documents)",
                chosen.display()
            ));
            continue;
        }

        let mut walker = WalkDir::new(chosen)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter();
        while let Some(entry) = walker.next() {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    let where_ = e
                        .path()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| chosen.display().to_string());
                    notes.push(format!("Could not look inside {where_}: {e}"));
                    continue;
                }
            };
            if entry.depth() == 0 {
                continue;
            }
            let name = entry.file_name().to_string_lossy();
            let file_type = entry.file_type();
            if name.starts_with('.') || name == "__MACOSX" {
                if file_type.is_dir() {
                    walker.skip_current_dir();
                }
                continue;
            }
            if file_type.is_dir() {
                if let Some(inner) = apple_mail_mailbox(entry.path()) {
                    push(inner, &mut out);
                    walker.skip_current_dir();
                    continue;
                }
                if is_package(entry.path()) {
                    notes.push(format!(
                        "Skipped {} (an app or package, not a folder of documents)",
                        entry.path().display()
                    ));
                    walker.skip_current_dir();
                }
                continue;
            }
            if file_type.is_symlink() {
                notes.push(format!(
                    "Skipped {} (a shortcut to another place; choose the original instead)",
                    entry.path().display()
                ));
                continue;
            }
            if CLUTTER.contains(&name.as_ref()) {
                continue;
            }
            push(entry.into_path(), &mut out);
        }
    }
    out
}

fn is_package(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| PACKAGE_EXTENSIONS.contains(&e.as_str()))
}

/// Apple Mail's "Export Mailbox" writes a folder `Name.mbox/` holding the mailbox as a file
/// named `mbox` (plus `table_of_contents` or `Info.plist`); Finder shows the folder as one
/// item. For such a folder this returns the inner `mbox` file, the only part worth reading.
pub(crate) fn apple_mail_mailbox(dir: &Path) -> Option<PathBuf> {
    let is_mbox_dir = dir
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mbox"));
    if !is_mbox_dir {
        return None;
    }
    let inner = dir.join("mbox");
    inner.is_file().then_some(inner)
}

/// For the inner `mbox` file of an Apple Mail mailbox folder, that folder.
pub(crate) fn mailbox_folder_of(file: &Path) -> Option<&Path> {
    let parent = file.parent()?;
    (file.file_name()? == "mbox" && apple_mail_mailbox(parent).is_some()).then_some(parent)
}
