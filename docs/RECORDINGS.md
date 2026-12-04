# Recorded conversations: implementation contract

Recordings she made of talks with the other parent (iPhone Voice Memos, or any audio file she
has) come into the case, are listened to and split by voice on her computer, and become
evidence the timeline, Ask, the overnight review, Patterns and exhibits can use. Everything runs
on Windows with the sherpa-onnx static library the app already links. Nothing leaves the
computer.

Two builders work in parallel from `main` at the commit that adds this file: **BACKEND** (Rust)
and **UI** (TypeScript, against the mock). Every name, field, command and event below is
binding. A builder who must change a shape adds a dated entry under "Contract changes" at the
end of this file in the same commit, and the other builder follows it.

Binding for both: `docs/GUIDED-FLOW.md` (she always knows what she is doing, what the app is
doing, what comes next), `docs/CONTRACT.md`, `docs/OVERNIGHT.md`, `docs/AI-ASSISTANT.md`.
Fictional people only (Alex Example, Jordan Sample, Sam and Riley). No legal advice; no labels
of people; describe and cite only.

## 0. Rules for working on the owner's Mac (beat everything else)

- **Never run speech, speaker separation, embedding, LLM or any ONNX model on the Mac.** No
  benchmarks, sweeps, evaluations or long audio locally. Models run only on the Windows CI
  runners of the public build copy (section 9).
- Local commands only throttled, on the efficiency cores: prefix every cargo/npm/node command
  with `taskpolicy -b`, give cargo `-j 2`, and use
  `CARGO_TARGET_DIR=<repo>/target-desktop`.
- Only light checks locally: `cargo check|clippy|test -j 2 -p <crate you touched>` (never the
  whole workspace, never `cargo build --release`, never `tauri build`); UI: `taskpolicy -b npm
  run test`, `npm run build`, `npm run contrast`. Never two heavy commands at once.
- If `uptime` shows a load above about 16, stop what you started and wait.
- Heavy verification: commit, push private `main`, then from the repo root run
  `scripts/publish-build-copy.sh <an empty scratch folder>` and watch with
  `gh run watch <id> -R zeteticlabs/EvidenceVault-build`; read failures with
  `gh run view <id> -R zeteticlabs/EvidenceVault-build --log-failed`. The private repo's own
  Actions are blocked by billing; ignore them.
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## 1. What she sees (both builders)

### 1.1 Step 1 of the path

`PathStepId::Messages` keeps its id; its label becomes **"Bring in your messages and
recordings"** (sidebar, Case home Next button, `CasePath` detail). It is Done when the case
holds at least one message OR one recording. Detail: "8,900 messages, 6 recordings".

The step 1 screen (`BringInMessages.tsx`) shows two cards, one above the other:

1. **Messages** (as today).
2. **Recordings** (new). Title "Recordings of conversations". One sentence: "Bring in talks
   you recorded, for example with Voice Memos on your iPhone." Two ways in:
   - **From your phone backup**: shown once a backup is open in card 1 and it holds Voice
     Memos: "Voice Memos in this backup: 6 recordings" with a checklist (title, date and time,
     length; all ticked) that joins the same import as the chosen messages (one JobCard).
     When a backup is open and none are found, the card says the three lines of section 1.3.
   - **Add recording files** (secondary button; also accepts a dropped folder or files):
     a file picker for `.m4a .mp3 .wav .aac .caf .aiff .aif .flac .opus .ogg .qta` and a
     "Choose a folder" link. Its own JobCard.
   - The consent note (`CONSENT_NOTE`, one string shared by every place it shows), always
     visible under the two ways, small, never blocking, no checkbox: **"Some states require
     everyone in a conversation to agree to being recorded. Ask a lawyer or legal aid office
     before you use or share a recording."** It is shown again (once) in the JobCard's after
     state of any import that brought in recordings, and under the Recordings list of "Make an
     exhibit" whenever that list holds at least one chosen recording (section 7, item 8),
     because that is where a recording is used, often weeks after import.

### 1.1a The first window (`FirstLaunch.tsx`, UI, ships with this feature, not before)

The first window must say the app takes recordings, or she concludes Voice Memos are not
supported:

- Headline: **"Your messages, recordings and documents, ready for your lawyer"**.
- Lede: "This app copies messages and recordings from your own iPhone backup, and the documents
  and recording files you choose, into a locked case on this computer, then turns what you pick
  into numbered PDF exhibits with a record that they weren't changed."
- One short line under the lede: "Voice Memos come from the same iPhone backup, or you can add
  recording files."
- "Stays on this computer" says "voice-note and recording listening" where it names helpers.
- The "I understand" button stays pinned in view at 1366x768 (the `welcome-actions` footer,
  added 2026-12-03): the extra line must not push it below the fold. vitest: the headline and
  the Voice Memos line are present.

### 1.2 JobCards (shared `components/JobCard.tsx`, OVERNIGHT.md 1.4)

- **Add recording files.** Before: "Copy 4 recordings into your case file. Nothing is changed
  or deleted on this computer. About 1 minute." During: "Copying recording 2 of 4:
  Kitchen talk.m4a". After: "4 recordings added (1 was already in your case)." Needs you:
  "2 recordings had no saved time, so we used the file's date on this computer: check the
  time" (button opens the time field, section 1.5). Next: "Listen to them now" (runs
  `recordings_listen`) or "They will be listened to in the overnight review".
- **Import from a backup** (existing card): during adds "Copying Voice Memos: 3 of 6"; after
  adds "6 recordings".
- **Listen now** (`recordings_listen`; optional, the overnight stage does the same): before
  "Listen to 6 recordings (2 hours 10 minutes of sound) and tell the voices apart. About 25 to
  40 minutes on this computer. Plugged in; nothing leaves this computer." During: "Listening
  to recording 3 of 6 (Kitchen talk, 42 min)" then "Telling the voices apart in recording 3
  of 6". After: "6 recordings listened to." Needs you: "Who is speaking? 6 recordings
  need you" (opens section 1.4).
  When any chosen recording already has her "Who is speaking?" choices and would be listened to
  again (a new speech model, or its separation no longer matches its transcript, section 3),
  the before state adds one line: **"Listening again to 2 recordings clears your choices of
  who is speaking in them. You will be asked again."** The overnight card's before state says
  the same line when its plan holds such recordings.

### 1.3 Errors and empty states (three lines each, GUIDED-FLOW 6)

| Case | Line 1 | Line 2 | Button |
|---|---|---|---|
| Backup has no Voice Memos at all | "No Voice Memos recordings are in this phone backup." | "Recordings kept in iCloud are not in the phone backup. Your case is safe." | "Add recording files" (+ fold "How to get them from your iPhone": Voice Memos, choose a recording, Share, Save to Files, then copy it to this computer, or email it to yourself) |
| Listed but sound not in backup | "4 recordings are listed on the phone, but their sound is not in this backup." | "They are probably kept only in iCloud. Everything else came in." | "Add recording files" |
| A file is not audio / cannot be read | "Kitchen talk.m4a could not be read as a recording." | "Your other recordings and your case are safe." | "Choose another file" |
| Listening failed for one recording | "Recording 3 could not be listened to." | "The recording itself is safe in your case and you can still play it." | "Try again" |
| Speaker files missing | "The files that tell voices apart are not on this computer yet (36 MB)." | "Transcripts still work; voices are not separated until they are here." | "Get them" |
| Over 3 hours | "This recording is longer than 3 hours, so it cannot be listened to." | "It is safe in your case; you can play it and put it in an exhibit." | "Play it" |

Codes stay in a "Details" fold.

### 1.4 "Who is speaking?" (one card per recording)

Shown after listening: on Case home ("Who is speaking? 3 recordings need you"), in the morning
review, and at the top of the recording's page. One card per recording:

- Title: "Who is speaking in Kitchen talk (March 14, 2025, 42 min)?"
- One sentence: "The computer heard 2 voices. Play each one and tell us who it is."
- One row per voice ("Voice 1", "Voice 2", in order of first appearance): a play button for
  its clip (about 8 s, section 4.5; "Play another bit" plays its next clip), how much it
  speaks ("speaks for 18 min"), and four choices: **Me**, **<the person in the case>**
  (one button per person she named herself, then per person the case holds messages with, the
  most messages first, at most 3, then **"A person in the case..."**, always shown: a name
  field, "Add <name>", and the other people in the case; see the 2026-12-03 changes "A person in
  the case" and its review fixes), **Someone else** (optional name field), **Not sure**.
- A suggestion from earlier confirmations (section 4.6) shows as "Looks like you. Right?" or
  "Looks like Alex Example. Right?" with **Yes** and **No** (shows the four choices). Never
  pre-selected without her tap. Because a suggestion is a machine guess that ends up in an
  exhibit under her name, **Yes stays off until that voice's clip has played at least once**
  in this card (any clip of that voice, to its end or for at least 3 s); until then the button
  reads **"Play to check"** and plays the clip. After it plays, Yes reads "Yes, that's
  you" / "Yes, that's Alex Example" and confirms with one tap (`via_suggestion = true`). The
  plain choices (Me, a person, Someone else, Not sure) stay available without playing.
- When every voice has a choice: "Done. Voice labels are machine-separated, confirmed by you."
  Each choice has Undo until she leaves the card, and can be changed later on the recording
  page.
- More than 4 voices: the 4 who speak most show first, the rest behind "Show 3 more voices".

### 1.5 The recording on the timeline and its page

- Timeline item (new kind "Recordings" in the filter): microphone icon, title, recorded date
  and time in the case zone, length ("42 min"), "Voice Memos" or "Added from a file", and
  "Listened to" / "Not listened to yet" / "Who is speaking? needed".
- A time that came from the file's date on this computer shows "Time from the file's date on
  this computer: check it" with an Edit link. A time from a file name shows "Time read from
  the file name". The words for every source (`time_source_words`, shared by the timeline, the
  PDF and chronology rows, section 5.3): VoiceMemosDb "Time from Voice Memos", Mp4Header "Time
  from the recording file", Tag "Time from the file's details", FileName "Time read from the
  file name", FileModified "Time from the file's date on this computer", Unknown "No recorded
  time". When `needs_check` is true and she has not set or confirmed the time, the line adds
  ": check it" with the Edit link, and the editor also offers **"This time is right"**
  (confirms without changing it; audited like a correction, section 3). When two sources
  disagree (section 2.2) the line names both: "Time from the recording file. The file name
  says March 12, 2025, 9:40 AM: check it". Editing opens a date-time field ("When was this recorded?"); saving shows
  "Time set by you. The file said March 14, 2025, 6:02 PM." The original stays stored.
- Recording page: a player (play/pause, a scrubber, the time, 10 s back), then the
  transcript as turns: `Alex Example  12:04  "text"`. Clicking a turn's time plays from that
  second. A line above the turns, always: **"Machine-made transcript and speaker labels:
  check them against the audio."** plus `Transcript::notice()`. Unconfirmed voices show as
  "Voice 2 (not confirmed)"; confirmed ones carry a small "confirmed by you" chip.
- Search hits inside a recording say "matched in a machine transcript" and open the page
  at that turn.

## 2. Ways in (BACKEND)

### 2.1 Voice Memos inside the iPhone backup

