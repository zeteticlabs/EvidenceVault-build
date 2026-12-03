# Phase 2 contract: desktop app and document ingestion

Spec: `docs/SPEC.md` §9 Phase 2 ("Tauri v2 desktop app (macOS + Windows) with clean wizard UI,
thread picker, unified timeline viewer, full-text search (FTS5), tagging/bookmarking, PDF/EML/image
OCR import. Deliverable: non-technical users can use the app end-to-end without touching a
terminal."). The Phase 1 rules in `docs/CONTRACT.md` still hold (read-only sources, secrets in
`secrecy`/`zeroize`, no network, fmt/clippy/test gate, own `CARGO_TARGET_DIR`).

New shared types are already in `crates/vault-core/src/model.rs`: `Document`, `DocumentKind`,
`TextMethod`, `DateSource`, `DetectedDate`, `EmailMeta`, `DocumentImport`,
`SourceKind::ImportedFiles`, and `Message::{unsent_utc, recently_deleted, deleted_utc}` (the last
three are placeholders today: `None`/`false` everywhere, marked `PHASE2:`).

## Who uses it

A parent in a divorce or custody case, not technical, often stressed, possibly sharing a house with
the other party. They must get from "I have an iPhone" to "my lawyer has a PDF" without a terminal
and without being scared. Every screen has one sentence saying what it is for and one primary
button. Nothing is deleted or sent anywhere without a plain confirmation.

## ingest-docs (new crate)

- `import_paths(paths: &[PathBuf], opts: &DocOptions, work_dir: &Path, progress: &dyn Fn(DocProgress)) -> Result<DocumentImport>`:
  folders are walked (skip hidden files and app bundles); each file becomes one `Document`
  (an `.mbox` becomes one per message). Unsupported files are listed in `record.notes`, never fatal.
