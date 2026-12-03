//! The app side of the worker: spawn `<exe> --assistant-worker <model>`, send requests, stream
//! tokens back. All methods take `&self`, so one handle can be shared (e.g. in an `Arc`) between
//! the thread running a question and the code that kills the worker when the case locks.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use zeroize::Zeroizing;

use crate::protocol::{GenerateRequest, WorkerReply};
use crate::worker::WORKER_FLAG;
use crate::{LlmError, Result};

/// How long a worker may take to stop after a cancel before it is killed.
const CANCEL_GRACE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);
/// A generation with no token and no reply for this long is treated as a stuck worker: it is
/// killed and the call fails with `WorkerDied` (the overnight review then retries).
pub const NO_REPLY_LIMIT: Duration = Duration::from_secs(20 * 60);
/// How long to wait for a dead worker's last error line.
const LAST_ERROR_WAIT: Duration = Duration::from_secs(2);

/// Timing for one finished generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenStats {
    /// Answer tokens produced.
    pub tokens: u32,
    /// Time spent producing them.
    pub ms: u64,
    /// Prompt tokens read (system + question + evidence + template).
    pub prompt_tokens: u32,
    /// Time spent reading the prompt (only the part not taken from the cache).
    pub prompt_ms: u64,
    /// Prompt tokens taken from the worker's cache (`keep_prefix`), not read again.
    pub cached_tokens: u32,
}

/// A running worker process. Killed on drop.
pub struct WorkerHandle {
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    lines: Mutex<Receiver<String>>,
    model_path: PathBuf,
    /// The load time from the worker's one `ready` line, once read (by `wait_ready` or by a
    /// `generate` that came first), so a later `wait_ready` returns at once.
    ready_ms: OnceLock<u64>,
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Outgoing<'a> {
    Generate(&'a GenerateRequest),
    Cancel,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl WorkerHandle {
    /// Start `<exe> --assistant-worker <model_path>`. Returns at once; the model loads in the
    /// background (use [`Self::wait_ready`] to wait for it, or just call [`Self::generate`]).
    pub fn spawn(exe: &Path, model_path: &Path) -> Result<Self> {
        if !crate::RUNTIME_AVAILABLE || !crate::processor_supported() {
            return Err(LlmError::Unavailable);
        }
        let mut command = Command::new(exe);
        command
            .arg(WORKER_FLAG)
            .arg(model_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            // No console window flashes up for the worker.
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LlmError::WorkerDied("no stdout".into()))?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            lines: Mutex::new(rx),
            model_path: model_path.to_path_buf(),
            ready_ms: OnceLock::new(),
        })
    }

    /// The model file this worker was started with.
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// True while the worker process is alive.
    pub fn is_running(&self) -> bool {
        matches!(lock(&self.child).try_wait(), Ok(None))
    }

