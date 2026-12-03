//! Fetch or import the pinned model files, each verified by size and SHA-256 before use.
//!
//! The same scheme as `local-llm`'s download (copied, because that one is built only where the
//! assistant runs): HTTPS only (rustls), resumable (bytes land in `<name>.part`, a later call
//! continues with an HTTP Range request), renamed into place only after the SHA-256 matches; a
//! wrong fingerprint deletes the part file. This is the only network access in the crate, and it
//! happens only when the user starts it.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::catalog::{ModelFile, ModelSpec, SPEAKER_MODELS};
use crate::{Result, TranscribeError};

const BUF: usize = 1 << 20;
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

fn part_path(dir: &Path, file_name: &str) -> PathBuf {
    dir.join(format!("{file_name}.part"))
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
            return Err(TranscribeError::Cancelled);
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

/// The folder a model's files live in.
pub fn model_dir(models_root: &Path, spec: &ModelSpec) -> PathBuf {
    models_root.join(spec.dir_name)
}

/// True when every file of the model is in place with the right size (quick check; the
/// fingerprints were checked when the files were downloaded or imported).
pub fn model_present(models_root: &Path, spec: &ModelSpec) -> bool {
    let dir = model_dir(models_root, spec);
    spec.files()
        .iter()
        .all(|f| fs::metadata(dir.join(f.file_name)).is_ok_and(|m| m.len() == f.size))
}

/// Download every file of `spec` into `models_root/<dir_name>/`, resuming part files and
/// skipping files already in place. `progress(done_bytes, total_bytes)` covers all files and is
/// called about four times a second. Setting `cancel` stops between reads and keeps the part
/// file. Returns the model folder.
pub fn download_model(
    spec: &ModelSpec,
    models_root: &Path,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let dir = model_dir(models_root, spec);
    let total = spec.total_size();
    let mut before = 0u64;
    for f in spec.files() {
        let base = before;
        download_file(f, &dir, &|done, _| progress(base + done, total), cancel)?;
        before += f.size;
    }
    progress(total, total);
    Ok(dir)
}

/// Download one pinned file into `dir`. See [`download_model`].
pub fn download_file(
    f: &ModelFile,
    dir: &Path,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let final_path = dir.join(f.file_name);
    let part = part_path(dir, f.file_name);
    let expected_sha256 = f.sha256.to_ascii_lowercase();

    // Already here and correct: nothing to do.
    if fs::metadata(&final_path).is_ok_and(|m| m.len() == f.size) {
        if hash_file(&final_path, cancel)? == expected_sha256 {
            progress(f.size, f.size);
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
    if have > f.size {
        file.set_len(0)?;
        have = 0;
    }
    let mut hasher = Sha256::new();
    hash_existing(&mut file, have, &mut hasher, cancel)?;
    progress(have, f.size);

    if have < f.size {
        // HTTPS only, except plain HTTP to this computer itself (tests).
        let loopback =
            f.url.starts_with("http://127.0.0.1:") || f.url.starts_with("http://localhost:");
        if !f.url.starts_with("https://") && !loopback {
            return Err(TranscribeError::Network(
                "only HTTPS downloads are allowed".into(),
            ));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(!loopback)
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .http_status_as_error(false)
            .build()
            .into();
        let mut req = agent.get(f.url);
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let resp = req
            .call()
            .map_err(|e| TranscribeError::Network(e.to_string()))?;
        match resp.status().as_u16() {
            206 => {}
            200 => {
                // The server ignored the Range: start over.
                file.set_len(0)?;
                have = 0;
                hasher = Sha256::new();
            }
            416 => {
                drop(file);
                fs::remove_file(&part)?;
                return Err(TranscribeError::Network(
                    "the download could not resume; please try again".into(),
                ));
            }
            s => {
                return Err(TranscribeError::Network(format!("the server answered {s}")));
            }
        }
        file.seek(SeekFrom::Start(have))?;
        let mut body = resp.into_body();
        let mut reader = body
            .with_config()
            .limit(f.size.saturating_sub(have).saturating_add(1))
            .reader();
        let mut buf = vec![0u8; BUF];
        let mut last = Instant::now();
        loop {
            if cancel.load(Ordering::SeqCst) {
                file.flush()?;
                return Err(TranscribeError::Cancelled);
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| TranscribeError::Network(e.to_string()))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            have += n as u64;
            if have > f.size {
                break;
            }
            if last.elapsed() >= PROGRESS_EVERY {
                progress(have, f.size);
                last = Instant::now();
            }
        }
        file.sync_all()?;
        progress(have, f.size);
        if have < f.size {
            return Err(TranscribeError::Network(
                "the connection closed early; try again to continue".into(),
            ));
        }
    }

    drop(file);
    if have != f.size || hex::encode(hasher.finalize()) != expected_sha256 {
        fs::remove_file(&part)?;
        return Err(TranscribeError::HashMismatch);
    }
    fs::rename(&part, &final_path)?;
    Ok(final_path)
}

/// The folder the speaker separation files live in.
pub fn speaker_models_dir(models_root: &Path) -> PathBuf {
    models_root.join(SPEAKER_MODELS.dir_name)
}

/// True when every speaker separation file is in place with the right size.
pub fn speaker_models_present(models_root: &Path) -> bool {
    let dir = speaker_models_dir(models_root);
    SPEAKER_MODELS
        .files()
        .iter()
        .all(|f| fs::metadata(dir.join(f.file_name)).is_ok_and(|m| m.len() == f.size))
}

/// Download the speaker separation files (resumable, SHA-256 checked, files already in place
/// skipped), like [`download_model`]. Returns their folder.
pub fn download_speaker_models(
    models_root: &Path,
    progress: &dyn Fn(u64, u64),
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let dir = speaker_models_dir(models_root);
    let total = SPEAKER_MODELS.total_size();
    let mut before = 0u64;
    for f in SPEAKER_MODELS.files() {
        let base = before;
        download_file(f, &dir, &|done, _| progress(base + done, total), cancel)?;
        before += f.size;
    }
    progress(total, total);
    Ok(dir)
}

/// Import the speaker separation files from a folder (each checked by size and SHA-256
/// before anything is copied). Returns their folder.
pub fn import_speaker_models(
    from_dir: &Path,
    models_root: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let dir = speaker_models_dir(models_root);
    import_files(&SPEAKER_MODELS.files(), from_dir, &dir, cancel)?;
    Ok(dir)
}

/// True when `from_dir` holds every speaker separation file under its name (sizes only; the
/// import checks fingerprints).
pub fn folder_has_speaker_models(from_dir: &Path) -> bool {
    SPEAKER_MODELS
        .files()
        .iter()
        .all(|f| fs::metadata(from_dir.join(f.file_name)).is_ok_and(|m| m.len() == f.size))
}

fn import_files(
    files: &[&ModelFile],
    from_dir: &Path,
    dir: &Path,
    cancel: &AtomicBool,
) -> Result<()> {
    for f in files {
        let src = from_dir.join(f.file_name);
        let len = fs::metadata(&src)?.len();
        if len != f.size || !hash_file(&src, cancel)?.eq_ignore_ascii_case(f.sha256) {
            return Err(TranscribeError::HashMismatch);
        }
    }
    fs::create_dir_all(dir)?;
    for f in files {
        let src = from_dir.join(f.file_name);
        let dest = dir.join(f.file_name);
        if fs::canonicalize(&src).ok() == fs::canonicalize(&dest).ok() {
            continue;
        }
        let part = part_path(dir, f.file_name);
        fs::copy(&src, &part)?;
        fs::rename(&part, &dest)?;
    }
    Ok(())
}

/// Import the model from a folder the user already has (e.g. copied from another computer on a
/// USB stick). Every file must be there under its catalog name and match by size and SHA-256;
/// the files are copied into `models_root/<dir_name>/` (the source folder is only read).
/// Returns the model folder.
pub fn import_model(
    spec: &ModelSpec,
    from_dir: &Path,
    models_root: &Path,
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let dir = model_dir(models_root, spec);
    // Check everything before copying anything.
    for f in spec.files() {
        let src = from_dir.join(f.file_name);
        let len = fs::metadata(&src)?.len();
        if len != f.size || !hash_file(&src, cancel)?.eq_ignore_ascii_case(f.sha256) {
            return Err(TranscribeError::HashMismatch);
        }
    }
    fs::create_dir_all(&dir)?;
    for f in spec.files() {
        let src = from_dir.join(f.file_name);
        let dest = dir.join(f.file_name);
        if fs::canonicalize(&src).ok() == fs::canonicalize(&dest).ok() {
            continue;
        }
        let part = part_path(&dir, f.file_name);
        fs::copy(&src, &part)?;
        fs::rename(&part, &dest)?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    /// A tiny HTTP/1.1 server that honours `Range: bytes=N-`. The first response is cut after
    /// `cut_first` bytes of body (a dropped connection), when set.
    fn serve(data: Arc<Vec<u8>>, cut_first: Option<usize>) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let ranged = Arc::new(AtomicUsize::new(0));
        let ranged2 = Arc::clone(&ranged);
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { break };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut start = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("range: bytes=") {
                        start = v.trim().trim_end_matches('-').parse().expect("range");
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
                let _ = stream.write_all(head.as_bytes());
                let send = match cut_first {
                    Some(k) if i == 0 => &body[..k],
                    _ => body,
                };
                let _ = stream.write_all(send);
            }
        });
        (format!("http://{addr}/f.onnx"), ranged)
    }

    fn sample() -> (Arc<Vec<u8>>, &'static str) {
        let data: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8).collect();
        let sha: &'static str = Box::leak(hex::encode(Sha256::digest(&data)).into_boxed_str());
        (Arc::new(data), sha)
    }

    fn spec_file(url: &str, data: &[u8], sha: &'static str) -> ModelFile {
        ModelFile {
            file_name: "f.onnx",
            url: Box::leak(url.to_string().into_boxed_str()),
            size: data.len() as u64,
            sha256: sha,
        }
    }

    #[test]
    fn downloads_resumes_and_verifies() {
        let (data, sha) = sample();
        let (url, ranged) = serve(Arc::clone(&data), Some(765_432));
        let dir = tempfile::tempdir().expect("tempdir");
        let never = AtomicBool::new(false);
        let f = spec_file(&url, &data, sha);
        let first = download_file(&f, dir.path(), &|_, _| {}, &never);
        assert!(
            matches!(first, Err(TranscribeError::Network(_))),
            "{first:?}"
        );
        let part = part_path(dir.path(), "f.onnx");
        assert_eq!(fs::metadata(&part).expect("part").len(), 765_432);
        let path = download_file(&f, dir.path(), &|_, _| {}, &never).expect("resume");
        assert_eq!(
            ranged.load(Ordering::SeqCst),
            1,
            "second request uses Range"
        );
        assert_eq!(fs::read(&path).expect("read"), *data);
        assert!(!part.exists());
        // Already in place: no network needed.
        let offline = ModelFile {
            url: "http://127.0.0.1:9/none",
            ..f
        };
        assert_eq!(
            download_file(&offline, dir.path(), &|_, _| {}, &never).expect("present"),
            path
        );
    }

    #[test]
    fn wrong_hash_deletes_the_part_file_and_https_is_required() {
        let (data, _) = sample();
        let (url, _) = serve(Arc::clone(&data), None);
        let dir = tempfile::tempdir().expect("tempdir");
        let never = AtomicBool::new(false);
        let bad = spec_file(&url, &data, Box::leak("00".repeat(32).into_boxed_str()));
        let r = download_file(&bad, dir.path(), &|_, _| {}, &never);
        assert!(matches!(r, Err(TranscribeError::HashMismatch)), "{r:?}");
        assert!(!part_path(dir.path(), "f.onnx").exists());

        let plain = ModelFile {
            url: "http://example.invalid/f.onnx",
            ..bad
        };
        let r = download_file(&plain, dir.path(), &|_, _| {}, &never);
        assert!(matches!(r, Err(TranscribeError::Network(_))), "{r:?}");
    }

    #[test]
    fn import_checks_every_fingerprint_before_copying() {
        let src = tempfile::tempdir().expect("src");
        let root = tempfile::tempdir().expect("root");
        let file = |name: &'static str, body: &[u8]| ModelFile {
            file_name: name,
            url: "https://example.invalid/x",
            size: body.len() as u64,
            sha256: Box::leak(hex::encode(Sha256::digest(body)).into_boxed_str()),
        };
        let spec = ModelSpec {
            id: "t",
            name: "Test",
            dir_name: "t",
            encoder: file("e.onnx", b"encoder"),
            decoder: file("d.onnx", b"decoder"),
            joiner: file("j.onnx", b"joiner"),
            tokens: file("tokens.txt", b"tokens"),
            license: "CC0-1.0",
            attribution: "test",
            made_by: "test",
        };
        for (name, body) in [
            ("e.onnx", &b"encoder"[..]),
            ("d.onnx", b"decoder"),
            ("j.onnx", b"joiner"),
            ("tokens.txt", b"tokenz"),
        ] {
            fs::write(src.path().join(name), body).expect("write");
        }
        let never = AtomicBool::new(false);
        assert!(matches!(
            import_model(&spec, src.path(), root.path(), &never),
            Err(TranscribeError::HashMismatch)
        ));
        assert!(!model_dir(root.path(), &spec).exists(), "nothing copied");
        fs::write(src.path().join("tokens.txt"), b"tokens").expect("fix");
        let dir = import_model(&spec, src.path(), root.path(), &never).expect("import");
        assert!(model_present(root.path(), &spec));
        assert_eq!(fs::read(dir.join("j.onnx")).expect("read"), b"joiner");
        // The source folder is untouched.
        assert_eq!(
            fs::read(src.path().join("j.onnx")).expect("read"),
            b"joiner"
        );
    }
}
