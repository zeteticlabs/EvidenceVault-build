# Crate contract (Phase 1)

The spec is `docs/SPEC.md`. Phase 1 = a Rust CLI that turns an iPhone backup (plain or
encrypted) or a Mac `chat.db` into a court-ready, Bates-numbered PDF for chosen contacts and
dates, with a SHA-256 chain-of-custody cover sheet, stored in an encrypted case vault.

Shared types live in `crates/vault-core/src/model.rs` (`MessageExtraction`, `Message`,
`Attachment`, `Handle`, `Chat`, `ExtractionRecord`, `HashedFile`, `Sha256Hex`, ...) and the
hashing helpers in `crates/vault-core/src/hash.rs`. Crates talk to each other only through those
types and the APIs below. Signatures may change in detail (error types, extra fields), but keep
the shape so the CLI can wire them.

## Rules for every crate

- Never write to, lock, or create files next to a source (backup folder, sms.db, chat.db,
  AddressBook). Open sources read-only; copy to a work folder before SQLite touches them when a
  `-wal`/`-shm` might be created.
- Secrets (backup password, vault passphrase, derived keys) live in `secrecy::SecretString` /
  `zeroize::Zeroizing` and are never logged, printed, or put in error messages.
- No network access anywhere in Phase 1. Since the assistant (docs/AI-ASSISTANT.md): one exception, the model download she starts herself (Rust side, pinned HTTPS URL, SHA-256 checked). Case data never leaves the computer; the webview stays offline.
- Each crate passes `cargo fmt --check`, `cargo clippy -p <crate> --all-targets -- -D warnings`,
  and `cargo test -p <crate>`. No `unwrap()` on input-derived data outside tests.
- Do not edit the root `Cargo.toml` or another crate's files. Add dependencies to your own
  crate's `Cargo.toml` (use `workspace = true` for ones listed in the root table).
- Use a private target dir so parallel builds don't block: `CARGO_TARGET_DIR=target-<crate>`.

## vault-core (storage)

`Vault` is a folder: `vault.json` (case name, created time, KDF salt and parameters — no
secrets), `vault.db` (SQLCipher-encrypted SQLite with FTS5), `blobs/<sha256>.bin`
(AES-256-GCM encrypted attachment bytes, content-addressed by the plaintext SHA-256).

- Key: Argon2id(passphrase, salt) → 32-byte master key; HKDF-SHA256 subkeys for SQLCipher and
  for blobs. Wrong passphrase → a clear `WrongPassphrase` error.
- `Vault::create(dir, case_name, &SecretString) -> Result<Vault>`
- `Vault::open(dir, &SecretString) -> Result<Vault>`
- `import_extraction(&mut self, &MessageExtraction) -> Result<ImportSummary>`: stores the
  record, handles, chats, messages (with tapbacks/edits/attachments), copies each attachment's
  `local_path` (and rendition) into encrypted blobs after checking its SHA-256. Idempotent:
  importing the same message GUIDs again does not duplicate them.
- Queries: `extraction_records()`, `handles()`, `chats()`, `messages(&MessageQuery)` (filters:
  chat GUIDs, handle keys, `since`/`until`, FTS5 text query), `attachment(guid)`,
  `read_blob(&Sha256Hex) -> Result<Vec<u8>>` (verifies the hash on read).
- Overlay (never alters the raw rows): `add_tag(message_guid, tag)`, `tags_for(...)`,
  `add_note(...)`. Built-in tag presets from spec 5.3.
- Audit log: every write appends an event whose hash covers the previous event's hash
  (hash chain). `verify(&self) -> Result<VerifyReport>` re-hashes every blob and walks the chain.
