//! The vault database schema.
//!
//! Raw tables (`extraction_records`, `handles`, `chats`, `chat_participants`, `messages`,
//! `message_sources`, `attachments`, `blobs`, `import_notes`, `documents`,
//! `document_sources`) are written only by imports and schema upgrades.
//! The overlay tables (`tags`, `notes`, `document_dates`) hold the user's own work and never
//! touch raw rows. `transcripts` holds derived data (machine transcripts of audio attachments,
//! made on this computer); it never touches raw rows either. `audit_log` is append-only and
//! hash-chained.
//!
//! Schema 5 adds the overnight review (docs/OVERNIGHT.md section 3): run bookkeeping
//! (`review_runs`, `review_units`, not evidence), derived review data (`document_texts`,
//! `review_answers`, `review_months`, `pattern_candidates`, digested as `review_digest`) and her
//! decisions on pattern candidates (`pattern_decisions`, an overlay like tags).
//!
//! A new vault runs [`SCHEMA`] (the version 2 layout), then [`UPGRADE_2_TO_3`],
//! [`UPGRADE_3_TO_4`] and [`UPGRADE_4_TO_5`], so a new vault and an upgraded one have exactly
//! the same tables and column order.

/// Schema version stored in `case_meta`.
pub(crate) const SCHEMA_VERSION: &str = "7";

/// Upgrades a version 1 database (no `attachments.bytes_status`) to version 2. Rows whose
/// file was not in the source become `not_in_source`; every other row keeps `stored`, and
/// `Vault::verify` reports any of them whose bytes the vault does not actually hold.
pub(crate) const UPGRADE_1_TO_2: &str = "
ALTER TABLE attachments ADD COLUMN bytes_status TEXT NOT NULL DEFAULT 'stored';
UPDATE attachments SET bytes_status = 'not_in_source' WHERE missing = 1;
UPDATE case_meta SET value = '2' WHERE key = 'schema_version';
";

/// Upgrades a version 2 database to version 3: the unsent / Recently Deleted message fields,
/// imported documents (raw rows, their sources, a search index) and the user's document-date
/// overlay. Existing rows are not changed: the new message columns read as "not recorded".
/// The caller sets `schema_version` and writes the audit event in the same transaction.
pub(crate) const UPGRADE_2_TO_3: &str = r#"
ALTER TABLE messages ADD COLUMN unsent_utc TEXT;
ALTER TABLE messages ADD COLUMN recently_deleted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN deleted_utc TEXT;
CREATE INDEX messages_chat_order ON messages(chat_key, sent_utc, source_rowid, id);

ALTER TABLE import_notes ADD COLUMN document_id TEXT;

CREATE TABLE documents (
    seq                  INTEGER PRIMARY KEY,
    id                   TEXT NOT NULL UNIQUE,
    -- One document per distinct set of bytes.
    sha256               TEXT NOT NULL UNIQUE,
    size_bytes           INTEGER NOT NULL,
    original_name        TEXT NOT NULL,
    original_path        TEXT NOT NULL,
    -- Short label for filtering ('pdf', 'email', 'image', ...); kind_json is the exact value.
    kind                 TEXT NOT NULL,
    kind_json            TEXT NOT NULL,
    mime_type            TEXT,
    title                TEXT NOT NULL,
    text                 TEXT,
    text_method_json     TEXT NOT NULL,
    document_date_utc    TEXT,
    date_source_json     TEXT,
    detected_dates_json  TEXT NOT NULL,
    email_json           TEXT,
    page_count           INTEGER,
    local_path           TEXT,
    notes_json           TEXT NOT NULL,
    -- 'stored' (encrypted blob under sha256), 'not_offered', 'hash_mismatch' or 'unreadable'.
    bytes_status         TEXT NOT NULL,
    content_sha256       TEXT NOT NULL,
    first_record_id      TEXT NOT NULL REFERENCES extraction_records(id)
);
CREATE INDEX documents_date ON documents(document_date_utc);
CREATE INDEX documents_kind ON documents(kind);

-- Every import record that brought a document. document_json is kept for every record after
-- the first (it names the other file the same bytes came from).
CREATE TABLE document_sources (
    document_seq    INTEGER NOT NULL REFERENCES documents(seq),
    record_id       TEXT NOT NULL REFERENCES extraction_records(id),
    content_sha256  TEXT NOT NULL,
    document_json   TEXT,
    PRIMARY KEY (document_seq, record_id)
);

CREATE VIRTUAL TABLE document_fts USING fts5(
    title, body, names,
    tokenize = 'unicode61 remove_diacritics 2'
);

-- Overlay: a date the user gave a document. The raw row keeps the date found at import.
CREATE TABLE document_dates (
    document_id   TEXT PRIMARY KEY,
    date_utc      TEXT NOT NULL,
    source_json   TEXT NOT NULL,
    set_at_utc    TEXT NOT NULL
);
"#;