Verified against iLEAPP `scripts/artifacts/voiceRecordings.py` (artifact `voice_memos`, last
updated 2026-07-31; it matches `*/Recordings/*Recordings.db*`, `*/Recordings/*.m4a`,
`*/Recordings/*.qta`) and the Voice Memos entitlement `group.com.apple.VoiceMemos.shared`.
Look in these backup domains (`Backup::domains()`, then `Backup::list(domain, prefix)`):

| Domain | Prefix |
|---|---|
| `AppDomainGroup-group.com.apple.VoiceMemos.shared` | `Recordings/` |
| `MediaDomain` | `Media/Recordings/` |
| any other domain whose name contains `VoiceMemos` (defensive) | `Recordings/` |

In **every** listed domain look for both databases, `CloudRecordings.db` and `Recordings.db`
(as iLEAPP's `*Recordings.db*` pattern does): iOS 13 and 14 keep `CloudRecordings.db` under
`MediaDomain` `Media/Recordings/`. When a domain holds both, read `CloudRecordings.db` and use
`Recordings.db` only for files it does not list. Tests: a testkit backup with
`CloudRecordings.db` under `MediaDomain` (titles, `ZEVICTIONDATE` and `listed_not_in_backup`
all read from it), and one with only `Recordings.db` there.

Audio files: every entry under the prefix ending `.m4a`, `.qta`, `.wav`, `.caf` (case
insensitive), not inside a `.composition` folder's helper files other than its `.m4a`.

Database rows (copy the db and any `-wal`/`-shm` to the work folder first; read-only; read
only the columns that exist, via `PRAGMA table_info`, the way iLEAPP's `null_absent_columns`
does):

- `CloudRecordings.db`: table `ZCLOUDRECORDING`; `Recordings.db`: table `ZRECORDING`.
- `ZDATE`: Core Data time, seconds since 2001-01-01 00:00:00 UTC (REAL) -> `recorded_utc`.
- `ZDURATION`: seconds (REAL) -> `duration_ms`.
- Title, first non-empty of: `ZCUSTOMLABEL`, `ZENCRYPTEDTITLE`, `ZCUSTOMLABELFORSORTING`.
- `ZPATH`: the audio's path; match it to a backup entry by its last path component (case
  insensitive). A row with no `ZPATH`, or whose file is not in the backup, counts as
  "listed but not in this backup" (section 1.3).
- `ZUNIQUEID` when present (kept in the stored row JSON), `ZEVICTIONDATE` when present and not
  null: the recording is in the phone's Recently Deleted; still offered, with the note
  "In Recently Deleted on the phone".
- The whole row is stored as JSON (`source_row_json`) with the recording; the db file's
  SHA-256 (and its decrypted form for encrypted backups) goes into the import's
  `ExtractionRecord.source_files`.

Time order of preference for a backup recording: `ZDATE` -> MP4 `mvhd` creation time ->
file name -> none. Audio files with no database row are still offered (title = file name).
None found anywhere: the empty state of section 1.3.

### 2.2 Add recording files

`recordings_add(paths)`: each path is a file or a folder (folders are walked recursively,
hidden files and folders skipped, at most 2,000 files; symlinks not followed). Kept: the
extensions of section 1.1, case insensitive. The original is never written to or moved.

Memory (her laptop has 16 GB shared with the webview): a file is never held twice in memory.
Files up to `WHOLE_READ_MAX_BYTES` (256 MiB) are read once, hashed and sealed as today
(`EVB1`). Larger files are hashed and encrypted **streaming**, in 1 MiB chunks, into a new
chunked blob format `EVB2` (AES-256-GCM per chunk, `aes-gcm`'s `stream` construction
`EncryptorBE32`, 7-byte random nonce prefix stored after the magic, last chunk flagged so a
truncated blob fails); `read_blob` keeps reading `EVB1`, and a new `open_blob_reader(sha256)`
reads both formats chunk by chunk. Nothing is skipped for size up to 16 GB (above that:
skipped with "too large to copy"). The time and duration are read from the first and last
4 MiB only (MP4 `moov` can sit at the end). A recording whose duration is over
`MAX_DURATION_SECS`, or whose file is over 1 GiB, is stored and playable but not listened to;
its card says "This recording is too long to listen to on this computer. It is safe in your
case; you can play it and put it in an exhibit." Tests: a 300 MiB synthetic file goes through
`EVB2` (hash equals the plaintext SHA-256, a flipped byte and a cut-off tail both fail
`verify()`), and peak memory is not measured locally (section 0).

Recorded time, in this order (`TimeSource`):

1. `Mp4Header`: MP4/M4A/MOV/QTA `moov/mvhd` creation time (seconds since 1904-01-01 UTC;
   0 or before 2001 = unknown). Pure-Rust box walk, no new dependency needed.
2. `Tag`: an embedded date with a time of day: ID3 `TDRC`/`TDRL`, Vorbis/FLAC/Opus `DATE`,
   RIFF `INFO/ICRD`, BWF `bext` origination date + time (symphonia metadata where it gives
   them). A date with no time of day is not enough.
3. `FileName`: `YYYYMMDD HHMMSS` (Voice Memos, optionally followed by `-<hex>`),
   `YYYY-MM-DD HH.MM.SS`, `YYYY-MM-DD_HH-MM-SS`, `YYYYMMDD_HHMMSS` (with optional prefix such
   as `Recording_`), read as local time in the case time zone (`Settings.default_timezone`).
4. `FileModified`: the file's modified time on this computer, with the note "Time from the
   file's date on this computer: check it" and `needs_time_check = true`.

Disagreement: every source that gives a time is read, not just the first. When the chosen time
and any other source (header against file name, tag against header, `ZDATE` against header)
differ by more than `TIME_DISAGREE_SECS` (300 s; a time-zone-only difference of whole hours
still counts, because the name is read in the case zone), `needs_check = true` and `time_note`
keeps the losing source and its time ("The file name says 2025-03-12 09:40 (case time)"). A
re-encoded or exported file carries its conversion time in `mvhd`, so a file name that
disagrees must not lose silently. Tests: `mvhd` vs file name 3 days apart -> header chosen,
`needs_check`, note names the file name time; agreeing within 2 minutes -> no check.

`duration_ms` at import: from the container header (mvhd duration/timescale, WAV data size,
symphonia `n_frames / sample_rate`), else `None` until it is listened to.

Custody: one `ExtractionRecord` per job with the new `SourceKind::RecordingFiles` (files she
picked), `source_path` = the paths she chose, `source_files` = each file's `HashedFile`
(original path, size, SHA-256), `selection` = "4 recording files", notes for anything skipped.
A file whose SHA-256 is already in the case is not added again; its path is added as one more
`recording_sources` row.

### 2.3 Crate `crates/ingest-recordings` (new, BACKEND)

Depends on `vault-core`, `ios-backup`, `rusqlite` (workspace), `chrono`, `chrono-tz`,
`symphonia` (same version and features as `transcribe`, for tags and header durations).
No model, no network.

```rust
pub const AUDIO_EXTENSIONS: &[&str] =
    &["m4a", "mp3", "wav", "aac", "caf", "aiff", "aif", "flac", "opus", "ogg", "qta"];

pub enum TimeSource { VoiceMemosDb, Mp4Header, Tag, FileName, FileModified, Unknown }

pub struct RecordedTime {
    pub utc: Option<DateTime<Utc>>,
    pub source: TimeSource,
    /// Her words, e.g. "Time read from the file name".
    pub note: Option<String>,
    /// true for FileModified and Unknown, and whenever two sources disagree (section 2.2).
    pub needs_check: bool,
}
pub const TIME_DISAGREE_SECS: i64 = 300;
pub const WHOLE_READ_MAX_BYTES: u64 = 256 * 1024 * 1024;

pub struct FoundVoiceMemo {
    /// Stable key inside this backup: "<domain>/<relative path>".
    pub key: String,
    pub title: String,
    pub time: RecordedTime,
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
    pub recently_deleted: bool,
    pub entry: ios_backup::FileEntry,
    pub source_row_json: Option<String>,
}

pub struct VoiceMemosFound {
    pub recordings: Vec<FoundVoiceMemo>,   // newest first
    /// Rows whose sound is not in the backup.
    pub listed_not_in_backup: u64,
    /// The database files read (hashed into the ExtractionRecord).
    pub databases: Vec<ios_backup::FileEntry>,
}

pub fn find_voice_memos(backup: &Backup, work_dir: &Path, tz: Tz) -> Result<VoiceMemosFound>;
pub fn extract_voice_memo(backup: &Backup, memo: &FoundVoiceMemo, dest: &Path)
    -> Result<HashedFile>;

pub struct CandidateFile { pub path: PathBuf, pub size_bytes: u64 }
pub fn scan_paths(paths: &[PathBuf]) -> (Vec<CandidateFile>, Vec<SkippedPath>);
pub fn recorded_time(path: &Path, bytes: &[u8], modified: Option<SystemTime>, tz: Tz)
    -> RecordedTime;
pub fn mp4_creation_time(bytes: &[u8]) -> Option<DateTime<Utc>>;
pub fn time_from_file_name(name: &str, tz: Tz) -> Option<DateTime<Utc>>;
pub fn header_duration_ms(bytes: &[u8], extension: Option<&str>) -> Option<u64>;
```

Tests (fixtures built in the test, fictional): a `Recordings.db` and a `CloudRecordings.db`
with the columns above (one with only `ZCUSTOMLABEL`, one with `ZENCRYPTEDTITLE`), Core Data
time conversion (0 -> 2001-01-01T00:00:00Z), `ZPATH` matching by file name, a row with no
file, a Recently Deleted row, an `mvhd` v0 and v1 box, every file-name pattern (and a DST
gap time), the order of section 2.2.

## 3. Vault schema 6 (BACKEND, `crates/vault-core`)

New module `recordings.rs`; `SCHEMA_VERSION = "6"`; `UPGRADE_5_TO_6`; a new vault and an
upgraded one have exactly the same tables and column order.

Raw (evidence; never changed after import):

```sql
CREATE TABLE recordings (
    id               TEXT PRIMARY KEY,      -- "rec-<uuid v4>"
    sha256           TEXT NOT NULL UNIQUE,  -- the blob (blobs/<sha256>.bin), plaintext SHA-256
    file_name        TEXT NOT NULL,         -- original name
    extension        TEXT,
    size_bytes       INTEGER NOT NULL,
    origin           TEXT NOT NULL,         -- 'VoiceMemos' | 'File'
    title            TEXT NOT NULL,
    recorded_utc     TEXT,                  -- as read; NULL when unknown
    time_source      TEXT NOT NULL,         -- TimeSource
    time_note        TEXT,
    needs_time_check INTEGER NOT NULL DEFAULT 0,
    duration_ms      INTEGER,               -- as read from the db or header
    recently_deleted INTEGER NOT NULL DEFAULT 0,
    source_row_json  TEXT,                  -- the Voice Memos row as read
    first_record_id  TEXT NOT NULL,         -- ExtractionRecord id
    imported_utc     TEXT NOT NULL
);
CREATE TABLE recording_sources (
    recording_id  TEXT NOT NULL,
    record_id     TEXT NOT NULL,
    source_path   TEXT NOT NULL,            -- backup "<domain>/<path>" or the file's path
    PRIMARY KEY (recording_id, record_id, source_path)
);
```

`recording_digest` = `tables_digest(conn, b"ievault-recordings-v1\n", [("recordings", "id"),
("recording_sources", "recording_id, record_id, source_path")])`, recorded in the audit log and
kept apart from `raw_digest` (whose definition does not change).

