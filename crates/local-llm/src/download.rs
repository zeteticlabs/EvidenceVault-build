//! Fetch or import a pinned model file, verified by size and SHA-256 before it is used.
//!
//! The download is HTTPS only (rustls), resumable: bytes land in `<name>.part`, a later call
//! continues with an HTTP Range request, and the file is renamed into place only after its
//! SHA-256 matches. A wrong fingerprint deletes the part file.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use crate::catalog::ModelSpec;
use crate::{LlmError, Result};

const BUF: usize = 1 << 20;

fn part_path(dest_dir: &Path, file_name: &str) -> PathBuf {
    dest_dir.join(format!("{file_name}.part"))
}

/// Hash `len` bytes already in `file` from the start, checking `cancel` as it goes.
fn hash_existing(
    file: &mut File,
    len: u64,
    hasher: &mut Sha256,
    cancel: &AtomicBool,
) -> Result<()> {
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; BUF];
    let mut left = len;
    while left > 0 {
        if cancel.load(Ordering::SeqCst) {
            return Err(LlmError::Cancelled);
        }
        let want = usize::try_from(left.min(BUF as u64)).unwrap_or(BUF);
        let n = file.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(())
}

fn hash_file(path: &Path, cancel: &AtomicBool) -> Result<String> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut h = Sha256::new();
    hash_existing(&mut f, len, &mut h, cancel)?;
    Ok(hex::encode(h.finalize()))
}

/// Download `url` to `dest_dir/file_name`, resuming a `.part` file if one is there.
///
/// `progress(done_bytes, total_bytes)` is called about four times a second. Setting `cancel`
/// stops between reads and keeps the part file for a later resume. Returns the final path.
/// Only where the runtime exists (Apple Silicon Macs, 64-bit Windows); elsewhere returns
/// `Unavailable`.
pub fn download(
    url: &str,
    dest_dir: &Path,
    file_name: &str,
    expected_size: u64,
    expected_sha256: &str,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    #[cfg(llm_runtime)]
    {
        net::download_impl(
            url,
            dest_dir,
            file_name,
            expected_size,
            expected_sha256,
            progress,
            cancel,
        )
    }
    #[cfg(not(llm_runtime))]
    {
        let _ = (
            url,
            dest_dir,
            file_name,
            expected_size,
            expected_sha256,
            progress,
            cancel,
        );
        Err(LlmError::Unavailable)
    }
}

#[cfg(llm_runtime)]
mod net {
    use std::fs::{self, OpenOptions};
    use std::io::{Read, Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use sha2::{Digest, Sha256};

    use super::{BUF, hash_existing, hash_file, part_path};
    use crate::{LlmError, Result};

    const PROGRESS_EVERY: Duration = Duration::from_millis(250);

    /// See [`super::download`]. Download `url` to `dest_dir/file_name`, resuming a `.part` file if one is there.
    ///
    /// `progress(done_bytes, total_bytes)` is called about four times a second. Setting `cancel`
    /// stops between reads and keeps the part file for a later resume. Returns the final path.
    pub fn download_impl(
        url: &str,
        dest_dir: &Path,
        file_name: &str,
        expected_size: u64,
        expected_sha256: &str,
        progress: &dyn Fn(u64, u64),
        cancel: &AtomicBool,
    ) -> Result<PathBuf> {
        fs::create_dir_all(dest_dir)?;
        let final_path = dest_dir.join(file_name);
        let part = part_path(dest_dir, file_name);
        let expected_sha256 = expected_sha256.to_ascii_lowercase();

        // Already here and correct: nothing to do.
        if fs::metadata(&final_path).is_ok_and(|m| m.len() == expected_size) {
            if hash_file(&final_path, cancel)? == expected_sha256 {
                progress(expected_size, expected_size);
                return Ok(final_path);
            }
            fs::remove_file(&final_path)?;
        }

        let mut file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&part)?;
        let mut have = file.metadata()?.len();
        if have > expected_size {
            file.set_len(0)?;
            have = 0;
        }
        let mut hasher = Sha256::new();
        hash_existing(&mut file, have, &mut hasher, cancel)?;
        progress(have, expected_size);

        if have < expected_size {
            // HTTPS only, except plain HTTP to this computer itself (tests of the app).
            let loopback =
                url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:");
            if !url.starts_with("https://") && !loopback {
                return Err(LlmError::Network("only HTTPS downloads are allowed".into()));
            }
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .https_only(!loopback)
                .timeout_connect(Some(Duration::from_secs(30)))
                .timeout_recv_response(Some(Duration::from_secs(60)))
                .timeout_per_read(Some(Duration::from_secs(60)))
                .http_status_as_error(false)
                .build()
                .into();
            let mut req = agent.get(url);
            if have > 0 {
                req = req.header("Range", format!("bytes={have}-"));
            }
            let resp = req.call().map_err(|e| LlmError::Network(e.to_string()))?;
            let status = resp.status().as_u16();
            match status {
                206 => {}
                200 => {
                    // The server ignored the Range: start over.
                    file.set_len(0)?;
                    have = 0;
                    hasher = Sha256::new();
                }
                416 => {
                    // Our part file does not fit the server's file: start over next time.
                    drop(file);
                    fs::remove_file(&part)?;
                    return Err(LlmError::Network(
                        "the download could not resume; please try again".into(),
                    ));
                }
                s => return Err(LlmError::Network(format!("the server answered {s}"))),
            }
            file.seek(SeekFrom::Start(have))?;
            let mut body = resp.into_body();
            let mut reader = body
                .with_config()
                .limit(expected_size.saturating_sub(have).saturating_add(1))
                .reader();
            let mut buf = vec![0u8; BUF];
            let mut last = Instant::now();
            loop {
                if cancel.load(Ordering::SeqCst) {
                    file.flush()?;
                    return Err(LlmError::Cancelled);
                }
                let n = reader
                    .read(&mut buf)
                    .map_err(|e| LlmError::Network(e.to_string()))?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n])?;
                hasher.update(&buf[..n]);
                have += n as u64;
                if have > expected_size {
                    break;
                }
                if last.elapsed() >= PROGRESS_EVERY {
                    progress(have, expected_size);
                    last = Instant::now();
                }
            }
            file.sync_all()?;
            progress(have, expected_size);
            if have < expected_size {
                return Err(LlmError::Network(
                    "the connection closed early; try again to continue".into(),
                ));
            }
        }

        drop(file);
        if have != expected_size || hex::encode(hasher.finalize()) != expected_sha256 {
            fs::remove_file(&part)?;
            return Err(LlmError::HashMismatch);
        }
        fs::rename(&part, &final_path)?;
        Ok(final_path)
    }
}

