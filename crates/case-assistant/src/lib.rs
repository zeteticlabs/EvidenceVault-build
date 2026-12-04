//! Pure logic for the optional on-device Records Helper (docs/AI-ASSISTANT.md).
//!
//! - [`catalog`]: the pinned model files and which one this computer can run.
//! - [`retrieval`]: picks the case items (and code-computed facts) sent to the model.
//! - [`prompt`]: the system prompt and the starter questions.
//! - [`verify`]: checks an answer against the items before it is shown.
//! - [`speakers`]: who a sentence says spoke, for recorded-conversation lines (shared with
//!   the overnight check).
//!
//! Nothing here runs a model or touches the network.

pub mod catalog;
mod facts;
pub mod labels;
pub mod prompt;
pub mod retrieval;
pub mod safety;
pub mod speakers;
pub mod verify;

pub use catalog::{
    CATALOG, CPU_EVIDENCE_TOKENS, CPU_SLOW_NOTE, ModelSpec, Runtime, TierChoice, is_apple_silicon,
    spec, spec_by_sha256, tier_for, total_memory_bytes, total_memory_gib,
};
pub use labels::{NAME_IS_A_LABEL, labels_a_person, name_labels_a_person};
pub use prompt::{APP_NAME, SAFETY_BLOCK, Starter, items_block, starter, starters, system_prompt};
pub use retrieval::{
    AskInput, Evidence, EvidenceItem, EvidenceKind, RECORDING_LABEL, VOICE_NOTE_LABEL, gather,
    voice_name, voice_note_transcripts,
};
pub use verify::{Verified, verify};

#[cfg(test)]
mod tests;