Derived (digested): speaker separation, newest replaces per recording.

```sql
CREATE TABLE speaker_separations (
    recording_id         TEXT PRIMARY KEY,
    transcript_model_id  TEXT NOT NULL,   -- "parakeet-v3-int8"
    transcript_sha256    TEXT NOT NULL,   -- content_sha256 of the transcript the turns came from
    segmentation_id      TEXT NOT NULL,   -- "pyannote-segmentation-3.0"
    embedding_id         TEXT NOT NULL,   -- "3dspeaker-campplus-en-voxceleb-16k"
    engine               TEXT NOT NULL,   -- "sherpa-onnx 2.0.3"
    separation_json      TEXT NOT NULL,   -- SpeakerSeparation (below)
    created_utc          TEXT NOT NULL,
    content_sha256       TEXT NOT NULL
);
```

`speaker_digest` = `tables_digest(conn, b"ievault-speakers-v1\n",
[("speaker_separations", "recording_id")])`.

Overlays (her decisions; not digested, but checked against the audit log, see `verify()`
below: unlike tags, they decide who said what in an exhibit):

```sql
CREATE TABLE recording_times (           -- her correction; the raw row keeps the original
    recording_id  TEXT PRIMARY KEY,
    recorded_utc  TEXT NOT NULL,
    confirmed_only INTEGER NOT NULL DEFAULT 0, -- 1: "This time is right" (same time as read)
    set_utc       TEXT NOT NULL
);
CREATE TABLE speaker_decisions (
    recording_id    TEXT NOT NULL,
    voice           INTEGER NOT NULL,      -- 1-based, as in SpeakerSeparation
    choice_json     TEXT NOT NULL,         -- SpeakerChoice
    via_suggestion  INTEGER NOT NULL,
    decided_utc     TEXT NOT NULL,
    PRIMARY KEY (recording_id, voice)
);
CREATE TABLE voice_prints (              -- never exported, never logged
    id            INTEGER PRIMARY KEY,
    who_key       TEXT NOT NULL,           -- "me" | "handle:<handle key>"
    embedding_id  TEXT NOT NULL,           -- prints compare only within one embedding model
    dim           INTEGER NOT NULL,
    embedding     BLOB NOT NULL,           -- f32 little-endian
    recording_id  TEXT NOT NULL,
    voice         INTEGER NOT NULL,
    created_utc   TEXT NOT NULL,
    UNIQUE (recording_id, voice)
);
```

Everything is inside the SQLCipher database, so stored voice prints are encrypted with the
case. They never appear in exports, custody JSON, logs, error messages or IPC payloads.

Rust types (`vault_core`, re-exported from `lib.rs`):

```rust
pub struct Recording {
    pub id: String, pub sha256: Sha256Hex, pub file_name: String, pub extension: Option<String>,
    pub size_bytes: u64, pub origin: RecordingOrigin /* VoiceMemos | File */,
    pub title: String,
    pub recorded_utc: Option<DateTime<Utc>>,          // as read
    pub time_source: String, pub time_note: Option<String>,
    pub time_set_by_user: Option<DateTime<Utc>>,      // from recording_times
    pub duration_ms: Option<u64>, pub recently_deleted: bool,
    pub first_record_id: String, pub imported_utc: DateTime<Utc>,
}
impl Recording { pub fn shown_utc(&self) -> Option<DateTime<Utc>>; } // her time, else as read

pub struct NewRecording { /* the raw columns */ pub bytes_path: PathBuf, pub source_path: String }

pub struct SpeakerSeparation {
    pub duration_ms: u64,
    /// Voices numbered 1.. in order of first appearance (after merging, section 4.3).
    pub voices: Vec<SeparatedVoice>,
    pub spans: Vec<VoiceSpan>,          // start_ms, end_ms, voice
    pub turns: Vec<SpeakerTurn>,        // start_ms, end_ms, voice, text
    pub cluster_threshold: f32,
    pub merge_cosine: f32,
}
pub struct SeparatedVoice { pub voice: u32, pub speech_ms: u64, pub centroid: Vec<f32>,
                            pub clips: Vec<(u64, u64)> /* start_ms, end_ms, best first */ }
pub enum SpeakerChoice { Me, Person { handle_key: String }, SomeoneElse { name: Option<String> },
                         NotSure }
pub struct SpeakerDecision { pub voice: u32, pub choice: SpeakerChoice, pub via_suggestion: bool,
                             pub decided_utc: DateTime<Utc> }
pub struct VoicePrint { pub who_key: String, pub embedding_id: String, pub embedding: Vec<f32> }
```

`SpeakerSeparation`'s JSON never goes over IPC with `centroid` filled (the desktop maps it to
view types without centroids).

Vault methods:

- `import_recordings(&ExtractionRecord, &[NewRecording]) -> Result<RecordingImportSummary
  { record_id, added, already_present, blobs_written }>`: one transaction; checks each
  file's SHA-256 while encrypting it into a blob; audits `recording_imported {recording_id,
  sha256, record_id}` per new recording and one `recordings_saved {record_id,
  recording_digest}`. Refused (`Corrupt`) when the tables no longer match the last recorded
  `recording_digest`.
- `recordings() -> Vec<Recording>` (shown time order, unknown times last), `recording(id)`,
  `recording_sources(id)`, `recordings_needing_listening() -> Vec<Recording>` (no transcript
  for its sha256 with the current speech model, or no separation, or a separation whose
  `transcript_sha256` is not the saved transcript's `content_sha256`: a stale separation),
  `set_recording_time(id, DateTime<Utc>) -> Recording` (audits `recording_time_set {id,
  as_read_utc, as_read_source, previous_set_utc, new_utc, confirmed_only}`),
  `confirm_recording_time(id) -> Recording` (writes the as-read time with `confirmed_only = 1`,
  same event with `confirmed_only: true`), `clear_recording_time(id)` (audits
  `recording_time_cleared {id, previous_set_utc}`; a no-op without a row writes nothing).
- Transcripts reuse the existing table keyed by the audio SHA-256:
  `save_transcript(&rec.sha256, &t)` must accept a SHA-256 held by `recordings` as well as by
  `attachments` (it checks the blob). `attachments_needing_transcripts` and `audio_notes`
  stay attachment-only.
- `save_separation(recording_id, &SpeakerSeparation, transcript_sha256, ids...) -> Result<()>`:
  replaces, audits `speakers_saved {recording_id, content_sha256, transcript_sha256,
  speaker_digest}`; refused when the table no longer matches the last `speaker_digest`, and
  refused (`Corrupt`) when `transcript_sha256` is not the recording's saved transcript.
  Saving a new separation for a recording clears its decisions and voice prints (audited
  `speaker_decisions_cleared {recording_id, count}`), because voice numbers may change.
- `save_listening(recording_id, &Transcript, Option<(&SpeakerSeparation, ids)>)`: ONE
  transaction that saves the transcript and either the new separation, or, when no separation
  is given (speaker files missing, separation failed or cancelled), deletes the recording's old
  separation together with its decisions and prints (`speakers_removed {recording_id,
  reason: "transcript_changed", speaker_digest}` + `speaker_decisions_cleared`) when the
  transcript's `content_sha256` changed. So a transcript and turns from different listens can
  never sit side by side. `listen_recording` (section 4.7) uses only this.
- `separation(recording_id) -> Option<(SpeakerSeparation, meta)>`.
- `decide_speaker(recording_id, voice, Option<SpeakerChoice>, via_suggestion) -> Vec<SpeakerDecision>`:
  `None` undoes. Audits `speaker_decided {recording_id, voice, choice, via_suggestion}` /
  `speaker_decision_undone {recording_id, voice}`. `Me` and `Person` also store that voice's
  centroid as a voice print (`voice_print_saved {recording_id, voice, who_key}`, no vector in
  the audit); any other choice or undo removes the print for that voice.
- `speaker_decisions(recording_id)`, `voice_prints(embedding_id) -> Vec<VoicePrint>` (all
  prints of every OTHER recording; never the same recording's own).
- Timeline: `TimelineQuery.kinds` accepts `Recording`; `TimelineItem::Recording(Recording)`
  placed at `shown_utc` (unknown time: after everything, in import order); text search matches
  the title and the recording's transcript words and lists the ids in
  `TimelinePage.transcript_matches`.
- Tags and notes: `require_item` also accepts a recording id, so `add_tag`, `add_note`,
  `tags_for` work on recordings.
- `CaseOverview` gains `recordings`, `recordings_listened`, `recordings_awaiting_names`.
- Upgrade 5 -> 6: before upgrading, check `raw_digest`, `transcript_digest` and
  `review_digest` against their last recorded values; record `schema_upgraded {from: "5", to:
  "6", pre_upgrade_digest_matched, recording_digest, speaker_digest}` (false sticks in
  `verify()` exactly as for 3 -> 4).
- `verify()` adds `recordings_checked`, `recording_blobs_missing`, `recording_digest_matches`,
  `speaker_rows_checked`, `speaker_rows_altered`, `speaker_digest_matches`,
  `speaker_separations_stale` (separations whose `transcript_sha256` is not the saved
  transcript; reported, and they block export of those turns, but not part of `is_ok()` because
  re-listening is a normal state), all the others part of `is_ok()`; every recording blob is
  re-hashed with the other blobs (`EVB2` blobs chunk by chunk).
- `verify()` also **replays her decisions from the hash-chained audit log** and requires the
  overlay tables to match exactly: walking the chain in order, `speaker_decided` sets
  (recording, voice) -> (choice, via_suggestion), `speaker_decision_undone` removes it,
  `speaker_decisions_cleared` and `speakers_removed` remove all of a recording's;
  `recording_time_set` sets (recording) -> (new_utc, confirmed_only), `recording_time_cleared`
  removes it. The result is compared with `speaker_decisions` (choice JSON, via_suggestion)
  and `recording_times` (recorded_utc, confirmed_only) row for row, both ways (a row missing
  from the table, an extra row, or a different value). New report fields
  `speaker_decisions_mismatched: Vec<String>` and `recording_times_mismatched: Vec<String>`
  (recording ids), both part of `is_ok()`. Every write of these tables and its audit event go in
  one transaction, so a green vault never mismatches. `voice_prints` follow from the decisions:
  a print whose (recording, voice) has no `Me`/`Person` decision is also a mismatch.

Tests (`tests_recordings.rs`): import twice (no duplicate, a second source row), time
correction keeps the original and audits it, confirm and clear are audited, separation replace
clears decisions and prints, tampered `speaker_separations` row and tampered `recordings` row
both reported by `verify()`; **tamper tests for the overlays**: a `speaker_decisions` row moved
from voice 1 to voice 2, a `via_suggestion` flipped, an extra decision row inserted, a
`recording_times` row edited and one deleted, each reported in the matching `*_mismatched` list
with `is_ok() == false`; a transcript saved without a new separation removes the old one in the
same transaction; a separation row with an old `transcript_sha256` shows in
`speaker_separations_stale`; upgrade from a schema 5 test vault; voice prints never in any
audit event payload.

## 4. Listening and telling voices apart (BACKEND, `crates/transcribe`)

### 4.1 Speaker models: pinned, downloaded with the speech files

Same opt-in ("Listen to voice notes and recordings" in Settings, `transcribe_enable`), same resumable,
SHA-256-checked `download_file`, same `transcribe_download` job (it fetches whatever is
missing: a case that already has Parakeet downloads only these 36 MB) and
`transcribe_import_model(dir)` (accepts a folder holding either set or both). Folder:
`<models>/speakers-v1/`.

| File | Bytes | SHA-256 | URL | Licence |
|---|---|---|---|---|
| `segmentation.onnx` (pyannote segmentation 3.0, sherpa-onnx export, `model.onnx`) | 5,992,913 | `220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079` | `https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/9403a6902bb58e3d5ae8c7e77c3422de279db2e0/model.onnx` | MIT (Copyright (c) 2022 CNRS) |
| `segmentation-LICENSE.txt` (that MIT notice, shipped beside it) | 1,061 | `14d7016ad68e7394d6e6b78d96cc2ae431c905287b89674cfdf021e79e62b8ba` | `https://huggingface.co/csukuangfj/sherpa-onnx-pyannote-segmentation-3-0/resolve/9403a6902bb58e3d5ae8c7e77c3422de279db2e0/LICENSE` | - |
| `campplus.onnx` (3D-Speaker CAM++, `3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx`) | 29,596,979 | `98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5` | `https://huggingface.co/csukuangfj/speaker-embedding-models/resolve/a8055d6daef723a6a4ecf4de233708575bf4994f/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` | Apache-2.0 (modelscope/3D-Speaker; ModelScope `iic/speech_campplus_sv_en_voxceleb_16k`) |