- Transcripts (schema 4; derived data, never alters raw rows): `Transcript { text, language,
  segments: Vec<TranscriptSegment { start_ms, end_ms, text }>, engine, model_id, duration_ms,
  created_utc, incomplete }`, keyed by the audio's SHA-256 + model id. `incomplete` is true when
  part of the recording could not be decoded (some speech may be missing). `save_transcript(&Sha256Hex,
  &Transcript)` (the vault must hold the audio; same model replaces), `transcript_for(&Sha256Hex)`
  (newest), `delete_transcript(&Sha256Hex) -> u64`, `attachments_needing_transcripts() ->
  Vec<AudioAttachment>` (stored audio by MIME `audio/*`, `AUDIO_UTIS` or `AUDIO_EXTENSIONS`, one
  per SHA-256, none transcribed yet), `audio_attachments()` (the same list with transcribed ones
  too, for "N of M listened to"); `Transcript::content_sha256()` is the digest the audit log
  records for it (and exhibits print in the custody JSON). Message search (`MessageQuery.text`) and timeline search
  also match transcript words and return the message carrying the audio. Exhibit selection does
  NOT search text (it filters by chat, person, dates and tags). `TimelinePage.transcript_matches`
  and `messages_matched_by_transcript(text)` name the messages whose hit came from a machine
  transcript, so the UI marks them "matched in a machine transcript".
- Transcript notice (required): every display or export of transcript text shows
  `Transcript::notice()` beside it ("Machine transcript made on this computer by <model_id>
  (<engine>); it may contain errors and is not the original recording.", plus
  `TRANSCRIPT_INCOMPLETE_NOTICE` when `incomplete`). `TRANSCRIPT_NOTICE` is the short form for a
  search hit.
- Transcript integrity: `CaseOverview.transcripts` counts them. Saves and deletes are audited
  with `transcript_digest` (a digest of the transcripts table only); they never record a new
  `raw_digest`, so they cannot hide a change to the raw tables. A save or delete is refused
  (`VaultError::Corrupt`) when the transcripts table no longer matches its last recorded digest.
  `verify()` re-hashes every transcript (`transcripts_altered`) and reports
  `transcript_digest_matches`. Opening a schema 3 vault checks its raw tables against the last
  recorded `raw_digest` before upgrading; the `schema_upgraded` event records
  `pre_upgrade_digest_matched`, and when that is false `verify()` reports
  `raw_digest_matches = Some(false)` for good.
- Overnight review (schema 5, docs/OVERNIGHT.md section 3; derived data, never alters raw
  rows). Run bookkeeping: `begin_run(plan_json, stage) -> ReviewRun`, `review_run(id)`,
  `review_runs()` (newest first), `latest_finished_run()`, `set_run_state(id, state,
  stop_reason, stage)` (audits `review_paused` / `review_failed` / `review_finished`;
  `review_started` on begin), `touch_run`, `set_run_plan`, `save_review(id, json)`,
  `mark_review_opened(id)`, `review_units(run)`, `unit_done(run, key)`. Derived rows:
  `save_unit(run, &UnitSave { unit_key, stage, state, detail, ms, rows: Vec<ReviewRow> })`
  writes the rows (`DocumentText`, `Answer`, `Month`, `Candidate`), the unit row and one
  `review_saved {run_id, unit_key, review_digest}` event in ONE transaction;
  `copy_month(from, to, month, unit_key, stage)` copies a month's rows forward. Reads:
  `review_answers(run)`, `review_months(run)`, `pattern_candidates()`, `document_text(id)`,
  `document_texts()`, `documents_needing_text()`, `review_messages()`, `audio_notes()`,
  `last_import_utc()`. Decisions (an overlay like tags, audited, not digested):
  `pattern_decide(guid, category, Option<CandidateDecision>, tag)` (`Kept` adds the tag; undo
  removes it only if the decision added it). `record_review_copy(run, bytes)` audits
  `review_copy_saved`. Integrity: every derived row carries its own `content_sha256`; the four
  tables together are `review_digest()`, recorded in the audit log and kept apart from
  `raw_digest` and `transcript_digest`; a save is refused (`VaultError::Corrupt`) when they no
  longer match it; `verify()` reports `review_rows_checked`, `review_rows_altered`
  (`<table>/<key>`) and `review_digest_matches`, all part of `is_ok()`.

