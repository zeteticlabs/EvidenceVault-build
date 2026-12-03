//! The temporary working folder that holds decrypted copies during `threads` and `import`.
//!
//! It is created with owner-only permissions and deleted when the command ends: on success,
//! on an error (the folder is dropped while the error travels up), and on Ctrl-C or a
//! termination signal (a handler deletes every live working folder before exiting).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use tempfile::TempDir;

/// Working folders that exist right now, for the interrupt handler.
static LIVE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Installs the Ctrl-C / termination handler. Call once, at start-up.
///
/// Every copy of a source a command makes lives inside a [`WorkDir`], so deleting the live
/// working folders removes them all. The message says so only when that worked.
pub fn install_interrupt_cleanup() {
    let result = ctrlc::set_handler(|| {
        let left = remove_live_dirs();
        if left.is_empty() {
            eprintln!("\nevault: interrupted; temporary files removed.");
        } else {
            eprintln!("\nevault: interrupted. These temporary folders could not be deleted;");
            eprintln!("they hold decrypted copies, so delete them yourself:");
            for dir in left {
                eprintln!("  {}", dir.display());
            }
        }
        std::process::exit(130);
    });
    if result.is_err() {
        eprintln!(
            "Warning: could not watch for Ctrl-C; if you interrupt evault, delete its \
             evault-work-* folder in the temp folder yourself."
        );
    }
}

/// Deletes every live working folder and returns those that are still there.
fn remove_live_dirs() -> Vec<PathBuf> {
    let dirs = match LIVE.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    dirs.into_iter()
        .filter(|dir| {
            let _ = fs::remove_dir_all(dir);
            dir.exists()
        })
        .collect()
}

/// A private working folder, deleted on drop.
pub struct WorkDir {
    dir: Option<TempDir>,
    path: PathBuf,
}

impl WorkDir {
    /// Creates `evault-work-*` inside `parent` (default: the system temp folder).
    /// `sources` are folders the working folder must not be inside.
    pub fn create(parent: Option<&Path>, sources: &[&Path]) -> Result<WorkDir> {
        let parent = match parent {
            Some(p) => {
                fs::create_dir_all(p)
                    .with_context(|| format!("cannot create the work folder {}", p.display()))?;
                p.to_path_buf()
            }
            None => std::env::temp_dir(),
        };
        let parent_abs = fs::canonicalize(&parent)
            .with_context(|| format!("cannot use the work folder {}", parent.display()))?;
        for source in sources {
            if let Ok(source_abs) = fs::canonicalize(source)
                && parent_abs.starts_with(&source_abs)
            {
                bail!(
                    "the work folder {} is inside the source {}; pick a folder outside it",
                    parent.display(),
                    source.display()
                );
            }
        }
        let dir = tempfile::Builder::new()
            .prefix("evault-work-")
            .tempdir_in(&parent_abs)
            .with_context(|| format!("cannot create a work folder in {}", parent.display()))?;
        let path = dir.path().to_path_buf();
        if let Ok(mut live) = LIVE.lock() {
            live.push(path.clone());
        }
        Ok(WorkDir {
            dir: Some(dir),
            path,
        })
    }

    /// The folder's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Deletes the folder now and reports whether that worked.
    pub fn finish(mut self) -> Result<()> {
        let removed = match self.dir.take() {
            Some(dir) => dir.close(),
            None => Ok(()),
        };
        self.forget();
        removed.with_context(|| {
            format!(
                "could not delete the temporary folder {}; delete it yourself, it holds \
                 decrypted copies",
                self.path.display()
            )
        })
    }

    fn forget(&self) {
        if let Ok(mut live) = LIVE.lock() {
            live.retain(|p| p != &self.path);
        }
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        // TempDir's own drop deletes the folder; this only stops tracking it.
        self.forget();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_cleanup_removes_live_folders_and_their_copies() {
        let parent = tempfile::tempdir().expect("tempdir");
        let work = WorkDir::create(Some(parent.path()), &[]).expect("work dir");
        // A snapshot the thread listing would take inside the working folder.
        let copy = work
            .path()
            .join("threads")
            .join("snapshot-x")
            .join("chat.db");
        fs::create_dir_all(copy.parent().expect("parent")).expect("mkdir");
        fs::write(&copy, b"fictional copy").expect("write");

        let left = remove_live_dirs();
        assert!(!left.iter().any(|d| d == work.path()), "{left:?}");
        assert!(!copy.exists());
        assert!(!work.path().exists());
    }
}