    /// Wait until the model is loaded. Returns the load time in milliseconds. Returns at once
    /// when the model was already reported loaded (a worker shared between callers).
    pub fn wait_ready(&self, timeout: Duration) -> Result<u64> {
        let lines = lock(&self.lines);
        if let Some(ms) = self.ready_ms.get() {
            return Ok(*ms);
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(LlmError::Worker("the model took too long to load".into()));
            }
            match lines.recv_timeout(left.min(POLL)) {
                Ok(line) => match serde_json::from_str::<WorkerReply>(&line) {
                    Ok(WorkerReply::Ready { ms, .. }) => {
                        let _ = self.ready_ms.set(ms);
                        return Ok(ms);
                    }
                    Ok(WorkerReply::Error { error, code }) => {
                        return Err(reply_error(error, &code));
                    }
                    _ => {}
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.last_error(&lines).unwrap_or_else(|| self.died()));
                }
            }
        }
    }

    /// Run one generation, calling `on_token` with each streamed text piece. Setting `cancel`
    /// stops it (between prompt batches or tokens) and returns [`LlmError::Cancelled`].
    /// One generation at a time: a second caller waits for the first to finish.
    pub fn generate(
        &self,
        req: &GenerateRequest,
        on_token: &mut dyn FnMut(&str),
        cancel: &AtomicBool,
    ) -> Result<GenStats> {
        let lines = lock(&self.lines);
        // Drop anything left over from an earlier, abandoned call, but not an error the
        // worker wrote while loading (that is the real reason a request would fail).
        while let Ok(line) = lines.try_recv() {
            match serde_json::from_str(&line) {
                Ok(WorkerReply::Error { error, code }) => return Err(reply_error(error, &code)),
                Ok(WorkerReply::Ready { ms, .. }) => {
                    let _ = self.ready_ms.set(ms);
                }
                _ => {}
            }
        }
        if let Err(e) = self.send(&Outgoing::Generate(req)) {
            return Err(self.last_error(&lines).unwrap_or(e));
        }

        let mut cancel_sent: Option<Instant> = None;
        // The watchdog: a worker that says nothing for this long is stuck (a hang inside
        // llama.cpp, or a process Windows froze). Reading a long prompt on a slow CPU takes
        // minutes without a token, so the limit is generous.
        let mut last_heard = Instant::now();
        loop {
            if cancel_sent.is_none() && last_heard.elapsed() > NO_REPLY_LIMIT {
                self.kill();
                return Err(LlmError::WorkerDied(format!(
                    "no reply for {} minutes",
                    NO_REPLY_LIMIT.as_secs() / 60
                )));
            }
            if cancel_sent.is_none() && cancel.load(Ordering::SeqCst) {
                // Best effort: if the pipe is gone, the disconnect below reports it.
                let _ = self.send(&Outgoing::Cancel);
                cancel_sent = Some(Instant::now());
            }
            if cancel_sent.is_some_and(|t| t.elapsed() > CANCEL_GRACE) {
                self.kill();
                return Err(LlmError::Cancelled);
            }
            match lines.recv_timeout(POLL) {
                Ok(line) => match serde_json::from_str::<WorkerReply>(&line) {
                    Ok(WorkerReply::Token { token }) => {
                        last_heard = Instant::now();
                        on_token(&token);
                    }
                    Ok(WorkerReply::Done {
                        tokens,
                        ms,
                        prompt_tokens,
                        prompt_ms,
                        cancelled,
                        cached_tokens,
                        ..
                    }) => {
                        if cancelled || cancel_sent.is_some() {
                            return Err(LlmError::Cancelled);
                        }
                        return Ok(GenStats {
                            tokens,
                            ms,
                            prompt_tokens,
                            prompt_ms,
                            cached_tokens,
                        });
                    }
                    Ok(WorkerReply::Error { error, code }) => {
                        return Err(reply_error(error, &code));
                    }
                    Ok(WorkerReply::Ready { ms, .. }) => {
                        let _ = self.ready_ms.set(ms);
                    }
                    Err(_) => {}
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    if cancel_sent.is_some() {
                        return Err(LlmError::Cancelled);
                    }
                    return Err(self.last_error(&lines).unwrap_or_else(|| self.died()));
                }
            }
        }
    }

    /// Kill the worker now (case locked, model removed, app quitting). Frees all model memory.
    pub fn kill(&self) {
        lock(&self.stdin).take();
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }

    fn send(&self, msg: &Outgoing<'_>) -> Result<()> {
        let line = Zeroizing::new(
            serde_json::to_string(msg).map_err(|e| LlmError::Worker(e.to_string()))?,
        );
        let mut stdin = lock(&self.stdin);
        let pipe = stdin
            .as_mut()
            .ok_or_else(|| LlmError::WorkerDied("the worker was stopped".into()))?;
        pipe.write_all(line.as_bytes())
            .and_then(|()| pipe.write_all(b"\n"))
            .and_then(|()| pipe.flush())
            .map_err(|e| LlmError::WorkerDied(e.to_string()))
    }

    /// An error line the worker wrote before it exited (for example, the model would not
    /// load), read from what is left in the pipe. `None` when there is none.
    fn last_error(&self, lines: &Receiver<String>) -> Option<LlmError> {
        let deadline = Instant::now() + LAST_ERROR_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match lines.recv_timeout(left) {
                Ok(line) => {
                    if let Ok(WorkerReply::Error { error, code }) = serde_json::from_str(&line) {
                        return Some(reply_error(error, &code));
                    }
                }
                Err(_) => return None,
            }
        }
    }

    fn died(&self) -> LlmError {
        let mut child = lock(&self.child);
        let status = child
            .wait()
            .map(|s| s.to_string())
            .unwrap_or_else(|e| e.to_string());
        LlmError::WorkerDied(format!(
            "worker exited ({status}); it may have run out of memory"
        ))
    }
}

fn reply_error(error: String, code: &str) -> LlmError {
    match code {
        "prompt_too_long" => LlmError::PromptTooLong,
        "assistant_unavailable" => LlmError::Unavailable,
        "model_load" => LlmError::ModelLoad(error),
        _ => LlmError::Worker(error),
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A worker that cannot load its model writes one error line and exits. The caller must
    /// see that error, not "it may have run out of memory".
    #[test]
    fn a_model_that_fails_to_load_is_reported_as_such() {
        if !crate::RUNTIME_AVAILABLE {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("temp dir");
        let exe = dir.path().join("fake-worker");
        std::fs::write(
            &exe,
            "#!/bin/sh\necho '{\"error\":\"the model file is missing\",\"code\":\"model_load\"}'\n",
        )
        .expect("write script");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let worker = WorkerHandle::spawn(&exe, &dir.path().join("none.gguf")).expect("spawn");
        std::thread::sleep(Duration::from_millis(300));
        let req = GenerateRequest {
            system: "s".into(),
            user: "u".into(),
            max_tokens: 4,
            temperature: 0.0,
            n_ctx: 512,
            keep_prefix: false,
        };
        let got = worker.generate(&req, &mut |_| {}, &AtomicBool::new(false));
        assert!(matches!(got, Err(LlmError::ModelLoad(_))), "{got:?}");
    }

    /// A worker shared between callers (the speed check, then the overnight run) says `ready`
    /// once: a second `wait_ready` must return at once instead of waiting for another line.
    #[test]
    fn wait_ready_twice_returns_at_once() {
        if !crate::RUNTIME_AVAILABLE {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("temp dir");
        let exe = dir.path().join("fake-worker");
        std::fs::write(
            &exe,
            "#!/bin/sh\necho '{\"ready\":true,\"ms\":42}'\nread line\n",
        )
        .expect("write script");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let worker = WorkerHandle::spawn(&exe, &dir.path().join("none.gguf")).expect("spawn");
        assert_eq!(
            worker.wait_ready(Duration::from_secs(10)).expect("ready"),
            42
        );
        let t = Instant::now();
        assert_eq!(
            worker.wait_ready(Duration::from_secs(10)).expect("again"),
            42
        );
        assert!(t.elapsed() < Duration::from_secs(1));
        worker.kill();
    }
}