## transcribe

Offline speech to text for audio attachments. No vault knowledge beyond `vault_core::Transcript`.

- Model: `PARAKEET_V3_INT8` (`"parakeet-v3-int8"`, NVIDIA Parakeet TDT 0.6B v3, CC-BY-4.0,
  25 European languages), four files pinned by URL, size and SHA-256 (670,576,784 bytes in all),
  with licence and `attribution` text. `download_model(spec, models_root, progress, cancel)`
  (HTTPS, resumable, verified; the only network use, started by the user),
  `import_model(spec, from_dir, models_root, cancel)`, `model_present(models_root, spec)`.
- `decode(&AudioInput, cancel) -> Audio` (16 kHz mono f32): Opus in Ogg (WhatsApp) and in CAF
  (iMessage), AAC/M4A (Voice Memos), MP3, WAV, AIFF, CAF/PCM, FLAC; pure Rust (symphonia +
  opus-decoder). Undecodable input is an error, never a panic; sources are only read.
- `Audio { samples, skipped_packets, declared_ms, missing_ms }`; `Audio::is_incomplete()` is true
  when damaged packets were skipped, packet timestamps jump past missing audio, or the audio is
  more than 0.5 s and 5% shorter than the header declares. It sets `Transcript.incomplete`.
- `Transcriber::load(spec, model_dir)` (sherpa-onnx in-process, CPU, about 1 GB),
  `transcribe(&AudioInput, cancel) -> Transcript`; `TranscribeTask::spawn(Arc<Transcriber>,
  input)` runs it on a worker thread with `cancel()` / `wait()`. Audio over 30 s is cut at the
  quietest moment between 20 and 30 s; segments follow sentence ends.
- Native library: sherpa-onnx + onnxruntime are linked statically on every platform (no DLLs to
  ship). On Windows that is the `/MT` archive, matching the app's `+crt-static` Windows builds;
  `build.rs` refuses a Windows MSVC build without `crt-static`. The sherpa-onnx build script
  fetches the prebuilt archive from the v2.0.3 GitHub release without a checksum, so release and
  CI builds download it themselves, check it against `crates/transcribe/sherpa-onnx-archives.sha256`
  and set `SHERPA_ONNX_ARCHIVE_DIR` to that folder (CI: `.github/actions/sherpa-onnx-archive`, used by
  every Windows job). `examples/transcribe_bench.rs` prints load time and real-time factor for
  the CI speed benchmark (docs/OVERNIGHT.md).

## case-review

The overnight review's pure logic (docs/OVERNIGHT.md sections 2.5, 4 and 5). No vault, no
model, no I/O except `docx::write_new`.

- Categories: `PATTERN_CATEGORIES` (9: id, name, description, tag), `PATTERN_TAGS` (the 6 tags
  not in `TAG_PRESETS`), `categories()`.
- Batches: `plan_months(CaseText { messages, names, documents, tz }) -> Vec<MonthPlan>`,
  NEWEST month first; each month's lines in time order in the case time zone, voice-note
  transcripts and dated documents as their own lines, split at `BATCH_TOKENS` (2,000; a line
  counts `ceil(chars / 3) + 4`), labels `[S1]`.. restarting per batch; `Batch::unit_key()` is
  `month:YYYY-MM:<n>`; `MonthPlan.fingerprint` covers message GUIDs, transcript ids and document
  ids. `render_items(&Batch)`, `batch_count`.
- The month prompt: `MONTH_PROMPT` / `month_system_prompt(items)` (instructions first, so the
  worker keeps them cached), `MONTH_USER`, `LABEL_WORDS`, `SPEED_PROMPT` / `speed_prompt()`.