Total 35,590,953 bytes. Cross-checks: the segmentation files are the same bytes as
`sherpa-onnx-pyannote-segmentation-3-0.tar.bz2` (6,958,444 bytes, SHA-256
`24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488`) in the k2-fsa/sherpa-onnx
GitHub release `speaker-segmentation-models`, converted from `pyannote/segmentation-3.0`; the
CAM++ file is the same bytes as the GitHub release asset
`speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` (GitHub digest
`sha256:98daf9bc...`). Hugging Face URLs keep the existing `catalog_is_well_formed` rule.

```rust
pub struct SpeakerModelSpec {
    pub id: &'static str,                 // "speakers-v1"
    pub dir_name: &'static str,           // "speakers-v1"
    pub segmentation: ModelFile,
    pub segmentation_license: ModelFile,
    pub embedding: ModelFile,
    pub segmentation_id: &'static str,    // "pyannote-segmentation-3.0"
    pub embedding_id: &'static str,       // "3dspeaker-campplus-en-voxceleb-16k"
    pub attribution: &'static str,
}
pub const SPEAKER_MODELS: SpeakerModelSpec;
pub fn speaker_models_present(models_root: &Path) -> bool;
pub fn download_speaker_models(models_root, progress, cancel) -> Result<PathBuf>;
pub fn import_speaker_models(from_dir, models_root, cancel) -> Result<PathBuf>;
```

