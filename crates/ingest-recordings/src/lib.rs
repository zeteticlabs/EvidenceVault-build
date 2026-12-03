//! Recordings for the case: Voice Memos inside an iPhone backup (plain or encrypted) and audio
//! files she picks on this computer, each with its recorded time, where that time came from,
//! and its length when the file's header says it. No model, no network; nothing here decodes
//! sound. Sources are only read: backup files are copied to the work folder first.
//!
//! - [`find_voice_memos`] / [`extract_voice_memo`]: Voice Memos in a backup (iLEAPP's
//!   `voice_memos` artifact paths, `CloudRecordings.db` and `Recordings.db`).
//! - [`scan_paths`] / [`file_facts`]: files and folders she chose.
//! - [`recorded_time`], [`mp4_creation_time`], [`time_from_file_name`],
//!   [`header_duration_ms`]: the pieces, pure.

mod header;
mod scan;
mod time;
mod voicememos;

use chrono::{DateTime, Utc};

pub use header::{header_duration_ms, mp4_creation_time, tag_time};
pub use scan::{
    CandidateFile, FileFacts, MAX_FILES, SkippedPath, file_facts, probe_bytes, scan_paths,
};
pub use time::{core_data_time, recorded_time, time_from_file_name};
pub use vault_core::{BLOB_MAX_BYTES, WHOLE_READ_MAX_BYTES};
pub use voicememos::{
    FoundVoiceMemo, VOICE_MEMOS_DOMAIN, VoiceMemosFound, extract_voice_memo, find_voice_memos,
};

/// Extensions of the files offered as recordings (case insensitive).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "m4a", "mp3", "wav", "aac", "caf", "aiff", "aif", "flac", "opus", "ogg", "qta",
];

/// Two time sources further apart than this (seconds) make the time need a check.
pub const TIME_DISAGREE_SECS: i64 = 300;

/// Where a recording's time came from. Stored as [`TimeSource::as_str`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TimeSource {
    /// `ZDATE` of the Voice Memos database.
    VoiceMemosDb,
    /// MP4/M4A/MOV/QTA `moov/mvhd` creation time.
    Mp4Header,
    /// A date with a time of day in the file's details (ID3, Vorbis comment, RIFF, BWF).
    Tag,
    /// Read from the file name, in the case time zone.
    FileName,
    /// The file's modified time on this computer.
    FileModified,
    Unknown,
}

impl TimeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            TimeSource::VoiceMemosDb => "VoiceMemosDb",
            TimeSource::Mp4Header => "Mp4Header",
            TimeSource::Tag => "Tag",
            TimeSource::FileName => "FileName",
            TimeSource::FileModified => "FileModified",
            TimeSource::Unknown => "Unknown",
        }
    }

    /// Her words for this source (section 1.5), same as `vault_core::time_source_words`.
    pub fn words(self) -> &'static str {
        vault_core::time_source_words(self.as_str())
    }
}

/// A recording's time as read, and how sure it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedTime {
    pub utc: Option<DateTime<Utc>>,
    pub source: TimeSource,
    /// Her words, e.g. "Time read from the file name".
    pub note: Option<String>,
    /// true for FileModified and Unknown, and whenever two sources disagree.
    pub needs_check: bool,
}

/// What can go wrong reading recordings.
#[derive(Debug, thiserror::Error)]
pub enum RecordingsError {
    #[error(transparent)]
    Backup(#[from] ios_backup::BackupError),
    #[error("the Voice Memos list could not be read: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, RecordingsError>;

#[cfg(test)]
mod tests;