- Checks: `check_batch(output, &Batch) -> BatchResult { notes, flags, notes_dropped,
  flags_dropped, safety }`. A NOTE must cite labels of the batch, quote word for word, and use
  no `LABEL_WORDS`; a FLAG must name one of the 9 categories and exactly one message (not a
  document) with the right sender and date and a 2 to 60 word quote found word for word in it.
  Anything else is dropped and counted.
- Metrics (code only): `metrics(messages, names, &[CandidateFact], tz, PatternMetricsQuery) ->
  PatternMetrics` per person and month: messages, bursts, late-night messages, pressure runs,
  longest run, candidates and kept per category, for her and up to 4 other people.
- Estimate: `estimate(&OvernightCounts, &SpeedProfile) -> DurationRange` (the section 2.5
  formula; `.github/scripts/bench.py` uses the same one), `DEFAULT_SPEED`, `work_seconds`,
  `longer_than_a_night`.
- Review: `assemble(AssembleInput) -> MorningReview` (summary, answers, months oldest first,
  patterns, voice notes, things to check, the AI notice, the safety block when any danger cue
  appears), `count(n)` ("10,000"), `month_label("2024-06")`, `docx::review_docx` and
  `docx::write_new(dir, stem, bytes)` (never overwrites: "name (2).docx").

## ios-backup

- `default_backup_root() -> Option<PathBuf>` (macOS `~/Library/Application Support/MobileSync/Backup`,
  Windows `%APPDATA%\Apple Computer\MobileSync\Backup` and the Store-app location).
- `discover(root) -> Result<Vec<BackupSummary>>` from each folder's `Info.plist`,
  `Manifest.plist`, `Status.plist`: path, `DeviceInfo`, encrypted flag, last backup date.
- `Backup::open(path, Option<SecretString>) -> Result<Backup>`; errors `PasswordRequired`,
  `WrongPassword`, `UnsupportedBackup`. Encrypted backups: parse `BackupKeyBag` (TLV), derive the
  passcode key (PBKDF2-HMAC-SHA256 with DPSL/DPIC, then PBKDF2-HMAC-SHA1 with SALT/ITER), unwrap
  class keys (RFC 3394 AES key unwrap), unwrap `ManifestKey`, decrypt `Manifest.db` into the work
  folder. Per-file keys come from the `file` column's NSKeyedArchiver plist (`EncryptionKey`,
  `ProtectionClass`, `Size`); content is AES-256-CBC with a zero IV, trimmed to `Size`.
- `Backup::info()`, `Backup::source_hashes() -> Vec<HashedFile>` (Info/Manifest/Status plists,
  Manifest.db as on disk and decrypted).
- `Backup::find(domain, relative_path) -> Result<Option<FileEntry>>`,
  `Backup::list(domain, path_prefix) -> Result<Vec<FileEntry>>`.
- `Backup::extract(&FileEntry, dest: &Path) -> Result<HashedFile>`: copies (or decrypts) one file
  into `dest`; the hash is of the plaintext; for encrypted files also returns/records the
  ciphertext hash.
- Well-known paths: `HomeDomain` `Library/SMS/sms.db`, `HomeDomain`
  `Library/AddressBook/AddressBook.sqlitedb`, `MediaDomain` `Library/SMS/Attachments/...`.
- Work folder is given by the caller and cleaned by the caller.

## ingest-imessage

Wraps `imessage-database` (=5.0.1). Platform-neutral: it reads an sms.db / chat.db path plus an
optional address book path, and finds attachment bytes through a trait so backups and Macs both work.

- `trait AttachmentSource { fn fetch(&self, device_path: &str, dest_dir: &Path) -> Result<Option<(PathBuf, HashedFile)>>; }`
  with `FsAttachmentSource { root }` (maps `~/Library/Messages/Attachments/...` or
  `~/Library/SMS/Attachments/...` under a folder). The CLI implements it for backups.
