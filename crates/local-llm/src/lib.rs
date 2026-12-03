//! Local model runtime and pinned model download for the case assistant.
//!
//! This crate knows nothing about the vault. It offers:
//! - [`CATALOG`]: the pinned model files (URL, size, SHA-256).
//! - [`download`] / [`import`]: fetch or copy a model file, verified by size and SHA-256.
//! - [`run_worker`]: the child-process side (`<app> --assistant-worker <model>`), which loads the
//!   model with llama.cpp and answers JSON-line requests on stdin.
//! - [`WorkerHandle`]: the app side, which spawns that child and streams tokens back.
//!
//! The runtime exists on Apple Silicon Macs (Metal) and 64-bit Windows (CPU only)
//! ([`RUNTIME_AVAILABLE`], [`GPU_RUNTIME`]). Elsewhere the crate still builds; the worker answers
//! every request with an "unavailable" error.

mod catalog;
mod client;
mod download;
mod protocol;
mod worker;

pub use catalog::{CATALOG, ModelSpec, find_model, total_memory_bytes};
pub use client::{GenStats, WorkerHandle};
pub use download::{download, import};
pub use protocol::{GenerateRequest, WorkerReply, WorkerRequest};
pub use worker::{
    ANY_MODEL_ENV, GPU_RUNTIME, RUNTIME_AVAILABLE, WORKER_FLAG, processor_supported, run_worker,
};

/// Everything that can go wrong in this crate. `code()` gives a stable short code for the UI.
#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("the assistant is not available on this computer yet")]
    Unavailable,
    #[error("download failed: {0}")]
    Network(String),
    #[error("cancelled")]
    Cancelled,
    #[error(
        "the file is not one of the supported model files (size or fingerprint does not match)"
    )]
    HashMismatch,
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("the assistant stopped unexpectedly: {0}")]
    WorkerDied(String),
    #[error("the assistant reported an error: {0}")]
    Worker(String),
    #[error("the question and evidence are too long for this model")]
    PromptTooLong,
    #[error("the model file could not be loaded: {0}")]
    ModelLoad(String),
}

impl LlmError {
    /// Stable machine code, for `{code, message}` errors over IPC.
    pub fn code(&self) -> &'static str {
        match self {
            LlmError::Unavailable => "assistant_unavailable",
            LlmError::Network(_) => "network",
            LlmError::Cancelled => "cancelled",
            LlmError::HashMismatch => "hash_mismatch",
            LlmError::Io(_) => "io",
            LlmError::WorkerDied(_) => "worker_died",
            LlmError::Worker(_) => "worker",
            LlmError::PromptTooLong => "prompt_too_long",
            LlmError::ModelLoad(_) => "model_load",
        }
    }
}

pub type Result<T> = std::result::Result<T, LlmError>;
