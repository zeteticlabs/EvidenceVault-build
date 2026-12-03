//! The worker process: `<app> --assistant-worker <model.gguf>`.
//!
//! It loads the model once, then serves generate requests read as JSON lines on stdin, one at a
//! time, streaming JSON lines to stdout (see [`crate::protocol`]). It never opens the vault: the
//! app passes the evidence text in. Killing the process frees the model and every scrap of text.

use std::io::Write;
use std::path::Path;

use crate::protocol::WorkerReply;

/// The hidden command-line flag that turns the app's own executable into the worker.
pub const WORKER_FLAG: &str = "--assistant-worker";

/// Whether this build carries the model runtime (Apple Silicon Macs and 64-bit Windows).
pub const RUNTIME_AVAILABLE: bool = cfg!(llm_runtime);

/// Whether the runtime uses the graphics chip (Metal on Macs). Windows builds run on the CPU
/// only: answers are slower there, so the app offers a smaller model setup.
pub const GPU_RUNTIME: bool = cfg!(all(llm_runtime, target_os = "macos"));

/// Whether this computer's processor can run the model code. On Windows the model code is built
/// for AVX2, FMA, F16C and BMI2 (every Intel chip since 2013 and AMD since 2015, but not budget
/// Celeron/Pentium Silver chips); the rest of the app runs on any 64-bit processor. Always true
/// on other targets.
pub fn processor_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
            && std::arch::is_x86_feature_detected!("bmi2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// Test-only switch for the CI smoke test: when this environment variable is `1`, the worker
/// also serves a model whose chat template is not Gemma 4 (a tiny model proves the runtime
/// loads and answers). The app never sets it and only ever passes catalog-verified files.
pub const ANY_MODEL_ENV: &str = "EVIDENCE_VAULT_WORKER_ANY_MODEL";

/// Prompt tokens are fed in batches of this size, with a cancel check between batches.
#[cfg_attr(not(llm_runtime), allow(dead_code))]
const BATCH: usize = 512;

/// Run the worker until stdin closes, then exit the process. Call this from `main` before any
/// UI starts when the first argument is [`WORKER_FLAG`].
pub fn run_worker(model_path: &Path) -> ! {
    if !processor_supported() {
        emit_error(
            "assistant_unavailable",
            "this processor is too old for the assistant",
        );
        std::process::exit(1);
    }
    let code = imp::run(model_path);
    std::process::exit(code)
}

/// Write one reply line. If the app has gone away, there is nobody to work for: exit.
fn emit(reply: &WorkerReply) {
    let Ok(line) = serde_json::to_string(reply) else {
        return;
    };
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

fn emit_error(code: &str, message: impl Into<String>) {
    emit(&WorkerReply::Error {
        error: message.into(),
        code: code.to_string(),
    });
}

/// Split off the longest valid UTF-8 prefix of `pending`, leaving an incomplete trailing
/// character (a token boundary inside a multi-byte character) for the next token.
#[cfg_attr(not(llm_runtime), allow(dead_code))]
fn take_utf8(pending: &mut Vec<u8>) -> String {
    match std::str::from_utf8(pending) {
        Ok(s) => {
            let s = s.to_string();
            pending.clear();
            s
        }
        Err(e) if e.error_len().is_none() => {
            let valid = e.valid_up_to();
            let rest = pending.split_off(valid);
            let s = String::from_utf8_lossy(pending).into_owned();
            *pending = rest;
            s
        }
        Err(_) => {
            let s = String::from_utf8_lossy(pending).into_owned();
            pending.clear();
            s
        }
    }
}

#[cfg(not(llm_runtime))]
mod imp {
    use std::path::Path;

    pub fn run(_model_path: &Path) -> i32 {
        super::emit_error(
            "assistant_unavailable",
            "The assistant is not available on this computer yet.",
        );
        1
    }
}

#[cfg(llm_runtime)]
mod imp {
    use std::io::BufRead;
    use std::num::NonZeroU32;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    use llama_cpp_2::context::LlamaContext;
    use llama_cpp_2::context::params::LlamaContextParams;
    use llama_cpp_2::llama_backend::LlamaBackend;
    use llama_cpp_2::llama_batch::LlamaBatch;
    use llama_cpp_2::model::LlamaModel;
    use llama_cpp_2::model::params::LlamaModelParams;
    use llama_cpp_2::sampling::LlamaSampler;
    use llama_cpp_2::token::LlamaToken;

    use super::{BATCH, emit, emit_error, take_utf8};
    use crate::protocol::{GenerateRequest, WorkerReply, WorkerRequest};

    pub fn run(model_path: &Path) -> i32 {
        let started = Instant::now();
        if !model_path.is_file() {
            emit_error("model_load", "the model file is missing");
            return 1;
        }
        let mut backend = match LlamaBackend::init() {
            Ok(b) => b,
            Err(e) => {
                emit_error("model_load", format!("could not start the runtime: {e}"));
                return 1;
            }
        };
        // llama.cpp logs would only clutter the app's stderr.
        backend.void_logs();
        // Macs: offload every layer to the GPU (Metal); llama.cpp caps this at the real layer
        // count. Windows: CPU only (no GPU backend is built in).
        let gpu_layers = if super::GPU_RUNTIME { 999 } else { 0 };
        let params = LlamaModelParams::default().with_n_gpu_layers(gpu_layers);
        let model = match LlamaModel::load_from_file(&backend, model_path, &params) {
            Ok(m) => m,
            Err(e) => {
                emit_error("model_load", format!("could not load the model: {e}"));
                return 1;
            }
        };
        let any_model = std::env::var(super::ANY_MODEL_ENV).is_ok_and(|v| v == "1");
        if !is_gemma4(&model) && !any_model {
            emit_error(
                "model_load",
                "this model file does not use the Gemma 4 chat format",
            );
            return 1;
        }
        emit(&WorkerReply::Ready {
            ready: true,
            ms: started.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
        });

        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<GenerateRequest>();
        let reader_cancel = Arc::clone(&cancel);
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<WorkerRequest>(&line) {
                    Ok(WorkerRequest::Generate(req)) => {
                        // Reset here, in stdin order, so a cancel sent after this request is kept.
                        reader_cancel.store(false, Ordering::SeqCst);
                        if tx.send(req).is_err() {
                            break;
                        }
                    }
                    Ok(WorkerRequest::Cancel) => reader_cancel.store(true, Ordering::SeqCst),
                    Err(e) => emit_error("bad_request", format!("bad request line: {e}")),
                }
            }
            // The app closed our stdin (or died): stop any running generation.
            reader_cancel.store(true, Ordering::SeqCst);
        });

        // The context of the last `keep_prefix` request, kept for the next one (section 2.7 of
        // docs/OVERNIGHT.md). Dropped after an error, a cancel, a different context size or a
        // request without `keep_prefix`; the whole process (and so the cache) ends on lock.
        let mut cache: Option<Cache<'_>> = None;
        while let Ok(req) = rx.recv() {
            match generate(&backend, &model, &req, &cancel, &mut cache) {
                Ok(done) => emit(&done),
                Err((code, msg)) => emit_error(code, msg),
            }
        }
        0
    }

    /// A context whose KV cache holds `tokens` (the last prompt and the answer tokens decoded
    /// after it), at context size `n_ctx`.
    struct Cache<'m> {
        ctx: LlamaContext<'m>,
        n_ctx: u32,
        tokens: Vec<LlamaToken>,
    }

    /// True when the model's own embedded chat template is the Gemma 4 one (`<|turn>` markers).
    fn is_gemma4(model: &LlamaModel) -> bool {
        model
            .chat_template(None)
            .ok()
            .and_then(|t| t.to_str().ok().map(|s| s.contains("<|turn>")))
            .unwrap_or(false)
    }

    /// Build the prompt exactly as the model's Gemma 4 template renders a system + user message
    /// with thinking off and the generation prompt added:
    /// `<bos><|turn>system\n{system}<turn|>\n<|turn>user\n{user}<turn|>\n<|turn>model\n`.
    ///
    /// The template markers are tokenized as special tokens; the system and user text are
    /// tokenized as plain text, so evidence that happens to contain "<turn|>" stays text.
    pub(super) fn prompt_tokens(model: &LlamaModel, system: &str, user: &str) -> Vec<LlamaToken> {
        let vocab = model.vocab();
        let special = |s: &str| vocab.tokenize(s.as_bytes(), false, true);
        let plain = |s: &str| vocab.tokenize(s.as_bytes(), false, false);
        let mut toks = Vec::new();
        if vocab.should_add_bos() {
            toks.push(vocab.bos());
        }
        let system = system.trim();
        if !system.is_empty() {
            toks.extend(special("<|turn>system\n"));
            toks.extend(plain(system));
            toks.extend(special("<turn|>\n"));
        }
        toks.extend(special("<|turn>user\n"));
        toks.extend(plain(user.trim()));
        toks.extend(special("<turn|>\n<|turn>model\n"));
        toks
    }

    /// Threads for CPU-only inference: about one per physical core (logical cores / 2, at least
    /// 4 when there are that many), capped at 16.
    fn cpu_threads() -> i32 {
        let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
        let threads = logical.div_ceil(2).max(logical.min(4)).min(16);
        i32::try_from(threads).unwrap_or(4)
    }

    fn ms_since(t: Instant) -> u64 {
        t.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
    }

    type GenError = (&'static str, String);

    /// How many leading tokens two token lists share.
    fn common_prefix(a: &[LlamaToken], b: &[LlamaToken]) -> usize {
        a.iter().zip(b).take_while(|(x, y)| x == y).count()
    }

    fn new_context<'m>(
        backend: &LlamaBackend,
        model: &'m LlamaModel,
        n_ctx: u32,
        keep_prefix: bool,
    ) -> Result<LlamaContext<'m>, GenError> {
        let mut ctx_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(n_ctx))
            .with_n_batch(BATCH as u32)
            .with_n_ubatch(BATCH as u32);
        if keep_prefix {
            // Gemma's sliding-window layers must keep their whole cache, or removing the end
            // of a cached prompt (to read a new tail) fails.
            ctx_params = ctx_params.with_swa_full(true);
        }
        if !super::GPU_RUNTIME {
            let threads = cpu_threads();
            ctx_params = ctx_params
                .with_n_threads(threads)
                .with_n_threads_batch(threads);
        }
        model
            .new_context(backend, ctx_params)
            .map_err(|e| ("context", format!("could not create a context: {e}")))
    }

    fn generate<'m>(
        backend: &LlamaBackend,
        model: &'m LlamaModel,
        req: &GenerateRequest,
        cancel: &AtomicBool,
        cache: &mut Option<Cache<'m>>,
    ) -> Result<WorkerReply, GenError> {
        let vocab = model.vocab();
        let train = model.n_ctx_train().max(512);
        let n_ctx = req.n_ctx.clamp(512, train);
        let max_new = req.max_tokens.max(1);
        let tokens = prompt_tokens(model, &req.system, &req.user);
        let prompt_len = tokens.len();
        // Whatever happens below, the old cache is only reused by this request.
        let previous = cache.take();
        if prompt_len == 0 || prompt_len + max_new as usize > n_ctx as usize {
            return Err((
                "prompt_too_long",
                format!("prompt {prompt_len} + answer {max_new} tokens exceeds context {n_ctx}"),
            ));
        }

        // Reuse the cached tokens up to the first one that differs (always reading at least the
        // last prompt token, whose logits start the answer).
        let (mut ctx, mut keep) = match previous {
            Some(c) if req.keep_prefix && c.n_ctx == n_ctx => {
                let keep = common_prefix(&c.tokens, &tokens).min(prompt_len - 1);
                (c.ctx, keep)
            }
            _ => (new_context(backend, model, n_ctx, req.keep_prefix)?, 0),
        };
        if keep == 0 {
            ctx.clear_kv_cache();
        } else if !matches!(
            ctx.clear_kv_cache_seq(Some(0), Some(keep as u32), None),
            Ok(true)
        ) {
            ctx.clear_kv_cache();
            keep = 0;
        }
        let cached_tokens = keep as u32;

        let cancelled = |tokens: u32, ms: u64, prompt_ms: u64| WorkerReply::Done {
            done: true,
            tokens,
            ms,
            prompt_tokens: prompt_len as u32,
            prompt_ms,
            cancelled: true,
            cached_tokens,
        };

        // Feed the rest of the prompt in batches; only the very last prompt token needs logits.
        let started = Instant::now();
        let mut batch = LlamaBatch::new(BATCH, 1);
        let last = prompt_len - 1;
        for (ci, chunk) in tokens[keep..].chunks(BATCH).enumerate() {
            if cancel.load(Ordering::SeqCst) {
                return Ok(cancelled(0, 0, ms_since(started)));
            }
            batch.clear();
            for (j, tok) in chunk.iter().enumerate() {
                let pos = keep + ci * BATCH + j;
                batch
                    .add(*tok, pos as i32, &[0], pos == last)
                    .map_err(|e| ("decode", e.to_string()))?;
            }
            ctx.decode(&mut batch)
                .map_err(|e| ("decode", format!("prompt decode failed: {e}")))?;
        }
        // Decoding can run ahead on the GPU: wait for it so the prompt timing is honest.
        ctx.synchronize();
        let prompt_ms = ms_since(started);

        let mut sampler = if req.temperature <= 0.0 {
            LlamaSampler::greedy()
        } else {
            LlamaSampler::chain_simple([
                LlamaSampler::top_k(64),
                LlamaSampler::top_p(0.95, 1),
                LlamaSampler::temp(req.temperature),
                LlamaSampler::dist(1234),
            ])
        };

        let gen_started = Instant::now();
        let mut in_cache = tokens.clone();
        let mut pos = prompt_len;
        let mut produced: u32 = 0;
        let mut pending: Vec<u8> = Vec::new();
        while produced < max_new {
            if cancel.load(Ordering::SeqCst) {
                return Ok(cancelled(produced, ms_since(gen_started), prompt_ms));
            }
            let tok = sampler.sample(&ctx, batch.n_tokens() - 1);
            if vocab.is_eog(tok) {
                break;
            }
            produced += 1;
            if vocab.is_control(tok) {
                // End or start of a turn means the answer is over; other control tokens
                // (e.g. an empty thought channel) are not part of the answer text.
                let text = vocab.token_to_piece(tok, true, None);
                if text == b"<turn|>" || text == b"<|turn>" {
                    break;
                }
            } else {
                pending.extend(vocab.token_to_piece(tok, false, None));
                let text = take_utf8(&mut pending);
                if !text.is_empty() {
                    emit(&WorkerReply::Token { token: text });
                }
            }
            batch.clear();
            batch
                .add(tok, pos as i32, &[0], true)
                .map_err(|e| ("decode", e.to_string()))?;
            pos += 1;
            ctx.decode(&mut batch)
                .map_err(|e| ("decode", format!("decode failed: {e}")))?;
            in_cache.push(tok);
        }
        if !pending.is_empty() {
            emit(&WorkerReply::Token {
                token: String::from_utf8_lossy(&pending).into_owned(),
            });
        }
        if req.keep_prefix {
            *cache = Some(Cache {
                ctx,
                n_ctx,
                tokens: in_cache,
            });
        }
        Ok(WorkerReply::Done {
            done: true,
            tokens: produced,
            ms: ms_since(gen_started),
            prompt_tokens: prompt_len as u32,
            prompt_ms,
            cancelled: false,
            cached_tokens,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::take_utf8;

    #[test]
    fn utf8_split_across_tokens_is_held_back() {
        let bytes = "é!".as_bytes();
        let mut pending = vec![bytes[0]];
        assert_eq!(take_utf8(&mut pending), "");
        pending.extend(&bytes[1..]);
        assert_eq!(take_utf8(&mut pending), "é!");
        assert!(pending.is_empty());
        let mut bad = vec![b'a', 0xff, b'b'];
        assert_eq!(take_utf8(&mut bad), "a\u{fffd}b");
    }
}
