//! Shared data model, hashing helpers, and the encrypted case vault.
//!
//! - [`model`]: the types every crate exchanges.
//! - [`hash`]: SHA-256 helpers.
//! - [`Vault`]: the encrypted, folder-based case vault (SQLCipher + encrypted blobs +
//!   hash-chained audit log): messages, documents, the unified timeline, exhibit selection,
//!   machine transcripts of audio attachments ([`Transcript`]), the overnight review's runs,
//!   derived rows and pattern decisions ([`ReviewRun`], [`UnitSave`]).
//! - [`snapshot_sqlite`]: copy a live SQLite database out before opening it.

mod audit;
mod blobs;
mod config;
mod crypto;
mod documents;
mod error;
mod exhibit;
pub mod hash;
pub mod model;
mod people;
mod query;
mod recordings;
mod review;
mod schema;
mod snapshot;
mod timefmt;
mod timeline;
mod transcripts;
mod vault;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_people;
#[cfg(test)]
mod tests_phase2;
#[cfg(test)]
mod tests_recordings;
#[cfg(test)]
mod tests_review;
#[cfg(test)]
mod tests_transcripts;

pub use audit::{AuditEvent, GENESIS_HASH};
pub use blobs::{BLOB_MAX_BYTES, BlobReader, WHOLE_READ_MAX_BYTES};
pub use config::{
    BLOBS_DIR, FORMAT_NAME, FORMAT_VERSION, KdfConfig, VAULT_DB, VAULT_JSON, VaultConfig,
};
pub use crypto::KdfParams;
pub use documents::{DocImportItem, DocImportSummary, DocumentDates, DocumentQuery};
pub use error::{Result as VaultResult, VaultError};
pub use exhibit::{
    CaseOverview, EXHIBIT_CONTEXT_MAX, ExhibitSelection, KindCount, RecordSummary, SelectedMessage,
    SelectionRole, TagCount,
};
pub use model::*;
pub use people::{
    CASE_PERSON_PREFIX, CasePerson, NameSince, PERSON_NAME_MAX_CHARS, PersonNameProblem,
    check_person_name, is_case_person_key, same_person_name, tidy_person_name,
};
pub use query::{MessageQuery, fts5_query_from_user};
pub use recordings::{
    LabelledTurn, NewRecording, Recording, RecordingImportSummary, RecordingOrigin, RecordingTurns,
    SeparatedVoice, SeparationIds, SeparationMeta, SpeakerChoice, SpeakerDecision,
    SpeakerSeparation, SpeakerTurn, VoicePrint, VoiceSpan, resolve_turn_id, time_source_words,
};
pub use review::{
    AudioNote, CandidateDecision, DocumentNeedingText, DocumentTextRow, PatternCandidateRow,
    ReviewAnswerRow, ReviewMessage, ReviewMonthRow, ReviewRow, ReviewRun, ReviewUnit, UnitSave,
    UnitState,
};
pub use secrecy::{ExposeSecret, SecretString};
pub use snapshot::snapshot_sqlite;
pub use timeline::{
    CONTEXT_MAX, ContextWindow, ItemKind, PageDirection, TIMELINE_DEFAULT_LIMIT,
    TIMELINE_MAX_LIMIT, TIMELINE_PREVIEW_CHARS, TimelineItem, TimelinePage, TimelineQuery,
    timeline_cursor_at, timeline_cursor_undated,
};
pub use transcripts::{
    AUDIO_EXTENSIONS, AUDIO_UTIS, AudioAttachment, TRANSCRIPT_INCOMPLETE_NOTICE, TRANSCRIPT_NOTICE,
    Transcript, TranscriptSegment,
};
pub use vault::{
    AttachmentBytes, DestroyReport, ImportNote, ImportSummary, Note, TAG_PRESETS, Vault,
    VerifyReport,
};