/// Upgrades a version 3 database to version 4: machine transcripts of audio attachments
/// (derived data, keyed by the audio's SHA-256 and the model that made them) and their search
/// index. No existing row is changed. The caller sets `schema_version` and writes the audit
/// event in the same transaction.
pub(crate) const UPGRADE_3_TO_4: &str = r#"
CREATE TABLE transcripts (
    id                 INTEGER PRIMARY KEY,
    -- SHA-256 of the audio bytes (an attachment's sha256; the vault holds them as a blob).
    attachment_sha256  TEXT NOT NULL,
    model_id           TEXT NOT NULL,
    text               TEXT NOT NULL,
    language           TEXT,
    segments_json      TEXT NOT NULL,
    engine             TEXT NOT NULL,
    duration_ms        INTEGER NOT NULL,
    created_utc        TEXT NOT NULL,
    -- SHA-256 of the transcript's JSON when it was saved; `Vault::verify` re-checks it.
    content_sha256     TEXT NOT NULL,
    -- 1 when part of the recording could not be decoded (some speech may be missing).
    incomplete         INTEGER NOT NULL DEFAULT 0,
    UNIQUE (attachment_sha256, model_id)
);

CREATE VIRTUAL TABLE transcript_fts USING fts5(
    body,
    tokenize = 'unicode61 remove_diacritics 2'
);
"#;

/// Upgrades a version 4 database to version 5: the overnight review (docs/OVERNIGHT.md section
/// 3). No existing row is changed. The caller sets `schema_version` and writes the audit event
/// in the same transaction.
pub(crate) const UPGRADE_4_TO_5: &str = r#"
-- Bookkeeping for overnight runs (not evidence; not digested).
CREATE TABLE review_runs (
    id              TEXT PRIMARY KEY,
    state           TEXT NOT NULL,
    stop_reason     TEXT,
    started_utc     TEXT NOT NULL,
    updated_utc     TEXT NOT NULL,
    finished_utc    TEXT,
    opened_utc      TEXT,
    stage           TEXT NOT NULL,
    plan_json       TEXT NOT NULL,
    review_json     TEXT
);
CREATE TABLE review_units (
    run_id          TEXT NOT NULL REFERENCES review_runs(id),
    unit_key        TEXT NOT NULL,
    stage           TEXT NOT NULL,
    state           TEXT NOT NULL,
    detail          TEXT,
    ms              INTEGER NOT NULL,
    finished_utc    TEXT NOT NULL,
    PRIMARY KEY (run_id, unit_key)
);

-- Derived data (digested as review_digest; every save audited).
CREATE TABLE document_texts (
    document_id     TEXT PRIMARY KEY,
    method          TEXT NOT NULL,
    text            TEXT NOT NULL,
    created_utc     TEXT NOT NULL,
    content_sha256  TEXT NOT NULL
);
CREATE TABLE review_answers (
    run_id          TEXT NOT NULL REFERENCES review_runs(id),
    starter_id      TEXT NOT NULL,
    text            TEXT NOT NULL,
    sources_json    TEXT NOT NULL,
    removed_count   INTEGER NOT NULL,
    items_considered INTEGER NOT NULL,
    safety          INTEGER NOT NULL,
    model_id        TEXT NOT NULL,
    created_utc     TEXT NOT NULL,
    content_sha256  TEXT NOT NULL,
    PRIMARY KEY (run_id, starter_id)
);
CREATE TABLE review_months (
    run_id          TEXT NOT NULL REFERENCES review_runs(id),
    month           TEXT NOT NULL,
    batch           INTEGER NOT NULL,
    fingerprint     TEXT NOT NULL,
    notes_json      TEXT NOT NULL,
    message_count   INTEGER NOT NULL,
    safety          INTEGER NOT NULL,
    model_id        TEXT NOT NULL,
    created_utc     TEXT NOT NULL,
    content_sha256  TEXT NOT NULL,
    PRIMARY KEY (run_id, month, batch)
);
CREATE TABLE pattern_candidates (
    message_guid    TEXT NOT NULL,
    category        TEXT NOT NULL,
    quote           TEXT NOT NULL,
    first_run_id    TEXT NOT NULL,
    model_id        TEXT NOT NULL,
    created_utc     TEXT NOT NULL,
    content_sha256  TEXT NOT NULL,
    PRIMARY KEY (message_guid, category)
);
CREATE INDEX review_months_month ON review_months(month);

-- Her decisions (overlay, like tags; audited, not digested as derived data).
CREATE TABLE pattern_decisions (
    message_guid    TEXT NOT NULL,
    category        TEXT NOT NULL,
    decision        TEXT NOT NULL,
    decided_utc     TEXT NOT NULL,
    PRIMARY KEY (message_guid, category)
);
"#;

/// Upgrades a version 5 database to version 6: recorded conversations (docs/RECORDINGS.md
/// section 3). Raw rows (`recordings`, `recording_sources`, digested as `recording_digest`),
/// derived speaker separations (`speaker_separations`, digested as `speaker_digest`) and her
/// decisions (`recording_times`, `speaker_decisions`, `voice_prints`; overlays replayed from the
/// audit log by `Vault::verify`). No existing row is changed. The caller sets `schema_version`
/// and writes the audit event in the same transaction.
pub(crate) const UPGRADE_5_TO_6: &str = r#"
CREATE TABLE recordings (
    id               TEXT PRIMARY KEY,
    sha256           TEXT NOT NULL UNIQUE,
    file_name        TEXT NOT NULL,
    extension        TEXT,
    size_bytes       INTEGER NOT NULL,
    origin           TEXT NOT NULL,
    title            TEXT NOT NULL,
    recorded_utc     TEXT,
    time_source      TEXT NOT NULL,
    time_note        TEXT,
    needs_time_check INTEGER NOT NULL DEFAULT 0,
    duration_ms      INTEGER,
    recently_deleted INTEGER NOT NULL DEFAULT 0,
    source_row_json  TEXT,
    first_record_id  TEXT NOT NULL,
    imported_utc     TEXT NOT NULL
);
CREATE TABLE recording_sources (
    recording_id  TEXT NOT NULL,
    record_id     TEXT NOT NULL,
    source_path   TEXT NOT NULL,
    PRIMARY KEY (recording_id, record_id, source_path)
);

CREATE TABLE speaker_separations (
    recording_id         TEXT PRIMARY KEY,
    transcript_model_id  TEXT NOT NULL,
    transcript_sha256    TEXT NOT NULL,
    segmentation_id      TEXT NOT NULL,
    embedding_id         TEXT NOT NULL,
    engine               TEXT NOT NULL,
    separation_json      TEXT NOT NULL,
    created_utc          TEXT NOT NULL,
    content_sha256       TEXT NOT NULL
);

CREATE TABLE recording_times (
    recording_id   TEXT PRIMARY KEY,
    recorded_utc   TEXT NOT NULL,
    confirmed_only INTEGER NOT NULL DEFAULT 0,
    set_utc        TEXT NOT NULL
);
CREATE TABLE speaker_decisions (
    recording_id    TEXT NOT NULL,
    voice           INTEGER NOT NULL,
    choice_json     TEXT NOT NULL,
    via_suggestion  INTEGER NOT NULL,
    decided_utc     TEXT NOT NULL,
    PRIMARY KEY (recording_id, voice)
);
CREATE TABLE voice_prints (
    id            INTEGER PRIMARY KEY,
    who_key       TEXT NOT NULL,
    embedding_id  TEXT NOT NULL,
    dim           INTEGER NOT NULL,
    embedding     BLOB NOT NULL,
    recording_id  TEXT NOT NULL,
    voice         INTEGER NOT NULL,
    created_utc   TEXT NOT NULL,
    UNIQUE (recording_id, voice)
);
"#;

pub(crate) const SCHEMA: &str = r#"
CREATE TABLE case_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE extraction_records (
    id                TEXT PRIMARY KEY,
    tool_name         TEXT NOT NULL,
    tool_version      TEXT NOT NULL,
    extracted_at_utc  TEXT NOT NULL,
    source_kind       TEXT NOT NULL,
    source_path       TEXT NOT NULL,
    imported_at_utc   TEXT NOT NULL,
    record_json       TEXT NOT NULL
);

CREATE TABLE handles (
    key              TEXT PRIMARY KEY,
    raw              TEXT NOT NULL,
    display_name     TEXT,
    service_json     TEXT,
    first_record_id  TEXT NOT NULL REFERENCES extraction_records(id)
);

CREATE TABLE chats (
    guid             TEXT PRIMARY KEY,
    display_name     TEXT,
    is_group         INTEGER NOT NULL,
    service_json     TEXT NOT NULL,
    first_record_id  TEXT NOT NULL REFERENCES extraction_records(id)
);

CREATE TABLE chat_participants (
    chat_guid   TEXT NOT NULL REFERENCES chats(guid),
    handle_key  TEXT NOT NULL,
    position    INTEGER NOT NULL,
    PRIMARY KEY (chat_guid, handle_key)
);
CREATE INDEX chat_participants_handle ON chat_participants(handle_key);

CREATE TABLE messages (
    id                    INTEGER PRIMARY KEY,
    guid                  TEXT NOT NULL,
    chat_guid             TEXT,
    -- chat_guid or '' so the uniqueness rule also covers messages without a chat.
    chat_key              TEXT NOT NULL,
    source_rowid          INTEGER NOT NULL,
    sender                TEXT,
    is_from_me            INTEGER NOT NULL,
    service_json          TEXT NOT NULL,
    sent_utc              TEXT NOT NULL,
    delivered_utc         TEXT,
    read_utc              TEXT,
    edited_utc            TEXT,
    text                  TEXT,
    subject               TEXT,
    edit_history_json     TEXT NOT NULL,
    unsent                INTEGER NOT NULL,
    unsent_parts          INTEGER NOT NULL,
    reply_to_guid         TEXT,
    tapbacks_json         TEXT NOT NULL,
    attachment_guids_json TEXT NOT NULL,
    content_sha256        TEXT NOT NULL,
    first_record_id       TEXT NOT NULL REFERENCES extraction_records(id),
    UNIQUE (chat_key, guid)
);
CREATE INDEX messages_sent ON messages(sent_utc, source_rowid);
CREATE INDEX messages_guid ON messages(guid);
CREATE INDEX messages_chat ON messages(chat_guid);
CREATE INDEX messages_sender ON messages(sender);

-- Every extraction that contained a message. message_json is kept only when that
-- extraction's copy differed from the stored one (later edits, new tapbacks, ...).
CREATE TABLE message_sources (
    message_id      INTEGER NOT NULL REFERENCES messages(id),
    record_id       TEXT NOT NULL REFERENCES extraction_records(id),
    content_sha256  TEXT NOT NULL,
    message_json    TEXT,
    PRIMARY KEY (message_id, record_id)
);

CREATE VIRTUAL TABLE message_fts USING fts5(
    text, subject, sender_name,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE attachments (
    guid                TEXT PRIMARY KEY,
    message_guid        TEXT NOT NULL,
    device_path         TEXT,
    transfer_name       TEXT,
    mime_type           TEXT,
    uti                 TEXT,
    size_bytes          INTEGER,
    sha256              TEXT,
    local_path          TEXT,
    rendition_path      TEXT,
    rendition_mime_type TEXT,
    rendition_sha256    TEXT,
    missing             INTEGER NOT NULL,
    first_record_id     TEXT NOT NULL REFERENCES extraction_records(id),
    -- What the vault holds for the original file: 'stored' (encrypted blob under sha256),
    -- 'not_in_source', 'hash_mismatch' or 'unreadable' (no bytes; sha256 is NULL).
    bytes_status        TEXT NOT NULL DEFAULT 'stored'
);
CREATE INDEX attachments_message ON attachments(message_guid);

CREATE TABLE blobs (
    sha256          TEXT PRIMARY KEY,
    size_bytes      INTEGER NOT NULL,
    stored_at_utc   TEXT NOT NULL
);

CREATE TABLE import_notes (
    id               INTEGER PRIMARY KEY,
    record_id        TEXT NOT NULL REFERENCES extraction_records(id),
    at_utc           TEXT NOT NULL,
    message_guid     TEXT,
    attachment_guid  TEXT,
    note             TEXT NOT NULL
);

CREATE TABLE tags (
    id             INTEGER PRIMARY KEY,
    message_guid   TEXT NOT NULL,
    tag            TEXT NOT NULL,
    added_at_utc   TEXT NOT NULL,
    UNIQUE (message_guid, tag)
);
CREATE INDEX tags_tag ON tags(tag);

CREATE TABLE notes (
    id              INTEGER PRIMARY KEY,
    message_guid    TEXT NOT NULL,
    body            TEXT NOT NULL,
    created_at_utc  TEXT NOT NULL
);
CREATE INDEX notes_message ON notes(message_guid);

CREATE TABLE audit_log (
    seq          INTEGER PRIMARY KEY,
    at_utc       TEXT NOT NULL,
    action       TEXT NOT NULL,
    detail_json  TEXT NOT NULL,
    prev_hash    TEXT NOT NULL,
    hash         TEXT NOT NULL
);
"#;

/// Upgrades a version 6 database to version 7: people she names herself on a "Who is
/// speaking?" card (docs/RECORDINGS.md, contract change 2026-12-03 "A person in the case").
/// `case_people` is an overlay like her speaker decisions: not raw evidence, never touching the
/// raw `handles` table, and replayed from the audit log by `Vault::verify` (`case_person_added`,
/// `case_person_renamed`). A key is `person-<uuid v4>`, so it never equals a message handle
/// key, and a speaker decision names it exactly as it names a handle
/// (`SpeakerChoice::Person { handle_key }`). No existing row is changed. The caller sets
/// `schema_version` and writes the audit event in the same transaction.
pub(crate) const UPGRADE_6_TO_7: &str = r#"
CREATE TABLE case_people (
    key        TEXT PRIMARY KEY,
    name       TEXT NOT NULL,
    added_utc  TEXT NOT NULL
);
"#;