- Kinds: PDF (text layer via `pdf-extract`/`lopdf`; page count; title/creation date from metadata;
  a PDF with no text layer is OCR'd page by page when the platform OCR is available),
  `.eml` and `.mbox` (`mail-parser`: headers into `EmailMeta`, plain-text body or HTML→text,
  attachment names), images (JPEG/PNG/HEIC/TIFF/GIF: OCR text; EXIF `DateTimeOriginal`),
  `.txt`/`.md`/`.csv` (UTF-8 with lossy fallback), `.docx` (text from `word/document.xml`).
- OCR: macOS Apple Vision (`objc2-vision`, accurate level, language correction on), offline.
  Windows: `Windows.Media.Ocr` via the `windows` crate behind `cfg(windows)` (cannot be run here:
  must compile in principle, say so). Elsewhere: `TextMethod::None` plus a note.
- Dates: `document_date_utc` + `date_source`, strongest available in the order of `DateSource`.
  `detected_dates`: US-style and ISO dates and written months ("March 3, 2025", "3/3/25",
  "2025-03-03"), capped at 50 per document, ambiguous day/month noted.
- Every document hashed (SHA-256 of original bytes). Source files opened read-only, never modified.
- `testkit` feature: writes sample files (a text PDF, an image with known words for OCR, an `.eml`,
  a 3-message `.mbox`, a `.docx`, a `.csv`) into a folder, all fictional.

## vault-core additions

- Schema v3 with an audited migration from v2: persist `unsent_utc`, `recently_deleted`,
  `deleted_utc`; a `documents` table (all `Document` fields; bytes in encrypted blobs; text in FTS);
  include documents in `verify()` and in the raw-row digest.
- `import_documents(&mut self, &DocumentImport) -> VaultResult<DocImportSummary>`: idempotent by
  SHA-256 (same bytes twice is one document, a second record is still kept).
- `documents(&DocumentQuery)`, `document(id)`, `set_document_date(id, DateTime, DateSource::UserSet)`
  (overlay, audited; the original date stays in the raw row).
- Timeline: `timeline(&TimelineQuery) -> VaultResult<TimelinePage>` merging messages and documents
  in time order (documents without a date go last, in a "no date" group), keyset paging with an
  opaque cursor (both directions), filters: text (FTS over messages and documents), chats,
  handles, kinds, since/until, tag. `TimelineItem` is an enum `Message(Message)` / `Document(Document)`
  without heavy fields (document text trimmed to a 300-char preview).
- Context: `context_around(guid, n)` (±n messages in the same chat) and `day_of(guid, tz)`.
- Exhibit selection: `select_for_exhibit(&ExhibitSelection) -> VaultResult<Vec<SelectedMessage>>`
  where the selection is chats/handles/dates and/or tags with ±N context; each item says whether
  it was selected or is context, and where gaps are.
- `overview() -> CaseOverview` (counts per kind, first/last dates, records, tags in use).
- `Vault::destroy(dir, &SecretString)`: checks the passphrase, then deletes the vault folder
  (blobs first). Returns what was removed. (No overwrite pass: on SSDs it gives no guarantee; say so.)

## ingest-imessage and export-engine additions

- ingest-imessage fills `unsent_utc` (from `date_edited` on fully unsent rows), `recently_deleted`
  and `deleted_utc` (`chat_recoverable_message_join.delete_date`), and keeps them out of edit status.
- export-engine renders them ("Unsent by sender at …", "Deleted by the device owner on …; recovered
  from Recently Deleted"), renders tagged-exhibit packets (selected messages marked, context
  messages lighter, "… 42 messages not included …" gap rows, the ±N rule printed on the cover),
  shows tags on selected messages, lists included documents on the cover and in the custody JSON
  (name, kind, SHA-256, size, date and its source), and adds an emoji font: bundle
  Noto Emoji (monochrome, OFL) bytes in the crate so emoji render instead of boxes (add the license
  file next to it).

## Desktop app: `apps/desktop`

- `apps/desktop/ui`: Vite + React + TypeScript, no UI kit, own CSS with design tokens. Talks to
  Rust only through `src/api.ts` (typed wrappers around `invoke` and event listeners). A mock
  implementation (`src/mock/`) with fictional data runs when not inside Tauri, so the UI can be
  developed and screenshotted in a normal browser (`npm run dev`).
- `apps/desktop/src-tauri`: Tauri 2 (latest 2.x, not 3.x alpha), plugins: dialog, opener. The
  commands are thin: all logic stays in the library crates. Long jobs run on a worker thread and
  report through events. Secrets cross the IPC boundary once (passphrase/password strings) and are
  wrapped in `SecretString` immediately.

### Commands (Rust name = TS name; errors are `{ code, message }` with plain-language messages)

| Command | Purpose |
|---|---|
| `app_state()` | first-run flag, recent vaults (path, case name, last opened), settings, unlocked case or none |
| `acknowledge_disclaimer()` | first-launch "not legal advice" screen done |
| `settings_get()` / `settings_set(Settings)` | `auto_lock_minutes` (default 5, 0 = never), `discreet_mode`, `look` (`sky`/`docket`/`chambers`/`plain`; new installs `sky`), `default_timezone`, `context_messages` (default 10) |
| `activity()` | user activity ping (throttled by the UI) for auto-lock |
| `vault_create(dir, case_name, passphrase)` / `vault_open(dir, passphrase)` / `vault_lock()` | case vault lifecycle; event `locked` when auto-lock fires |
| `case_overview()` | counts, date range, sources, tags, suggested next step |
| `sources_discover()` | backups found (device, iOS, date, encrypted) and the Mac Messages database (present, readable, or needs Full Disk Access with the steps) |
| `source_open(spec, password?)` / `source_threads(session)` / `source_close(session)` | open a backup or chat.db once, list threads ranked by count with contact names |
| `source_open(...)` (WhatsApp) | also copies out WhatsApp / WhatsApp Business (`ChatStorage.sqlite`) when the backup has it; `SourceSession.whatsapp` names the apps, `has_messages` is false for a WhatsApp-only backup; `source_threads` lists WhatsApp chats (`service: "WhatsApp"`, GUIDs `whatsapp:<jid>`) with the Messages ones, most messages first |
| `import_start(session, selection)` | job; events `import-progress {job, stage, done, total, message}`, `import-done {job, summary \| error}` | Messages and each WhatsApp app chosen together are saved as separate extraction records; the summary adds them up |
| `chat_export_preview(path)` / `chat_export_import(path, owner_name?, time_zone?, date_order?)` | WhatsApp's own "Export chat" file (.zip / .txt): names with counts, dates, how the date order was read (and both readings of a date when it is a guess), lines marked in words the app does not know, this PC's time zone and the weaker-evidence warning; then a job with the `import-*` events, saved as `SourceKind::WhatsAppChatExport` (the PDF cover says it can be edited after export) |
| `documents_import(paths)` | job; events `docs-progress`, `docs-done` |
| `timeline(query)` / `message_context(guid, mode)` / `document_get(id)` / `people()` | review |
| `tags_list()` / `tag_add(guid, tag)` / `tag_remove(guid, tag)` / `note_add(guid, body)` / `notes_for(guid)` / `document_set_date(id, date)` | overlay |
| `export_preview(spec)` / `export_run(spec)` | job; result: files written, Bates range, page count, PDF SHA-256 |
| `vault_verify()` | re-hash blobs, walk audit chain, check rows |
| `case_wipe(dir, passphrase)` | permanent delete after typed confirmation in the UI |
| `reveal_in_folder(path)` | show the exported files |

### Screens

1. **First launch**: what the app does, what it never does (no cloud, no accounts, no spying on
   another person's phone), not legal advice, talk to your attorney. One button: "I understand".
2. **Open or start a case**: recent cases; "Start a new case" (name, folder, passphrase twice with
   a strength hint and "there is no way to recover a lost passphrase"); unlock existing.
3. **Case home**: one sentence of where things stand and one primary next step (no messages yet →
   "Bring in messages from your iPhone"; messages but no exhibit → "Make an exhibit"). Secondary:
   add documents, review timeline, verify.
4. **Bring in messages** (wizard): choose source (found backups as cards; Mac Messages; "Choose a
   backup folder…"; plain help on making an encrypted Finder backup) → backup password if
   encrypted → pick people/conversations (ranked list, search, message counts, first/last dates,
   checkboxes) and an optional date range → progress (stage names in words, a count, cancel) →
   done (what came in, what was missing, one button "See your timeline").
5. **Add documents**: drop zone + "Choose files…", progress per file, results list with kind, date
   found (and its source), OCR yes/no; set a date when none was found.
6. **Timeline**: one chronological column mixing messages (bubble-like, sender name + raw number,
   local time) and documents (a card with title, kind, date and its source); day headers; sticky
   filter bar (search box with FTS, person/chat, date range, kind, tag); selecting an item opens a
   side panel: full details, context (±N or whole day), tags (presets from SPEC 5.3 + custom),
   private notes, "Add to exhibit". Keyboard: ↑/↓ moves, T tags, / focuses search. Virtualized:
   20,000 items must scroll smoothly.
7. **Make an exhibit**: what to include (conversations/people + dates, or tagged items with ±N
   context, plus documents), exhibit letter, first Bates number, time zone, image appendix → preview
   counts → choose folder → done (files listed with SHA-256, "Show in Finder").
8. **Settings**: Look (four looks, live), auto-lock, discreet mode (neutral window title "Notes",
   generic labels in the title bar; note what it cannot hide), default time zone, context size,
   verify this case, permanently delete this case (type the case name + passphrase).

### Looks (Sky is the default; all four ship behind Settings → Look)

His other apps own: warm brown + amber (Ledger), blue #2C62E7 (Brain), teal/water (Insulin
Helper), black + periwinkle (Sill). Avoid those. Opaque surfaces only: no translucency, no
glassmorphism, no bounce animations, no cards inside cards.

- **Sky** (default for new installs): colours close to iMazing's and its Mac app. White pages,
  a light grey sidebar (#EDF0F3), deep navy ink and links (#004B84), and iMazing's bright sky
  blue (#319EFF) as the one fill for primary buttons, labelled in navy. A pale blue wash means
  "selected" and nothing else; your own messages sit in a warm paper tint, others in cool grey.
  System type. The sky blue stays apart from Brain's royal blue. Someone who already picked a
  look keeps it.
- **Docket**: ivory paper ground, deep ink-green accent, serif headings (legal-pad / court-paper feel).
- **Chambers**: charcoal ground, oxblood accent, cool grey text (quiet, dark).
- **Plain**: neutral light grey, near-black accent, system sans only (most discreet).

Fonts are bundled or system (no web font CDN). Text contrast ≥ 4.5:1 in every look. Full keyboard
use, visible focus rings, screen-reader labels, reduced motion honored.