Attribution (Settings, next to Parakeet's, and the custody JSON): "Speaker separation:
pyannote segmentation 3.0 (MIT, Copyright (c) 2022 CNRS) and 3D-Speaker CAM++ VoxCeleb
(Apache-2.0, Alibaba 3D-Speaker), ONNX exports by the sherpa-onnx project (k2-fsa). Run with
sherpa-onnx (Apache-2.0)."

The `sherpa-onnx` crate (=2.0.3) already exposes everything needed: `OfflineSpeakerDiarization`
(`create`, `sample_rate`, `process(&[f32]) -> Option<Result>`, `sort_by_start_time() ->
Vec<{start, end, speaker, confidence}>`) and `SpeakerEmbeddingExtractor` (`create`,
`create_stream`, `compute`). No direct `sherpa-onnx-sys` dependency (it has no progress
callback for diarization either). Progress inside one recording is reported per stage
(listening, then telling voices apart), not per percent.

### 4.2 Words with times

`Transcriber::transcribe_words(&Audio, cancel) -> Result<(Transcript, Vec<Word>)>`, the same
work as `transcribe_audio` (identical `Transcript`) plus `Word { start_ms, end_ms, text }`
built from Parakeet's token timestamps: a token that starts with `▁` (U+2581) or a space
starts a new word; others join the current one; a word ends at its last token's
`timestamp + duration` (else the next token's timestamp, else +200 ms), offset by the chunk
start, clamped to the chunk end. Words joined by single spaces equal the cleaned text of their
chunk. A chunk without usable timestamps gives no words (the splitter then falls back,
section 4.4).

### 4.3 Diarizer

```rust
pub const CLUSTER_THRESHOLD: f32 = 0.5;  // FastClusteringConfig.threshold, num_clusters = -1
pub const MERGE_COSINE: f32 = 0.5;       // merge two voices whose centroids are this alike
pub const MIN_DURATION_ON: f32 = 0.3;
pub const MIN_DURATION_OFF: f32 = 0.5;

pub struct Diarizer { /* OfflineSpeakerDiarization + SpeakerEmbeddingExtractor */ }
impl Diarizer {
    pub fn load(models_root: &Path, threads: i32) -> Result<Diarizer>;   // same threads as speech
    pub fn diarize(&self, audio: &Audio, cancel: &AtomicBool) -> Result<Diarization>;
}
pub struct Diarization { pub spans: Vec<VoiceSpan>, pub voices: Vec<SeparatedVoice> }
```

Steps: run `process` on the 16 kHz samples (never force a number of speakers); for each
diarizer speaker, compute a centroid = mean CAM++ embedding of its longest spans up to 60 s in
all (`sample_ranges`, spans of at least 1.5 s; if none, its longest span); merge voices whose
centroids score cosine >= `MERGE_COSINE`, the most alike pair first, recomputing the merged
centroid as the speech-time-weighted mean, until no pair qualifies; renumber voices 1.. by
first appearance; clips per voice (section 4.5). Decision record (do not re-litigate):
WeSpeaker ResNet34 merged everyone into 1 or 2 speakers on the AMI meetings and is not used;
CAM++ with fast clustering around 0.5 and the merge gave DER about 13 to 18% (0.25 s collar),
close to the owner's Sage app (15.4%). Tests pin both constants ("change only with a new
measurement").

Cancel is checked between stages and between embedding computations. `process` itself cannot
be interrupted; a 3-hour recording's cancel waits for it.

### 4.4 Who said each word (port of Sage `SpeakerTurnSplitter.swift`, pure)

`transcribe::speakers` module, no models:

```rust
pub const ISLAND_MAX_MS: u64 = 400;
pub const TURN_JOIN_GAP_MS: u64 = 1_500;
pub fn best_voice(start_ms: u64, end_ms: u64, spans: &[VoiceSpan]) -> Option<u32>;
pub fn split_turns(segments: &[TranscriptSegment], words: &[Word], spans: &[VoiceSpan])
    -> Vec<SpeakerTurn>;
pub fn join_turns(turns: Vec<SpeakerTurn>) -> Vec<SpeakerTurn>;
/// Diarizer speaker ids -> voices 1.. in order of first appearance (spans sorted by start).
pub fn renumber_by_first_appearance(spans: &[(u64, u64, i32)]) -> Vec<VoiceSpan>;
```

- `best_voice`: the span with the largest overlap; if none overlaps, the nearest span by gap.
- `split_turns`: words belong to the segment whose `[start_ms, end_ms)` holds their start.
  Each word gets `best_voice`; an island word shorter than `ISLAND_MAX_MS` whose two neighbours
  agree with each other takes their voice; the segment is cut where the voice changes. A
  segment that stays one voice keeps its original text exactly; pieces get the text of their
  words joined by spaces, `start_ms` of the first word and `end_ms` of the last. A segment
  without words falls back to the whole-segment `best_voice`. No spans: every turn gets voice
  0 ("one voice").
- `join_turns`: consecutive turns of the same voice with a gap under `TURN_JOIN_GAP_MS`
  become one turn (texts joined by a space).

Port these Sage tests one for one (same words, times and spans; Sage's "Speaker N" becomes
voice N; ids and the `correct` closure are dropped): alternating speakers inside one chunk are
split (`["Did the build pass?", "Yes, all green.", "Great, ship it."]`, voices 1, 2, 1, the
middle piece 2000-3100 ms); a single-voice segment keeps its original text ("Sage rocks.");
a short island is folded in ("we should go now", one turn); a segment without words falls
back to max overlap (segment 10-15 s, spans 9-11 s voice 1 and 11-16 s voice 2 -> voice 2;
Sage prints "Speaker 1" there only because it numbers inside the splitter, while here voices
are numbered before splitting); no spans leaves the text untouched; `best_voice` uses the
nearest span when nothing overlaps (4.5-4.8 s -> the 5-6 s span); first-appearance numbering
(`renumber_by_first_appearance(spans)`: diarizer ids `b` then `a` -> voices 1, 2). Plus:
`join_turns` joins under 1.5 s and keeps a 1.5 s gap apart.

### 4.5 Clips for "Who is speaking?"

`SeparatedVoice.clips`: up to 3 windows of at most 8 s, each inside one turn of that voice of
at least 2 s (the longest turns first, at least 30 s apart); a voice with no such turn gets its
longest turn, cut to 8 s. Played from the recording itself (section 6, `recording_audio`), so
no new audio files are made.

### 4.6 Suggestions from earlier confirmations (port of Sage `VoiceMatcher.swift`, pure)

```rust
pub const MATCH_THRESHOLD: f32 = 0.70;
pub fn cosine(a: &[f32], b: &[f32]) -> f32;                 // 0 for mismatched/empty/zero
pub fn mean_embedding(v: &[Vec<f32>]) -> Option<Vec<f32>>;   // skips wrong lengths
pub fn match_voices(voices: &BTreeMap<u32, Vec<f32>>, prints: &[VoicePrintGroup],
                    threshold: f32) -> Vec<VoiceMatch>;      // VoiceMatch { voice, who_key, score }
pub fn sample_ranges(spans: &[VoiceSpan], voice: u32, max_ms: u64) -> Vec<(u64, u64)>;
pub fn slice(samples: &[f32], ranges: &[(u64, u64)]) -> Vec<f32>;  // 16 kHz
```

A group's score is the best of its stored prints; greedy one-to-one, highest score first,
ties by voice then `who_key`; nothing under the threshold; two voices that both resemble one
person: only the better one gets the suggestion (lookalike voices stay split). Port every
`VoiceMatcherTests` case except the two `applyMatches` store tests (there is no rename store
here): cosine basics and degenerate inputs, mean skipping wrong lengths, centroids by id,
threshold only, threshold pinned at 0.70, best of samples, one profile cannot claim two
clusters, one cluster takes its best profile, two people two clusters, no profiles no
matches, sample ranges longest first capped then in order (spans 0-5 s, 10-40 s, 100-120 s of
voice 1 with a 45 s cap -> `[(10_000, 40_000), (100_000, 120_000)]`), unknown voice empty,
slice concatenates and clips.

Suggestions are computed when the card is read, from `voice_prints(embedding_id)`; they never
write anything.

### 4.6a Formats and sound layers

- Fixtures (fictional, each under 60 KB, made from the existing `short.wav` with `afconvert`
  or `ffmpeg`; making them is light, no model): `short.flac`, `short.aiff`, `short-vorbis.ogg`,
  `short-alac.m4a` (Voice Memos "Lossless"), and `layers.qta` (QuickTime with two audio
  tracks: the SHORT clip on track 1 and silence then a 1 kHz tone on track 2). Added to
  `CLIPS` in `crates/transcribe/src/tests.rs` (they run in the Windows `cargo test` job; decode
  only, no model).
- Several audio tracks (layered Voice Memos `.qta`): `decode_inner` decodes **every** audio
  track and mixes them to mono at 16 kHz (sum, then scale by 1/tracks), never silently the
  first one. Test: `layers.qta` decodes to the longer track's length and holds energy from both
  tracks. More than 4 tracks: `unsupported_audio` "This recording has more sound layers than
  this app can mix (5)."
- Playback of codecs WebView2 cannot play (ALAC, PCM in CAF, AIFF) is decided by probing the
  codec, not the extension (section 6.2).

### 4.7 One recording, start to end

`listen_recording(transcriber, diarizer: Option<&Diarizer>, recording, bytes, cancel)` in the
desktop (`recordings.rs`), shared by `recordings_listen` and the overnight stage: decode once
(`decode_bytes`), `transcribe_words`; when the speaker files are present, `diarize`,
`split_turns` + `join_turns`, clips; then ONE `save_listening` (section 3) with the transcript
and the separation (or none, which removes a stale one). Cancel or failure between the two
stages saves nothing, so the old transcript and its separation stay together. Over `MAX_DURATION_SECS`:
not listened to, error `too_long` (section 1.3). Without speaker files: the transcript is saved
and the recording counts as "listened to, voices not separated"; the speaker step runs later
when the files arrive.

## 5. Using recordings (BACKEND)

### 5.1 Ask (`crates/case-assistant`)

- `EvidenceKind::Recording` (label "recorded conversation"). One item per run of joined turns
  of one voice, excerpted to 800 characters around the question's words inside the same
  budget. `item_id` = `<recording id>@<start_ms>-<end_ms>` (the turn's word-time range, see
"Turn ids" in section 5.2); `when_utc` = shown time + offset; `who` =
  the confirmed name ("You", "Alex Example", "Someone else: Coach Taylor") or "Voice 2 (not
  confirmed)"; `text` = `"(recorded conversation) <turn text>"` (`RECORDING_LABEL`);
  line: `[S12] | 2025-03-14 18:14 | recorded conversation (12:04 into "Kitchen talk") |
  Alex Example | (recorded conversation) ...`. New fields on `EvidenceItem`:
  `recording_id: Option<String>`, `offset_ms: Option<u64>`, `speaker_confirmed: Option<bool>`.
- `verify()` for recordings uses a new `recording_quote_ok`, **not** the existing
  `speaker_matches` (which passes pronouns through `NOT_NAMES` and passes when ANY cited item's
  `who` matches). Rules, for a sentence that cites at least one recording item:
  1. **Bind the quote to one item.** The quote must be found word for word in one cited
     recording item's turn text (not across two items). That item, the "quote item", is the
     only one whose speaker counts; other cited items (messages, other turns) never lend their
     sender to it. `Alex said "I won't bring them" [S3][S12]` with the words only in S12 is
     checked against S12's speaker alone.
  2. **Confirmed quote item:** any attribution in the sentence (a name, "you"/"I", a pronoun
     such as he/she/they, or a role such as "the other parent", "the father", "her ex") must
     resolve to the item's confirmed speaker: a name must be that person's; "you"/"I" must be
     `Me`; a pronoun or role is allowed only when the confirmed speaker is a Person (pronouns
     are not checked for gender).
  3. **Unconfirmed quote item:** any attribution other than its voice label ("Voice 2", "a
     voice", "an unconfirmed voice", "someone in the recording") fails, pronouns and roles
     included.
  4. **Unlabelled quote:** a quote with no attribution in its sentence whose only match is an
     unconfirmed recording turn fails (the model must write "Voice 2 (not confirmed) said").
     An unlabelled quote matching a confirmed turn passes.
  A failing sentence is removed like any other unverifiable one. Tests, one per bypass: `He
  said "..."` citing an unconfirmed voice is removed; `The other parent said "..."` likewise;
  the mixed citation `[S3][S12]` above is removed when S12 is unconfirmed or confirmed as
  someone else, and kept when S12 is confirmed as Alex Example; an unlabelled quote of an
  unconfirmed turn is removed; `Voice 2 said "..."` is kept. `Verified.recording_labels` names the `[S#]`
  that are recordings, so the answer shows "from a machine transcript of a recording" and the
  transcript notice.
- Desktop `AnswerSource` gains `kind: "recording"`, `recording_id`, `offset_ms`,
  `speaker_confirmed` (section 6).
- Safety box in Ask: `evidence_needs_safety` (`apps/desktop/src-tauri/src/assistant.rs`) also
  returns true when `danger_cue(item.text)` is true for **any** included item (recording turns
  and messages alike), not only for a "Threats" header fact or the wellbeing starter.
  Recording turns can never be tagged before a Patterns tap, so the tag-based route never
  fires for them. Test: an Ask over a recording turn saying "I will hurt you" shows the safety
  box even when the model's answer does not.

### 5.2 Overnight (`crates/case-review`, `overnight.rs`)

- Stage 3 keeps id `VoiceNotes`; label "Listen to voice notes and recordings". Units: existing
  voice-note units plus one unit per recording, key `recording:<id>` (transcript +
  separation together). Activity: "Listening to recording 3 of 6" / "Telling the voices
  apart in recording 3 of 6". After: Check per failure; `needsYou` "Who is speaking? 6
  recordings need you".
- `OvernightCounts` gains `recordings`, `recordings_to_listen`, `recording_minutes`
  (to transcribe, rounded up), `separate_minutes` (to separate, rounded up; equals
  `recording_minutes` when the speaker files are present).
- `SpeedProfile` gains `s_per_separate_minute: f64` (`#[serde(default)]` = the
  `DEFAULT_SPEED` value, so stored profiles keep working). The first-use speed test measures it
  on its clip when the speaker files are present.
- Estimate (`case_review::estimate` and `.github/scripts/bench.py`, identical):
  `voice = speech_load_s + (voice_minutes + recording_minutes) * s_per_audio_minute +
  separate_minutes * s_per_separate_minute` (0 when nothing to listen to).
- `DEFAULT_SPEED.s_per_separate_minute` = the CI measurement (section 9) x1.5: **9.915 s per
  minute of recording** (measured 6.61 s on the 4-thread runner, run 47197304162, 2026-12-03).
  Measured cost per hour of recordings on her laptop (x1.5), before the estimate's range:
  listening 60 x 11.6 s = 11.6 min, telling the voices apart 60 x 9.9 s = 9.9 min, about
  **21.5 minutes per hour of recordings** (14.3 min on the runner), plus 3.5 s to load the
  speech files once a night.
- Month pass: `CaseText` gains `recordings: Vec<RecordingText { id, shown_utc, title,
  turns: Vec<RecordingTurnText { voice, who: Option<String> /* confirmed name */, offset_ms,
  text }> }>`. Each joined turn is a line `(recorded conversation, Kitchen talk 12:04) Alex
  Example: text` (unconfirmed: `Voice 2 (not confirmed)`); recordings with no time are left
  out of months and listed in the review as "no date". `MonthPlan.fingerprint` also covers
  recording ids, separation `content_sha256` and her decisions (a changed decision re-reads
  that month).
- `check_batch`: a NOTE may cite recording lines. A FLAG may name a recording line only when
  its speaker is confirmed as Me or a Person; the sender check uses that person; the quote
  (2 to 60 words) must be word for word in that line. Unconfirmed lines are NOTE-only.
- **Safety block covers recordings.** `case_has_danger_cue` (`overnight.rs`) also runs
  `danger_cue` over every recording's saved transcript (every segment, dated or not, confirmed
  or not), so the morning review's SAFETY BLOCK shows whatever the AI read, exactly as for
  messages and voice notes. `check_batch` keeps its own check for month lines. Tests
  (case-review and desktop): a recording turn containing "hurt" sets `MorningReview.safety`; so
  does the same turn in a recording with no recorded time (left out of every month).
- **Turn ids.** A turn is named `<recording id>@<start_ms>-<end_ms>` (its first word's start
  and last word's end). Resolving an id (Ask chips, Patterns items, Keep this) finds the turn of
  the current separation that overlaps most of that range; when none overlaps (the recording
  was listened to again), it opens the recording at `start_ms` with the line "The transcript
  changed since this was found. Playing from the same second." Ids never break.
- Patterns: a candidate on a recording turn is stored with `message_guid` = its turn id; "Keep this" tags the recording (`require_item` accepts it);
  nothing is tagged without her tap. `metrics` counts kept/candidates per category for both
  people including recording candidates; no other recording metric.
- Morning review: `MorningReview.recordings: { listened: u64, awaiting_names: Vec<RecordingRef
  { id, title, shown_utc, duration_ms }>, failed: Vec<...> }` and the section "Recorded
  conversations" (folds like the others; "Who is speaking?" cards first).

### 5.3 Exhibits (`crates/export-engine`, `export.rs`)

- `ExportSpec` gains `recording_ids: Vec<String>` (`#[serde(default)]`) and
  `include_recording_audio: bool` (`#[serde(default = "default_true")]`).
  `ExportPreview` gains `recordings: u64`, `recording_audio_bytes: u64`.
- PDF section "Recorded conversations" after the messages: per recording a block with title,
  recorded time with zone (and UTC), **and where that time came from, every time**, in the
  timeline's words (`time_source_words`, section 1.5): "Recorded: March 14, 2025, 6:02 PM EDT
  (22:02 UTC). Time from Voice Memos." For a time she set: "Time set by the case owner on
  <date>; the file said <time as read> (<source words>)." For a time she confirmed: "<source
  words>, confirmed by the case owner on <date>." For `needs_check` not set or confirmed by
  her (FileModified, Unknown, or two sources that disagree): "<source words>. Not checked: this
  may be when the file was copied, not when it was recorded." plus the losing source from
  `time_note` when there is one. Then length, SHA-256, source ("Voice Memos in the iPhone
  backup of <device>" / "File added: <name>"), then `RECORDING_EXHIBIT_LINE` =
  **"Machine-made transcript and speaker labels: check them against the audio."**,
  `Transcript::notice()`, a speaker key ("Voice 1: Alex Example (confirmed by the case owner on
  March 20, 2025)"; when `via_suggestion`: "Voice 1: Alex Example (suggested by voice matching,
  confirmed by the case owner on March 20, 2025)"; "Voice 2: not confirmed"), and the turns as
  `m:ss  Name: text`. Text escaped like everything else.
- Stale turns are never exported: when the separation's `transcript_sha256` is not the saved
  transcript's `content_sha256`, the block prints the transcript without speaker labels and
  the line "Speaker labels are not shown because the recording was listened to again; open it
  in the app to name the voices." `export_preview` warns first ("2 recordings need Who is
  speaking? again").
- Tests: a PDF for a FileModified recording she never checked contains "Not checked"; one with
  a corrected time contains "Time set by the case owner" and the as-read time; one with a
  suggested-and-confirmed voice contains "suggested by voice matching"; a stale separation
  exports no speaker names.
- Audio files (when `include_recording_audio`): copied byte for byte to
  `recordings/R-1 <original file name>` (create-new; ` (2)` on a name clash);
  `ExportFileKind::RecordingAudio`; listed in `SHA256SUMS`.
- Custody JSON (format version 4) adds `recordings: [{ id, title, file_name, sha256,
  size_bytes, duration_ms, recorded_utc_as_read, time_source, time_note, needs_time_check,
  time_set_by_user_utc, time_confirmed_by_user, origin,
  source_record_id, source_paths, audio_file_in_exhibit: Option<String>, transcript: {
  model_id, engine, content_sha256, incomplete, notice }, speakers: { segmentation_id,
  embedding_id, engine, content_sha256, voices: [{ voice, label, decided_as, decided_utc,
  via_suggestion }] }, exhibit_line }]` and `counts.recordings`. No embeddings, ever.
- Chronology rows: one per recording ("Recorded conversation, 42 min", title, the time-source
  words with "Not checked" as in the PDF, the first 300 characters of the transcript after
  "[Machine-made transcript and speaker labels: check them against the audio]"). CSV unchanged.

## 6. IPC (BACKEND implements; UI mirrors in `ipc-types.ts`, `api.ts`, `mock/**`)

New commands live in `apps/desktop/src-tauri/src/recordings.rs` (types defined there, like
`transcription.rs`), registered at the END of `generate_handler!` as `recordings::<name>,`,
appended to `build.rs` `COMMANDS`, and allowed in the new
`capabilities/recordings.json` (main window only). `tauri.conf.json` CSP adds
`"media-src": "'self' blob:"` to `csp` and `devCsp`.

### 6.1 Types (Rust; TS uses the same names and serde shapes; times are ISO strings)

```rust
pub enum TimeSourceView { VoiceMemos, FileHeader, FileTag, FileName, FileDate, Unknown }

pub struct RecordingSummary {
    pub id: String,
    pub title: String,
    pub origin: RecordingOrigin,                  // "VoiceMemos" | "File"
    pub recorded_utc: Option<DateTime<Utc>>,      // shown time (hers when set)
    pub time_source: TimeSourceView,
    pub time_note: Option<String>,                // "Time read from the file name"
    pub time_set_by_user: bool,
    pub as_read_utc: Option<DateTime<Utc>>,       // what the file said
    pub needs_time_check: bool,                   // true until she sets or confirms it
    pub time_confirmed: bool,                     // "This time is right"
    pub time_source_words: String,                // section 1.5
    pub duration_ms: Option<u64>,
    pub size_bytes: u64,
    pub sha256: String,
    pub file_name: String,
    pub recently_deleted: bool,
    pub state: RecordingState,
}
pub enum RecordingState { NotListened, Listening, Listened, NeedsNames, Named, Failed, TooLong }

pub struct FoundRecording {                       // from a backup, before import
    pub key: String, pub title: String, pub recorded_utc: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>, pub size_bytes: u64, pub recently_deleted: bool,
    pub already_in_case: bool,
}
pub struct SourceRecordings {
    pub found: Vec<FoundRecording>,               // newest first
    pub listed_not_in_backup: u64,
    /// Empty-state words of section 1.3 when `found` is empty, else None.
    pub empty_note: Option<String>,
}

pub struct VoiceView {
    pub voice: u32,
    pub label: String,              // "Voice 2" | "You" | "Alex Example" | "Someone else: Coach"
    pub speech_ms: u64,
    pub clips: Vec<ClipRange>,      // { start_ms, end_ms }
    pub decision: Option<SpeakerChoiceView>,
    pub suggestion: Option<SpeakerSuggestion>,
}
pub enum SpeakerChoiceView { Me, Person { handle_key: String, name: String },
                             SomeoneElse { name: Option<String> }, NotSure }
pub enum SpeakerChoiceInput { Me, Person { handle_key: String },
                              SomeoneElse { name: Option<String> }, NotSure }
pub struct SpeakerSuggestion { pub choice: SpeakerChoiceView, pub words: String /* "Looks like you. Right?" */ }
pub struct PersonChoice { pub handle_key: String, pub name: String, pub messages: u64 }

pub struct SpeakerCard {
    pub recording: RecordingSummary,
    pub voices: Vec<VoiceView>,               // most speech first
    pub people: Vec<PersonChoice>,            // most messages first
    pub all_decided: bool,
    pub separated: bool,                      // false: speaker files missing or one voice
}

pub struct TurnView {
    pub voice: u32, pub label: String, pub confirmed: bool,
    pub start_ms: u64, pub end_ms: u64, pub text: String,
}
pub struct RecordingDetail {
    pub summary: RecordingSummary,
    pub sources: Vec<String>,                 // "Voice Memos in the backup of Alex Example's iPhone"
    pub transcript: Option<TranscriptView>,   // existing type; notice always present
    pub turns: Vec<TurnView>,                 // empty until listened to
    pub exhibit_line: String,                 // RECORDING_EXHIBIT_LINE
    pub speakers: Option<SpeakerCard>,
}

pub enum PlaybackMode { Original, Windows }
pub struct PlaybackInfo {
    pub mode: PlaybackMode,
    pub mime: String,                         // "audio/mp4", "audio/mpeg", "audio/wav", ...
    pub duration_ms: Option<u64>,
    pub window_ms: u64,                       // Windows mode: 300_000; Original: 0
}

pub struct RecordingsAddProgress { pub job: String, pub done: u64, pub total: u64, pub current: Option<String> }
pub struct RecordingsAddDone {
    pub job: String,
    pub added: Vec<RecordingSummary>,
    pub already_present: u64,
    pub skipped: Vec<SkippedFile>,            // existing type: name + reason in her words
    pub needs_time_check: u64,
    pub error: Option<ApiError>,
}
pub enum ListenPhase { Listening, Separating }
pub struct RecordingsListenProgress {
    pub job: String, pub index: u64, pub total: u64, pub title: String,
    pub phase: ListenPhase, pub minutes_left: Option<(u64, u64)>,
}
pub struct ListenFailure { pub recording_id: String, pub title: String, pub reason: String }
pub struct RecordingsListenDone {
    pub job: String, pub listened: u64, pub separated: u64,
    pub awaiting_names: u64, pub failed: Vec<ListenFailure>, pub error: Option<ApiError>,
}
```

Changed existing types (`types.rs` unless noted):

- `ImportSelection.recordings: Vec<String>` (`#[serde(default)]`, `FoundRecording.key`s).
  `import_start` refuses only when chats, people AND recordings are all empty ("Choose at
  least one conversation or recording."). The job copies recordings after messages;
  `ImportStage::CopyingRecordings` (new, before `Saving`); `ImportDone.recordings:
  Option<RecordingImportSummary>` (`#[serde(default)]`; `{ added, already_present,
  listed_not_in_backup }`).
- `SourceSessionInfo.voice_memos: u64` (found recordings; 0 = none).
- `TimelineKind::Recording`; `UiTimelineItem::Recording(RecordingSummary)` (externally
  tagged like the others: `{"Recording": {...}}`).
- `UiCaseOverview` gains `recordings`, `recordings_listened`, `recordings_awaiting_names`.
- `TranscribeStatus` (`transcription.rs`) gains `speakers_present: bool`,
  `speakers_download_bytes: u64` (35,590,953), `speakers_attribution: String`,
  `recordings_total: u64`, `recordings_listened: u64`. `download_bytes` keeps meaning the
  Parakeet files; the download job reports progress over whatever is missing.
- `AnswerSource` (`assistant.rs`): `kind` may be `"recording"`; new `recording_id:
  Option<String>`, `offset_ms: Option<u64>`, `speaker_confirmed: Option<bool>`.
- `ExportSpec`, `ExportPreview`, `ExportFileKind::RecordingAudio` (section 5.3).
- `MorningReview.recordings` (section 5.2); `OvernightCounts` and `SpeedProfile` fields
  (section 5.2).
- `JobKind` (`core.rs`): `RecordingsAdd`, `RecordingsListen` appended (Busy words: "Recordings
  are still being copied." / "Recordings are still being listened to.").

### 6.2 Commands

| Command | Args | Result | Notes |
|---|---|---|---|
| `source_recordings` | `{ session }` | `SourceRecordings` | Voice Memos in an open backup |
| `recordings_add` | `{ paths: string[] }` | `JobStarted` | files and/or folders; events `recordings-add-*` |
| `recordings_list` | `{}` | `RecordingSummary[]` | shown time order |
| `recording_get` | `{ id }` | `RecordingDetail` | |
| `recording_set_time` | `{ id, recorded_utc: string \| null, confirm?: boolean }` | `RecordingSummary` | null clears her time; `confirm: true` (with null) = "This time is right" |
| `recording_playback` | `{ id, force_windows: boolean }` | `PlaybackInfo` | `Original` only when the file is at most `ORIGINAL_PLAYBACK_MAX_BYTES` (150 MiB) AND its probed codec is AAC-in-MP4, Opus, Vorbis, FLAC or PCM WAV; everything else, every file over the cap, and every MP3 or raw ADTS AAC (seeking in them is estimated, section 6.4) is `Windows` |
| `recording_audio` | `{ id, window: number }` | raw bytes (`tauri::ipc::Response`; TS `ArrayBuffer`) | Original: the original file (window ignored); Windows: 16 kHz mono 16-bit WAV of `[window*window_ms, +window_ms)` |
| `recordings_listen` | `{ ids: string[] \| null }` | `JobStarted` | null = every recording needing it; events `recordings-listen-*` |
| `speakers_pending` | `{}` | `SpeakerCard[]` | recordings whose voices are not all decided, newest first |
| `speaker_card` | `{ recording_id }` | `SpeakerCard` | |
| `speaker_decide` | `{ recording_id, voice, choice: SpeakerChoiceInput \| null, via_suggestion }` | `SpeakerCard` | null undoes |
| `speaker_name_person` | `{ recording_id, voice, name }` | `NamedPerson` | "A person in the case...": adds the typed person and decides the voice (2026-12-03 change) |
| `person_rename` | `{ handle_key, name }` | `PersonChoice` | fixes a typed person's name (2026-12-03 change) |
| `person_remove` | `{ recording_id, handle_key }` | `SpeakerCard` | Undo right after "Add <name>": takes the unused typed person out again (2026-12-03 review fixes) |

All return `{code, message}` errors as today; codes: `not_found`, `too_long`,
`speakers_missing`, `model_missing`, `unsupported_audio`, `decode`, `busy`, `locked`.
`recording_audio` refuses while the case is locked and never writes decrypted audio to disk.
It refuses `Original` for a file over `ORIGINAL_PLAYBACK_MAX_BYTES` (never more than 150 MiB
crosses IPC in one response), and a Windows-mode window is decoded from the blob reader
(`open_blob_reader`) without decrypting the whole file into memory. Test (pure, no model): for
an MP3 fixture, the Windows window holding 3.0 s starts at sample `window * window_ms * 16`
of `decode_bytes` and the sample at 3.0 s inside it equals `decode_bytes`' sample at 3.0 s.

### 6.3 Events

| Event | Payload |
|---|---|
| `recordings-add-progress` | `RecordingsAddProgress` |
| `recordings-add-done` | `RecordingsAddDone` |
| `recordings-listen-progress` | `RecordingsListenProgress` |
| `recordings-listen-done` | `RecordingsListenDone` |

Existing `import-progress` / `import-done`, `overnight-progress` / `overnight-done` carry the
recording parts described above.

### 6.4 Playback in the webview (UI)

`recording_playback`, then `recording_audio`, wrap the bytes in a `Blob` with `mime`,
`URL.createObjectURL`, one `<audio>` element per open recording (revoked on leave or lock).
Seeking to a turn or clip sets `currentTime`; in Windows mode load the window holding the
target (`Math.floor(ms / window_ms)`) and seek inside it. If `<audio>` reports an error in
Original mode, ask again with `force_windows: true`. A clip stops at its `end_ms`. MP3 and raw
ADTS AAC always come in Windows mode, because Chromium estimates seek positions in them and a
chip could start seconds away from the cited words. vitest: an `<audio>` error in Original mode
reloads with `force_windows: true` and seeks to the same second (fake audio element).

## 7. UI work list (UI)

1. `ipc-types.ts`: every type, command and event of section 6 (`Commands`, `Events`).
2. `api.ts`: typed wrappers (`recordingsAdd`, `recordingGet`, `recordingAudio` returning
   `ArrayBuffer`, ...). `mock/recordings.ts` (new) with fictional data: a backup with 3 Voice
   Memos ("Pickup talk", "Kitchen talk", "Phone call on speaker") and 1 listed but missing; a
   file add of 4 files with one already present and one with `FileDate` time; a listen run
   compressed to about 10 s; a two-voice card where voice 1 has the suggestion "Looks like
   you. Right?"; a short silent WAV generated in the mock so the player works in the browser.
3. Step 1 screen with the Recordings card, the consent note, Add recording files (file and
   folder pickers, drop), the backup checklist joining the import; Case home and sidebar
   label; JobCards of section 1.2 (with the "listening again clears your choices" line);
   errors of section 1.3. The first window's words (section 1.1a).
4. "Who is speaking?" card (section 1.4) on the recording page, Case home and the morning
   review; Undo; suggestions: "Play to check" until that voice's clip has played, then
   one-tap Yes.
5. Timeline: the Recordings kind and filter, the item, the time-source line ("check it" while
   unchecked), the editor with "This time is right"; the
   recording page with player, turns that seek, the exhibit line and notice; search hits
   "matched in a machine transcript".
6. Ask: source chips for `kind: "recording"` show "Recorded conversation, 12:04" and play from
   `offset_ms`; "from a machine transcript of a recording" beside such quotes; unconfirmed
   speakers labelled "not confirmed".
7. Morning review "Recorded conversations" section; Patterns items from recordings show the
   recording title and time offset with Keep / Not relevant.
8. Make an exhibit: "Recordings" list (default: those inside the chosen dates), the switch
   "Include the audio files" (default on, shows the size), the line that transcripts and
   speaker labels are machine-made, and under the list, whenever it holds a chosen recording,
   the consent note (`CONSENT_NOTE`, small, not blocking, no checkbox). Recordings whose time
   is not checked show "time not checked" in the list with the Edit link.
9. Settings: the speaker files' size and attribution under "Listen to voice notes and recordings".
10. Words: her words only (GUIDED-FLOW 2): "recording", "tell the voices apart", "fingerprint";
    never "diarization", "embedding", "cluster", "model".

## 8. Who owns which files

| BACKEND (Rust) | UI (TypeScript) |
|---|---|
| `crates/ingest-recordings/**` (new) | `apps/desktop/ui/**` |
| `crates/transcribe/**` (speaker models, words, diarizer, `speakers.rs`, `examples/recording_bench.rs`) | (`ipc-types.ts`, `api.ts`, `mock/**`, `state/**`, screens, components, tests, screenshots) |
| `crates/vault-core/**` (`recordings.rs`, schema 6, `vault.rs` hooks, timeline, tests) | |
| `crates/case-assistant/**`, `crates/case-review/**`, `crates/export-engine/**` | |
| `apps/desktop/src-tauri/**`: `types.rs`, `commands.rs`, `recordings.rs` (new), `sources.rs`, `transcription.rs`, `overnight.rs`, `review.rs`, `export.rs`, `assistant.rs`, `core.rs`, `config.rs`, `lib.rs`, `build.rs`, `capabilities/recordings.json` (new), `tauri.conf.json` (CSP), `Cargo.toml`, `tests/recordings.rs` (new) | |
| root `Cargo.toml` (`ingest-recordings` in members and `[workspace.dependencies]`), `Cargo.lock` | |
| `.github/workflows/windows.yml`, `.github/scripts/**` | |
| `docs/CONTRACT.md` (new sections), `INSTALL-WINDOWS.md` (download size) | |

This file: either builder, only under "Contract changes". Integration: merge BACKEND, then UI;
no file is touched by both.

## 9. Windows CI: the only place models run (BACKEND)

In `.github/workflows/windows.yml` (it runs on the public build copy):

1. `package` job: also `cargo build --release -p transcribe --example recording_bench` and
   upload `recording_bench.exe` with the bench binaries.
2. `bench.py fetch` also downloads the three speaker files (SHA-256 checked).
3. Step "Make a fictional two-voice conversation (Windows text to speech)" (pwsh,
   `System.Speech`): pick two installed voices, preferring one `Male` and one `Female`
   (Microsoft David and Microsoft Zira on the runner); fail clearly when fewer than two are
   installed. Eight alternating turns between Alex Example and Jordan Sample about pickups,
   homework and a dentist appointment (fictional), each 3 to 8 s, rate -1, written as separate
   16 kHz mono 16-bit WAVs; a Python step joins them with 0.7 s of silence and writes
   `two-voices.wav` plus `two-voices-truth.json` (`[{voice: "A"|"B", start_ms, end_ms,
   text}]`).
4. Step "Two-voice test": `recording_bench.exe <models> two-voices.wav` loads Parakeet and the
   speaker files with 4 threads, runs exactly the app's pipeline (`transcribe_words`,
   `Diarizer::diarize`, `split_turns`, `join_turns`) and prints one JSON line `{audio_s,
   transcribe_s, separate_s, voices, turns: [{voice, start_ms, end_ms, text}]}`.
   `.github/scripts/recordings_ci.py` asserts: `voices == 2`; mapping each truth voice to the
   app voice that covers most of its time, the two map to different voices; at least 7 of 8
   truth turns have their majority time on the right voice; at least 90% of truth speech time
   is on the right voice; every turn's text is non-empty. On failure it prints the truth and
   the turns side by side.
5. `bench.json` gains `s_per_separate_minute = separate_s / (audio_s / 60)` (measured) and
   the x1.5 value in the "her" block on runners with 4 or more threads (x1.0 otherwise, as for
   the other numbers); the job summary shows it. `DEFAULT_SPEED.s_per_separate_minute` takes
   that x1.5 value.

Measured (run 47197304162, 2026-12-03, Windows Server 2025, 4 logical CPUs): the two-voice
test passed with 2 voices found, 8 of 8 turns on the right voice and 98.1% of speech time on
the right voice. The 58.7 s conversation took 7.5 s to listen to and 6.5 s to tell the voices
apart: `s_per_separate_minute` 6.61 (9.915 at x1.5), `s_per_audio_minute` 7.73 (11.6).

6. Known limits, recorded and never asserted (`recordings_ci.py report`, merged into
   `bench.json` as `recordings_known_limits` and shown in the job summary): **quick turns**
   (the same conversation with 0.15 s between turns), **same gender** (two different installed
   voices of one gender, names compared without " Desktop", which is the same voice; one voice
   at two rates stands in when the runner has only one per gender) and **an hour-long file**
   (the conversation 60 times with 0.7 s gaps, run through PowerShell to time it and read its
   peak working set). The hour-long step fails only when peak memory is over 6144 MB.

Measured (run 47216741265, 2026-12-03): quick turns passed the two-voice bar (8 of 8 turns,
96.8% of speech time). The hour-long file (59.4 min, 480 turns) kept 480 of 480 turns and
98.3% of speech time on the right voice, took 919 s end to end (7.2 s per audio minute to
listen, 8.2 s to tell voices apart: linear with length) and peaked at 1401 MB. The
same-gender test in that run compared one voice with itself (fixed since). Run 47230380670
(c85a8ea) measured two different male voices (David and Mark): 8 of 8 turns and 92.6% of speech
time on the right voice.

Unit tests of the pure parts (`speakers.rs`, `ingest-recordings`, vault-core, case-review,
case-assistant, export-engine) need no model and run in the `cargo test` job (and locally under
section 0's limits).

## 10. Done means

**BACKEND**
- Locally (section 0 limits): `taskpolicy -b cargo clippy -j 2 -p <crate> --all-targets -- -D
  warnings` and `taskpolicy -b cargo test -j 2 -p <crate>` for each crate touched;
  `cargo fmt --all --check`.
- On the public build copy: every Windows job green, including the two-voice test, and
  `bench.json` showing `s_per_separate_minute`; `DEFAULT_SPEED` updated from it.
- `tests/recordings.rs` (desktop, fake speech and speaker engines behind the existing
  `SpeechEngine` test hooks, no models): add files (one duplicate, one with a file-name time,
  one with only a file date), import Voice Memos from a test backup (`ios_backup::testkit`)
  with one listed-but-missing row, listen with a fake engine returning words and spans, the
  card shows a suggestion after a confirmation in an earlier recording, decide and undo,
  correct a time, an exhibit with audio, transcript, speaker key, custody JSON v4 entries and
  SHA256SUMS line, no embedding anywhere in the exhibit folder or audit log, `verify()` green
  and then red after tampering a separation row.
- Ask retrieval finds a word spoken only in a recording, labels it "(recorded conversation)",
  and `verify()` drops a sentence that gives an unconfirmed voice's quote to a named person,
  plus the three bypass tests of section 5.1 (pronoun/role, mixed citation, unlabelled).
- Safety: the danger-cue tests of sections 5.1 and 5.2 (dated and undated recordings, Ask).
- Overlay tamper tests and the time-source PDF tests (sections 3 and 5.3); the format
  fixtures and the two-layer `.qta` mix (section 4.6a); `CloudRecordings.db` under
  `MediaDomain` (section 2.1); `EVB2` streaming blobs (section 2.2).
- Ported Sage tests (sections 4.4 and 4.6) pass.

**UI**
- `taskpolicy -b npm run build`, `npm run test`, `npm run contrast` green locally and in CI.
- vitest: step 1 card states (backup with recordings, without, files only), the consent note
  (new wording) present on both ways and not blocking, Who is speaking? (Yes disabled and
  reading "Play to check" before the clip plays, enabled after; No, Undo, all decided line),
  the player seeking to a turn and stopping at a clip end (with a fake audio element), the
  Original-to-Windows fallback, recording source chips in Ask, exhibit options defaults and
  the consent note under the Recordings list (absent when no recording is chosen), the first
  window's headline and Voice Memos line.
- Screenshots at 1366x768 and 200% (generated by the CI UI job, not locally if it needs a
  browser run heavier than the tests): step 1 with recordings, add JobCard after state with a
  time check, Who is speaking?, recording page, Ask with a recording chip, exhibit options.

## Contract changes

- 2026-12-03 (review round, before either builder started; both follow it): first window words
  (1.1a); consent note wording and shown at the exhibit step (1.1, 7.8); "Play to check" before
  a suggested Yes and "suggested by voice matching" in the PDF key (1.4, 5.3); time sources
  printed beside every recording time, "This time is right", disagreeing sources set
  `needs_check` (1.5, 2.2, 3, 5.3, 6); overlays replayed from the audit log in `verify()` and
  `recording_time_cleared` defined (3); `transcript_sha256` on separations, `save_listening`
  in one transaction, stale turns never exported, turn ids by time range (3, 4.7, 5.2, 5.3);
  `recording_quote_ok` replaces `speaker_matches` for recordings (5.1); danger cues scanned in
  every recording transcript and in Ask items (5.1, 5.2); streaming `EVB2` blobs, nothing
  skipped under 16 GB, Original playback only up to 150 MiB, MP3/ADTS in Windows mode (2.2,
  6.2, 6.4); format fixtures and multi-track mixing (4.6a); both databases looked for in every
  domain (2.1).

- 2026-12-03 (BACKEND, while building; UI please mirror): `VoiceMemosFound.database_hashes`
  (the Voice Memos databases' SHA-256, for custody); `RecordingTurnText` gains `end_ms` and
  `may_flag` (informational; FLAG gating stays on the who prefix) and `ReviewRecordings` gains
  `no_date` (5.2); vault-core `recording_turns(id)` gives one recording's turns with decisions
  (transcript segments as voice 0 when not separated or stale); the `speaker_card` command's
  Rust function is `recordings::speaker_card` and the pure builder `build_speaker_card`;
  `PersonChoice.messages` is 0 for now (people sorted by name). `bench.py run` takes an
  optional 7th argument, the `recording_bench` JSON, for `s_per_separate_minute`.

- 2026-12-03 (UI builder; BACKEND follows it): (a) the section 6 error codes are new
  `desktop::ErrorCode` variants, so on the wire they are PascalCase like the existing ones:
  `TooLong`, `SpeakersMissing`, `ModelMissing`, `UnsupportedAudio`, `Decode`, `Locked`
  (`NotFound` and `Busy` already exist); (b) `case_review::ReviewSection` gains `Recordings`,
  between `VoiceNotes` and `Checks`, for the morning review's "Recorded conversations" section
  (5.2); (c) `OvernightCounts` gains `recordings_relisten_named: u64`, the recordings that will
  be listened to again although she already named their voices, so the overnight before state
  can show the "Listening again ... clears your choices" line of 1.2 (0 = no line). UI-only, no
  backend change: every new TS field stays optional (`?:`) until the backend lands, so today's
  backend still type-checks; the import job's `info` carries the chosen Voice Memos count for
  the progress words; `pickFiles` for recordings filters on the extension list of 1.1; the
  timeline's "Matched in a machine transcript" line reads `TimelinePage.transcript_matches` (3).

- 2026-12-03 (wiring, after both merges): the backend follows the UI builder's entry (PascalCase
  error codes, `ReviewSection::Recordings`, `recordings_relisten_named`). `PersonChoice.messages`
  now counts the messages each person sent (vault-core `messages_by_sender()`), people sorted by
  that count, then name. `ImportDone.recordings` is `{added, already_present,
  listed_not_in_backup}` or null when no Voice Memos were chosen; a Voice Memos only import
  returns a zero message summary whose `record_id` is the recordings' own extraction record.
  `recording_audio` uses the mode the last `recording_playback` call chose for that recording
  (so "Play in parts" sticks) and calls it with `force_windows: false` when there was none.
  `TranscribeStatus` gains `speakers_present`, `speakers_download_bytes`,
  `speakers_attribution`, `recordings_total`, `recordings_listened`; downloading or importing
  the speech files also brings the speaker files, and removing them removes both. Test-only:
  vault-core `testkit_execute(sql)` (feature `testkit`) to tamper with a test vault.

- 2026-12-03 ("A person in the case", BACKEND and UI together, one builder): a case with
  recordings but no messages from the other parent had nobody to pick on "Who is speaking?", so
  the other parent's words became "Someone else: Alex": no FLAG in Patterns, no role or pronoun
  in Ask, "Someone else" in the exhibit, and no voice print. Now:
  - **What she sees (1.4).** "A person in the case..." is always among the choices (it replaces
    the "Someone else in the case..." menu). It opens a name field under the choices: "Who is
    Voice 2? Type their name.", the button **"Add Alex Example"** (disabled while empty), Cancel,
    the line "They become a choice on every recording in this case.", and "Or choose:" with the
    people not shown as buttons. People she named come first as one-tap buttons on every later
    card (all of them, then at most 3 message people). A typed name that someone in the case
    already has turns the button into **"Use Alex Example"** with "Alex Example is already in
    your case." (never a twin; the backend offers the same back as `existing`). Names refused
    in plain words: "Type the person's name." (empty or spaces), "That name is too long. Use 80
    letters or fewer.", "For your own voice, choose Me." (me/you/I), "Type the person's name,
    for example Alex Example." (no letter, "Voice 2", "Someone else...", "Not sure...",
    brackets: words that would read like an unconfirmed voice). A voice named as a typed person
    shows **"Fix the name"** (a field with "Save the name"; "The new name shows on every
    recording and in exhibits you make from now on."). Undo works as for every choice; the
    person stays in the case.
  - **Vault schema 7 (3).** `case_people (key TEXT PRIMARY KEY /* "person-<uuid v4>" */, name
    TEXT NOT NULL, added_utc TEXT NOT NULL)`, `UPGRADE_6_TO_7` (no existing row changed; the
    upgrade first checks the raw, transcript, review, recording and speaker digests and records
    `schema_upgraded {from: "6", to: "7", pre_upgrade_digest_matched, ...}`). An overlay like her
    decisions, never the raw `handles` table (no extraction record is made up, `raw_digest` is
    untouched, a typed person is never merged with a handle, also not when she later imports
    messages from the same person). `add_case_person(name)` audits `case_person_added {key,
    name}`, `rename_case_person(key, name)` audits `case_person_renamed {key, previous_name,
    name}` (same name: nothing written), each write and its event in one transaction; both refuse
    a bad name or a name someone else in the case has. `decide_speaker` accepts
    `SpeakerChoice::Person { handle_key }` with either a handle key or a typed person's key, so
    voice prints (`who_key` `"handle:person-<uuid>"`) and suggestions ("Looks like Alex Example.
    Right?") work unchanged. `person_names()` (handles and typed people) is what every reader of
    a speaker's name now uses: the desktop speaker card and recording page, the overnight month
    pass (so `may_flag` and `check_batch` accept a FLAG on that person's turn), Ask (`Names`, so
    `recording_quote_ok` accepts "Alex Example said ..." for their turn and refuses it for hers),
    and exhibits (speaker key "Voice 2: Alex Example (confirmed by the case owner on ...)").
    `verify()` replays `case_person_added` / `case_person_renamed` and compares `case_people`
    both ways: `case_people_checked`, `case_people_mismatched: Vec<String>` (keys; part of
    `is_ok()`).
  - **IPC (6).** `PersonChoice.typed: bool` (`#[serde(default)]`; typed people first in
    `SpeakerCard.people`). New commands `speaker_name_person { recording_id, voice, name } ->
    NamedPerson { card: SpeakerCard, existing: Option<PersonChoice> }` (adds the person and
    decides the voice as them; with `existing` set nothing was added or decided) and
    `person_rename { handle_key, name } -> PersonChoice` (typed people only; a message person:
    "This name comes from your messages, so it can't be changed here."). Errors `InvalidInput`
    with the words above.
  - **Custody JSON (5.3).** Each voice gains `name_typed_by_case_owner: bool` (true for a typed
    person). No other export change.
  - Tests: vault-core `tests_people.rs` (add, prints, words, no twin of a handle, rename audited,
    tamper: changed, deleted and extra rows, upgrade 6 -> 7 and tampering before it); desktop
    `tests/recordings.rs` `a_recordings_only_case_names_a_person_by_typing` (the card, plain
    words, add with a typo and fix it, no twin, suggestion on the second recording, exhibit
    speaker key and custody, a FLAG accepted by `check_batch`, Ask verify kept for their turn
    and dropped for hers, `verify()` red after the name is changed); vitest "A person in the
    case..." (words, buttons, the field, "Use ...", "Fix the name", the mock backend). Mock:
    `&people=none` hides the message people.

- 2026-12-03 ("A person in the case", review fixes; BACKEND and UI together). Supersedes "the
  person stays in the case" above.
  - **Undo after Add (1.4).** Undo of a voice decided by "Add <name>" on the same card undoes the
    voice, then calls `person_remove`, which takes the person out of the case when no speaker
    decision or voice print names them (a misspelled name is not left on every card). Vault
    `remove_case_person(key)` audits `case_person_removed {key, name}` (refused while named:
    "<name> is named on a recording, so they stay in this case."); `verify()` replays it, so a
    removed person put back behind the vault's back is a `case_people_mismatched` key.
  - **Near names (1.4, UI only).** A typed name sharing a whole word with someone in the case
    ("Alex" and "Alex Example") shows "Is this Alex Example? [Use Alex Example] If not, press
    Add." Add stays; the vault's twin rule stays exact.
  - **Same name twice (1.4).** A typed person and a message person with the same name are never
    merged; their buttons read "Alex Example (you typed)" and "Alex Example (messages)". A
    rename refused because the name is taken says what to do next ("That Alex Example is from
    your messages. To use them for this voice, press Change and choose Alex Example instead.").
  - **Fix the name says what it changes (1.4).** `PersonChoice.recordings: u64`
    (`#[serde(default)]`; `Vault::person_recording_counts`). The form says "The new name shows
    on all 3 recordings with this person, and in exhibits you make from now on." and offers "Is
    this voice someone else? Choose who it is instead" (opens the choices: reassigning one voice
    never goes through a rename).
  - **Renames in exhibits (5.3).** `Vault::case_people_history() -> key -> Vec<NameSince {name,
    from_utc}>` (replayed from the audit log). `RecordingExhibit.typed_people` carries it. A
    voice decided before a rename prints the name she confirmed: "Voice 2: Alex Example
    (confirmed by the case owner on March 20, 2025 as Alex Exmaple; name corrected on December
    3, 2026)". Custody JSON: each voice gains `name_history: [{name, from_utc}]` (typed people;
    `null` otherwise), and `name_typed_by_case_owner` is decided by the `case_people` table.
  - **No label as a name (1.4).** `speaker_name_person` and `person_rename` refuse a name that
    `case_assistant::name_labels_a_person` finds ("Narcissist", "My abusive ex"): "Type their
    name, not a description of them. For example, Alex Example." (`NAME_IS_A_LABEL`). The UI
    mirrors the lists (`LABEL_WORDS`, `LABEL_STEMS`, `LABEL_PHRASES`; a vitest keeps them equal
    to `labels.rs`).
  - **Invisible characters.** `tidy_person_name` / `tidyPersonName` drop Unicode format
    characters (category Cf: zero-width spaces, direction marks and isolates, BOM, soft hyphen);
    zero-width joiner and non-joiner stay inside a word (Persian) and go at its edges.
  - **People by table, not by key shape.** `decide_speaker` accepts a key found in `handles` or
    `case_people` (a message handle's raw address can start with `person-`);
    `Vault::is_case_person(key)` decides what is hers to rename or remove.
  - **Pages.** The recording page keeps "Who is speaking?" open after the choice that completes
    it (Undo, "Fix the name", the Done line) until "Show the transcript with these names". Step 1
    keeps "Who is speaking? N recordings need you" with a "Who is speaking?" button while any
    recording still needs her.
  - Tests: vault-core `tests_people.rs` (undo then remove, audited, tamper after remove;
    invisible characters; name history; a `person-...` handle stays a handle; rename refusal's
    next step); export-engine `a_renamed_typed_person_shows_the_name_she_confirmed`; desktop
    `a_recordings_only_case_names_a_person_by_typing` (labels refused, Undo after Add removes,
    custody `name_history`, PDF "as Alex Exmaple; name corrected on"); case-assistant
    `a_label_is_not_a_name`; vitest "A person in the case…: after the first review".