- `list_threads(db, address_book: Option<&Path>) -> Result<Vec<ThreadSummary>>` ranked by
  message count: chat GUID, name, participants (with contact names), count, first/last time.
- `ingest(db, address_book, &IngestOptions, &dyn AttachmentSource, work_dir, record) -> Result<MessageExtraction>`;
  options: chat GUIDs, handle filter (match phone numbers by digits, last 10 digits fallback;
  emails case-insensitive), `since`/`until`.
- Fidelity (spec 4, Tier 1): `text` and `attributedBody`; tapbacks (attached to their target
  message, not as separate messages); inline replies; iOS 16+ edit history and unsent markers;
  group participants; delivered/read times; attachments with HEIC → JPEG rendition (macOS: `sips`;
  otherwise mark no rendition and keep going).
- Contacts: iOS `AddressBook.sqlitedb` (`ABPerson` + `ABMultiValue`) and macOS
  `AddressBook-v22.abcddb` (`ZABCDRECORD` + `ZABCDPHONENUMBER` / `ZABCDEMAILADDRESS`).

## export-engine

Typst (=0.15.x embedded as a library, fonts from `typst-assets`, no system font lookup) → PDF.

- `ExportRequest { case_name, exhibit_label ("A"), bates_prefix ("EX-A-"), bates_start, bates_digits (4), timezone: chrono_tz::Tz, title, context_note, include_image_appendix }`.
- `render_transcript_pdf(&TranscriptInput, &ExportRequest, blobs: &dyn Fn(&Sha256Hex) -> Option<Vec<u8>>) -> Result<RenderedPdf>`;
  `TranscriptInput` carries handles, chats, messages (sorted), attachments, extraction records,
  and an owner label ("Device owner"). `RenderedPdf { bytes, page_count, bates_first, bates_last, sha256 }`.
- Every message shows: sender name + raw phone/Apple ID, date and time with zone (and UTC),
  service, delivered/read/edited/unsent status, edit history, tapbacks, reply-to quote, inline
  image thumbnails (full size in an appendix when asked), attachment file name + SHA-256.
- Every page: case name, exhibit label, Bates number, `Page X of Y`.
- Cover page: Chain-of-Custody & SHA-256 Verification Certificate (extraction records, device,
  source file hashes, counts, export time, tool version) — plus a line saying the PDF's own hash is
  in the companion `chain-of-custody.json`.
- `chain_of_custody_json(...) -> serde_json::Value` and `write_csv(...)` (one row per message).
- Text is escaped so message content can never inject Typst markup or code.
- Document outputs for the attorney (always new files; originals untouched and still copied
  with their SHA-256):
  - `make_document_copies(&[DocumentOriginal { document, bytes }], &req, first_bates) ->
    DocumentCopies` (`first_bates` = `req.bates_start + pdf.page_count`; pass documents in
    `ExhibitExtras::documents` order, the n-th is `D-n`). PDFs: every page gets a 24 pt blank
    strip added below its visible bottom edge (rotation and crop box honoured; the original
    drawing is clipped to its old area, so the stamp never covers it), stamped bottom right
    (Bates) and bottom left (case name + exhibit) with lopdf. A digitally signed PDF is stamped
    with a note that readers will report its signature as broken (the signed original stays in
    documents/); pictures (PNG/JPEG/GIF/WebP): one
    stamped Letter page each; email/txt/md/csv/docx: text laid out by Typst with the stamp and
    "Original file: <name>, SHA-256 <hash>". Anything that cannot be stamped (HEIC, password
    PDF, damaged PDF) is copied byte for byte as `Not stamped - D-n <name>` with a note.
    `write_document_copies(dir, &copies)` writes `Exhibit A documents/EX-A-0057 D-1 <name>.pdf`
    (create-new only; names are unique ignoring letter case, ` (2)` added if ever needed); `document_copies_json(&copies, &req)` goes into the custody JSON as
    `document_copies`. `ExportRequest::include_document_copies` (default true).
  - `chronology_rows(input, extras, req, pdf, Some(&copies), &ItemAnnotations)` (selected
    messages only, plus documents) → `write_chronology_docx` / `write_chronology_xlsx`;
    `chronology_file_names(&req)` gives `Exhibit A chronology.docx/.xlsx`. Private notes only
    with `ExportRequest::include_private_notes` (default false). An xlsx cell over Excel's
    limit is cut at 32,000 characters, ending "… [text continues; see Bates <page> in the
    exhibit PDF]"; the docx keeps the full text.
