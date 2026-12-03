//! Offline transcription of audio attachments (WhatsApp voice notes, iMessage audio messages,
//! Voice Memos, MP3/WAV/AAC files) on this computer.
//!
//! - [`CATALOG`] / [`PARAKEET_V3_INT8`]: the pinned speech model (NVIDIA Parakeet TDT 0.6B v3,
//!   int8, CC-BY-4.0; English, Spanish and 23 more European languages), its files, sizes and
//!   SHA-256 fingerprints, licence and attribution.
//! - [`download_model`] / [`import_model`]: get the model (the only network access, started
//!   by the user; pinned HTTPS URLs, resumable, SHA-256 checked) or copy it from a folder.
//! - [`decode`]: any supported audio file or bytes to 16 kHz mono samples (pure Rust).
//! - [`Transcriber`]: runs the model with sherpa-onnx in this process and returns a
//!   [`vault_core::Transcript`]; [`TranscribeTask`] does it on a worker thread with a cancel flag.
//!
//! The crate never writes next to the audio it reads; transcripts are new data the caller
//! stores with `Vault::save_transcript`.

mod audio;
mod catalog;
mod diarize;
mod download;
mod engine;
pub mod speakers;

pub use audio::{
    Audio, AudioCodec, AudioInput, MAX_DURATION_SECS, SAMPLE_RATE, decode, decode_bytes,
    decode_file, decode_window, decode_window_reader, probe_codec, wav_bytes,
};
pub use catalog::{
    CATALOG, ModelFile, ModelSpec, PARAKEET_V3_INT8, SPEAKER_MODELS, SpeakerModelSpec, find_model,
};
pub use diarize::{
    CLUSTER_THRESHOLD, Diarization, Diarizer, MERGE_COSINE, MIN_DURATION_OFF, MIN_DURATION_ON,
    diarization_config,
};
pub use download::{
    download_file, download_model, download_speaker_models, folder_has_speaker_models,
    import_model, import_speaker_models, model_dir, model_present, speaker_models_dir,
    speaker_models_present,
};
pub use engine::{TranscribeTask, Transcriber, engine_name};
pub use speakers::Word;
pub use vault_core::{Transcript, TranscriptSegment};

/// Everything that can go wrong in this crate. `code()` gives a stable short code for the UI.
#[derive(Debug, thiserror::Error)]
pub enum TranscribeError {
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Decode(String),
    #[error("the recording is longer than {0} minutes")]
    TooLong(u64),
    #[error("the speech model is not on this computer yet")]
    ModelMissing,
    #[error("{0}")]
    ModelLoad(String),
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
}

impl TranscribeError {
    /// Stable machine code, for `{code, message}` errors over IPC.
    pub fn code(&self) -> &'static str {
        match self {
            TranscribeError::Unsupported(_) => "unsupported_audio",
            TranscribeError::Decode(_) => "decode",
            TranscribeError::TooLong(_) => "too_long",
            TranscribeError::ModelMissing => "model_missing",
            TranscribeError::ModelLoad(_) => "model_load",
            TranscribeError::Network(_) => "network",
            TranscribeError::Cancelled => "cancelled",
            TranscribeError::HashMismatch => "hash_mismatch",
            TranscribeError::Io(_) => "io",
        }
    }
}

pub type Result<T> = std::result::Result<T, TranscribeError>;

#[cfg(test)]
mod tests;