/// Import a model file the user already has (e.g. copied from another computer). It must match
/// a catalog entry by size and SHA-256; it is then copied into `dest_dir` under the catalog's file
/// name (on APFS the copy is a clone and takes no extra space). Returns the entry and final path.
pub fn import(
    path: &Path,
    dest_dir: &Path,
    catalog: &'static [ModelSpec],
) -> Result<(&'static ModelSpec, PathBuf)> {
    let len = fs::metadata(path)?.len();
    let candidates: Vec<&'static ModelSpec> = catalog.iter().filter(|m| m.size == len).collect();
    if candidates.is_empty() {
        return Err(LlmError::HashMismatch);
    }
    let never = AtomicBool::new(false);
    let digest = hash_file(path, &never)?;
    let spec = candidates
        .into_iter()
        .find(|m| m.sha256.eq_ignore_ascii_case(&digest))
        .ok_or(LlmError::HashMismatch)?;
    fs::create_dir_all(dest_dir)?;
    let final_path = dest_dir.join(spec.file_name);
    if fs::canonicalize(path).ok() == fs::canonicalize(&final_path).ok() {
        return Ok((spec, final_path));
    }
    let part = part_path(dest_dir, spec.file_name);
    fs::copy(path, &part)?;
    fs::rename(&part, &final_path)?;
    Ok((spec, final_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A tiny HTTP/1.1 server that honours `Range: bytes=N-`. The first response is cut after
    /// `cut_first` bytes of body (to simulate a dropped connection), when set.
    #[cfg(llm_runtime)]
    fn serve(
        data: Arc<Vec<u8>>,
        cut_first: Option<usize>,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let ranged = Arc::new(AtomicUsize::new(0));
        let ranged2 = Arc::clone(&ranged);
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut start = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("range: bytes=") {
                        start = v.trim().trim_end_matches('-').parse().unwrap();
                        ranged2.fetch_add(1, Ordering::SeqCst);
                    }
                }
                let body = &data[start..];
                let head = if start > 0 {
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        start,
                        data.len() - 1,
                        data.len()
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                };
                stream.write_all(head.as_bytes()).unwrap();
                let send = match cut_first {
                    Some(k) if i == 0 => &body[..k],
                    _ => body,
                };
                let _ = stream.write_all(send);
            }
        });
        (format!("http://{addr}/model.gguf"), ranged)
    }

    fn sample() -> (Arc<Vec<u8>>, String) {
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let sha = hex::encode(Sha256::digest(&data));
        (Arc::new(data), sha)
    }

    #[cfg(llm_runtime)]
    #[test]
    fn downloads_and_verifies() {
        let (data, sha) = sample();
        let (url, _) = serve(Arc::clone(&data), None);
        let dir = tempfile::tempdir().unwrap();
        let never = AtomicBool::new(false);
        let path = download(
            &url,
            dir.path(),
            "m.gguf",
            data.len() as u64,
            &sha,
            &|_, _| {},
            &never,
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), *data);
        assert!(!part_path(dir.path(), "m.gguf").exists());
        // A second call finds the finished file and does not fetch again.
        let again = download(
            "http://127.0.0.1:9/none",
            dir.path(),
            "m.gguf",
            data.len() as u64,
            &sha,
            &|_, _| {},
            &never,
        )
        .unwrap();
        assert_eq!(again, path);
    }

    #[cfg(llm_runtime)]
    #[test]
    fn resumes_after_a_dropped_connection() {
        let (data, sha) = sample();
        let (url, ranged) = serve(Arc::clone(&data), Some(1_234_567));
        let dir = tempfile::tempdir().unwrap();
        let never = AtomicBool::new(false);
        let first = download(
            &url,
            dir.path(),
            "m.gguf",
            data.len() as u64,
            &sha,
            &|_, _| {},
            &never,
        );
        assert!(matches!(first, Err(LlmError::Network(_))), "{first:?}");
        let part = part_path(dir.path(), "m.gguf");
        assert_eq!(fs::metadata(&part).unwrap().len(), 1_234_567);
        let seen = std::cell::Cell::new((0, 0));
        let path = download(
            &url,
            dir.path(),
            "m.gguf",
            data.len() as u64,
            &sha,
            &|d, t| seen.set((d, t)),
            &never,
        )
        .unwrap();
        assert_eq!(
            ranged.load(Ordering::SeqCst),
            1,
            "second request must use Range"
        );
        assert_eq!(fs::read(&path).unwrap(), *data);
        assert_eq!(seen.get(), (data.len() as u64, data.len() as u64));
    }

    #[cfg(llm_runtime)]
    #[test]
    fn wrong_hash_deletes_the_part_file() {
        let (data, _) = sample();
        let (url, _) = serve(Arc::clone(&data), None);
        let dir = tempfile::tempdir().unwrap();
        let never = AtomicBool::new(false);
        let bad = "00".repeat(32);
        let r = download(
            &url,
            dir.path(),
            "m.gguf",
            data.len() as u64,
            &bad,
            &|_, _| {},
            &never,
        );
        assert!(matches!(r, Err(LlmError::HashMismatch)), "{r:?}");
        assert!(!part_path(dir.path(), "m.gguf").exists());
        assert!(!dir.path().join("m.gguf").exists());
    }

    #[cfg(llm_runtime)]
    #[test]
    fn cancel_keeps_the_part_file() {
        let (data, sha) = sample();
        let (url, _) = serve(Arc::clone(&data), None);
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(true);
        let r = download(
            &url,
            dir.path(),
            "m.gguf",
            data.len() as u64,
            &sha,
            &|_, _| {},
            &cancel,
        );
        assert!(matches!(r, Err(LlmError::Cancelled)), "{r:?}");
        assert!(part_path(dir.path(), "m.gguf").exists());
    }

    #[test]
    fn import_checks_the_fingerprint() {
        let (data, sha) = sample();
        let src_dir = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let good = src_dir.path().join("any-name.gguf");
        fs::write(&good, &*data).unwrap();
        let sha: &'static str = Box::leak(sha.into_boxed_str());
        let catalog: &'static [ModelSpec] = Box::leak(Box::new([ModelSpec {
            id: "t",
            name: "Test",
            file_name: "t.gguf",
            url: "https://example.invalid/t.gguf",
            size: data.len() as u64,
            sha256: sha,
            min_memory_gib: 0,
            recommended_from_gib: 0,
            evidence_budget_tokens: 0,
            n_ctx: 512,
        }]));
        let (spec, path) = import(&good, dest.path(), catalog).unwrap();
        assert_eq!(spec.id, "t");
        assert_eq!(path, dest.path().join("t.gguf"));
        assert_eq!(fs::read(&path).unwrap(), *data);

        let mut tampered = data.to_vec();
        tampered[10] ^= 1;
        let bad = src_dir.path().join("bad.gguf");
        fs::write(&bad, &tampered).unwrap();
        assert!(matches!(
            import(&bad, dest.path(), catalog),
            Err(LlmError::HashMismatch)
        ));
        let short = src_dir.path().join("short.gguf");
        fs::write(&short, b"nope").unwrap();
        assert!(matches!(
            import(&short, dest.path(), catalog),
            Err(LlmError::HashMismatch)
        ));
    }
}