- Voice-note transcripts in exhibits: `TranscriptInput.transcripts: BTreeMap<Sha256Hex,
  Transcript>` (fill it with `transcripts_from_vault(&vault, &attachments)`; empty means none).
  The PDF prints each transcript in a block under its attachment: `TRANSCRIPT_EXHIBIT_LINE`
  ("Machine-made transcript: check it against the audio."), `Transcript::notice()`, then each
  segment as `m:ss text`. The custody JSON (format version 3) adds `transcripts: [{
  attachment_sha256, model_id, engine, language, duration_ms, created_utc, text, incomplete,
  content_sha256, notice, exhibit_line }]`, `counts.transcripts` and each attachment's
  `transcript_in_pdf`. The chronology row of a message adds `[Machine-made transcript: check it
  against the audio] <text>` after the attachment. The CSV stays one row of typed text per
  message (no transcript).

## case-assistant (transcripts)

- Retrieval: a message whose voice note has a transcript is an `EvidenceItem` whose text is
  `"<typed text> (voice note transcript) <excerpt>"` (`VOICE_NOTE_LABEL`; the excerpt is up to
  800 characters around the question's words, inside the same budget) and whose
  `transcript: Option<String>` holds the full transcript; `typed_text()` is the typed part.
  `voice_note_transcripts(&vault, &message)` lists them (the month pass can use it too).
- `verify()` checks every quote against the typed text, then against the transcript (a quote
  that straddles both fails). `Verified.transcript_labels` names the `[S#]` used whose item has
  a transcript; `Verified.transcript_quotes` the quotes found only in a transcript, so the
  answer can say "from a machine transcript of a voice note".

## Recorded conversations (schema 6 and 7)

The full contract is `docs/RECORDINGS.md`; this is the crate-level summary.

- vault-core (`recordings.rs`, `SCHEMA_VERSION = "6"`): raw `Recording` rows (`"rec-<uuid>"`,
  origin `VoiceMemos` or `File`, time as read plus her own time) with their audio in blobs
  (`EVB2` chunked above `BLOB_MAX_BYTES`; `read_blob` reads both, `open_blob_reader` streams).
  `import_recordings(record, &[NewRecording]) -> RecordingImportSummary` (one per SHA-256),
  `recordings()`, `recording(id)`, `recording_by_sha`, `recording_sources(id)`,
  `recordings_needing_listening(model_id, with_speakers)`, `set_recording_time` /
  `confirm_recording_time` / `clear_recording_time`, `save_listening(id, &Transcript,
  Option<(&SpeakerSeparation, &SeparationIds)>)` (transcript and separation in one transaction), `separation(id)`, `decide_speaker(...)` (an
  audited overlay with Undo), `speaker_decisions(id)`, `voice_prints(embedding_id, except)`,
  `recording_turns(id)`, `recordings_matched_by_transcript(text)`, `messages_by_sender()`.
  Integrity: `recording_digest` (raw recordings) and `speaker_digest` (separations), each kept
  apart from `raw_digest`; saves are refused (`Corrupt`) when a table no longer matches its last
  recorded digest; `verify()` reports `recordings_checked`, `recording_blobs_missing`,
  `recording_digest_matches`, `speaker_rows_checked`, `speaker_rows_altered` and
  `speaker_digest_matches`, all part of `is_ok()`.
- vault-core schema 7 (`people.rs`, `SCHEMA_VERSION = "7"`, `UPGRADE_6_TO_7`): `case_people`
  (`key` = `"person-<uuid>"`, `name`, `added_utc`), people she named by typing on "Who is
  speaking?". An overlay, never the raw `handles` table: `add_case_person(name) -> CasePerson`
  (audited `case_person_added`), `rename_case_person(key, name)` (audited
  `case_person_renamed`), `case_people()`, `person_names()` (handles and typed people, key ->
  name; every reader of speaker names uses it), `check_person_name` / `PersonNameProblem::words`
  (empty, over `PERSON_NAME_MAX_CHARS` = 80, "Me", words the app uses for voices), and
  `same_person_name` (no twin of anyone already in the case). `SpeakerChoice::Person {
  handle_key }` takes either kind of key (found by table, never by key shape).
  `remove_case_person(key)` (audited `case_person_removed`; refused while a decision or voice
  print names them), `is_case_person(key)`, `person_recording_counts()`,
  `case_people_history() -> key -> Vec<NameSince>`. `verify()` replays all three events and
  reports `case_people_checked` and `case_people_mismatched` (part of `is_ok()`).
  case-assistant `name_labels_a_person(name)` / `NAME_IS_A_LABEL`: a label is refused as a name.
- ingest-recordings (new crate): `find_voice_memos(&Backup, work_dir, tz) -> VoiceMemosFound`
  (CloudRecordings.db rows, with the ones listed but not in the backup counted apart),
  `extract_voice_memo(...)`, `scan_paths(paths) -> (Vec<CandidateFile>, Vec<SkippedPath>)` (at
  most `MAX_FILES`), `file_facts(path, tz)`, `recorded_time(...)` and `TimeSource` (Voice
  Memos, tag, MP4 header, file name, file date; only the file date needs her check). Sources are
  only read.
- transcribe: `SPEAKER_MODELS` (pyannote segmentation 3.0 + 3D-Speaker CAM++, three files,
  35,590,953 bytes, pinned like the speech files) with `speaker_models_present`,
  `download_speaker_models`, `import_speaker_models`; `Diarizer::load(models_root, threads)` and
  `diarize(&Audio, cancel) -> Diarization`; `Transcriber::transcribe_words` (words with times);
  pure `speakers::{split_turns, join_turns, build_separation, match_voices, clips_for}`;
  `decode_window_reader(reader, ext, start_ms, len_ms, cancel)` (one playback window from a
  reader), `probe_codec`, `wav_bytes` (16 kHz mono 16-bit).
- export-engine: `RecordingExhibit { recording, turns, person_names, typed_people, source_words,
  source_record_id, source_paths, audio_file_in_exhibit, separation_ids }` in
  `ExhibitExtras.recordings`; the PDF prints each recording's labelled turns with
  `RECORDING_EXHIBIT_LINE`; custody JSON `format_version` 4 lists recordings (never voice-print
  numbers); the audio is copied to `recordings/R-<n> <name>` and listed in `SHA256SUMS.txt`.
- desktop: commands `source_recordings`, `recordings_add`, `recordings_list`, `recording_get`,
  `recording_set_time`, `recording_playback`, `recording_audio`, `recordings_listen`,
  `speakers_pending`, `speaker_card`, `speaker_decide`, `speaker_name_person`, `person_rename`,
  `person_remove` (RECORDINGS.md section 6.2 and its 2026-12-03 "A person in the case" changes;
  `PersonChoice` has `typed` and `recordings`); jobs
  `RecordingsAdd` and `RecordingsListen`; Voice Memos come in through `import_start`
  (`ImportSelection.recordings`, `ImportDone.recordings`); the overnight run listens to
  recordings as `recording:<id>` units after the voice notes.
