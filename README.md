# iOS Evidence Vault

A free, open-source tool that turns **your own** iPhone messages into court-ready exhibits for
family-law cases. It reads an iPhone backup (plain or encrypted) or a Mac's Messages database,
stores the conversations you choose in an encrypted case vault, and exports Bates-numbered PDF
exhibits with a SHA-256 chain of custody.

Everything runs on your computer. There are no accounts, no servers, and no telemetry. The
only time the app goes online is to download the AI helper files (for the overnight review or
the optional assistant) from Hugging Face, which sees your internet address. Nothing from your
case is sent.

> **Not legal advice.** This tool organizes your own records. It does not tell you what to file
> or whether evidence is admissible. Talk to a licensed family-law attorney before you rely on
> or file anything.

## What it does

- **Reads, never writes, your sources.** Backups and databases are opened read-only. Anything
  SQLite might touch is copied out first, so no `-wal` or `-shm` file ever appears next to a
  source.
- **Reads WhatsApp too.** From an iPhone backup (WhatsApp and WhatsApp Business, encrypted
  or not; same chain of custody as Messages), or from a chat WhatsApp exported (.zip or .txt,
  iPhone or Android). An exported chat is marked as weaker evidence, because the file can be
  edited after export; its exhibit cover says so.
- **Runs on a Mac and on Windows 10/11** (see `INSTALL-WINDOWS.md`). The Windows installer
  is built and checked only by the `windows` GitHub Actions workflow (lint, tests with OCR, a
  silent install with a first-window screenshot, and a CPU-only overnight speed benchmark).
  The current installer, when there is one, is in `dist-release/windows/` with its SHA-256.
- **Records a chain of custody.** Every import keeps the SHA-256 of each source file
  (`Manifest.db`, `sms.db`, the contacts database, and for encrypted backups both the stored and
  the decrypted bytes), plus device model, iOS version, tool version, host OS, what you selected
  and any warnings.
- **Keeps the case encrypted at rest.** The vault database is SQLCipher. Attachments are
  AES-256-GCM. The key comes from your passphrase through Argon2id. An append-only, hash-chained
  audit log records every change. Tags and notes sit beside the messages and never alter them.
- **Exports exhibits.** For each exhibit it writes:
  - a PDF with a Chain-of-Custody & SHA-256 Verification Certificate as the cover. Every page
    has a Bates number (`EX-A-0001`) and `Page X of Y`. Every message shows the sender's name
    and raw number or Apple ID, the local time with its zone plus UTC, and its
    delivered/read/edited/unsent status, edit history, reactions and reply quotes. Image
    thumbnails are shown, with an optional full-size appendix.
  - `chain-of-custody.json` with the PDF's own SHA-256, every source and attachment hash, and
    the Bates page of each message.
  - `messages.csv`, one row per message, for review in a spreadsheet.
  - `SHA256SUMS`, which you can check with `shasum -a 256 -c SHA256SUMS`.
- **Recorded conversations (contract in `docs/RECORDINGS.md`; being built).** Voice Memos
  from the iPhone backup (both `CloudRecordings.db` and `Recordings.db`, in the Voice Memos
  app group and `MediaDomain`), or any audio files she adds. Originals are kept byte for byte
  with their SHA-256 and a custody record; every recording time shows where it came from and
  "Not checked" until she checks it. Listening and speaker separation run on the computer
  (Parakeet and sherpa-onnx's own offline diarization with pyannote segmentation 3.0 and
  3D-Speaker CAM++); she names each voice herself, and `verify()` replays those choices from the
  audit log. Danger cues in recordings show the safety block like messages do. A short consent
  note (not legal advice) shows on import and in the exhibit options, and a stronger one when
  she says she is not one of the voices. Exhibits print "Recorded conversation" and `R-n` file
  names unless she ticks "Print the recordings' titles and file names"; the custody record
  keeps the originals. Speaker claims in the assistant's answers and the overnight notes are
  checked per clause against the recording turn each quote is bound to; a voice she has not
  named can only be called by its label. Overnight, recordings add about 23 to 32 minutes per
  hour of audio on a CPU-only laptop. CI also records (does not assert) quick turn changes,
  same-gender voices and an hour-long file's time and peak memory in `bench.json`. Models run
  only on the Windows CI runners, never on the developer's Mac.
- **Ask your records (optional, off by default, desktop app on Apple Silicon Macs and
  Windows PCs with 16 GB or more; slower on Windows, which runs it on the processor).** A small model running on your own computer answers questions about your messages
  and documents, with a label on each fact that opens the item it came from. Before an answer
  is shown, the app removes anything that cites an item it was not shown, any quote that is not
  word for word in the cited item, and timeline dates or senders that do not match it. It
  cannot check summaries, so open the sources. Chats are not saved: they are cleared when the
  case locks. Not legal advice.

- **Prepares the case overnight (desktop app).** One button, "Prepare my case overnight", reads
  the whole case on your computer while you sleep: text from document pictures, voice notes,
  8 common questions answered with sources, notes for each month, and messages worth a look
  for patterns (from both parents, described, never labelled; whether they amount to anything
  is for the court). Before it starts it shows what it will do, how long it takes on this
  computer (a typical case of 10,000 messages: about 6 to 8½ hours on a CPU-only
  Windows laptop, one night; when the top of the range is over 9 hours the
  card says "This takes about two nights on this computer" and lays out tonight, tomorrow
  morning and tomorrow night) and what it needs. It will not start a download that cannot fit
  on the drive, and pauses before one with plain words if the drive filled up since. It keeps
  the computer and screen awake, pauses itself on a low battery or a full disk (the case
  folder's drive or the AI helper files' drive), tries again after a dropped download or
  an AI helper crash, skips only the part that keeps failing, asks before the window is closed,
  and picks up where it stopped. In the morning, "Read your morning review" shows the safety
  block whenever the case has danger cues (even if the AI could not read that part), and
  "Keep this" tags a message with its category's name ("For my lawyer" for your own
  messages). The review stays inside the encrypted case; it is an AI draft, never added to an
  exhibit. Tag names (her own labels, Patterns categories included) are not printed on an
  exhibit, its spreadsheet, its custody record or its list of events unless she ticks "Print
  tag names next to each message", which says to ask her lawyer first. The review ends with
  one next step, "Next: Make an exhibit". Exhibits and a saved copy of the review are not
  locked with the passphrase, so when the chosen folder syncs (OneDrive, iCloud Drive, Dropbox,
  Google Drive) the app says so first and offers "Choose another folder". See
  `docs/OVERNIGHT.md` and `INSTALL-WINDOWS.md`.

## Safety notes

- **Only use it on data you own and are allowed to access.** It does not bypass passcodes, and
  it does not read anyone else's device.
- **Decrypted copies are temporary.** While a backup is read, decrypted files sit in a private
  `evault-work-*` folder (owner-only permissions). It is deleted when the command ends, also on
  errors, Ctrl-C and termination signals. If the computer loses power mid-import, delete any
  leftover `evault-work-*` folder in your temp folder.
- **Your passphrase is the only key.** Nobody, including you, can open a vault without it. Use
  a long phrase of unrelated words and store it somewhere safe.
- **Secrets never reach the screen.** Passphrases and backup passwords are typed at a hidden
  prompt, or passed in `EVAULT_PASSPHRASE` / `EVAULT_BACKUP_PASSWORD` for scripts. They are
  never printed, logged, or put into error messages. Environment variables can be seen by
  other programs you run; prefer the prompt on a shared computer.
- **A hostile household.** The vault folder is safe to keep on a shared computer only as long
  as the passphrase stays private. Exported PDFs, CSVs and JSON are not encrypted: store them
  as carefully as the originals.

## Build

Needs Rust 1.88 or newer. The vault's SQLCipher and OpenSSL are compiled from source, so the
first build takes a few minutes.

```sh
cargo build --release -p evault
# the binary is target/release/evault
```

Run the tests with `cargo test --workspace`. All test data is fictional.

## Quick start

```sh
# 1. Find your iPhone backups (Finder on a Mac, Apple Devices or iTunes on Windows).
evault backups

# 2. Create a case vault. You will be asked for a new passphrase, twice.
evault vault create ~/Cases/example.evault --case "In re Marriage of Example"

# 3. See the conversations in a backup, most messages first.
#    An encrypted backup asks for its backup password.
evault threads --backup "$HOME/Library/Application Support/MobileSync/Backup/<device-id>"

# 4. Import the conversations with one person, for a date range.
#    Only sms.db, the contacts database and the attachments of the chosen messages are read.
evault import --vault ~/Cases/example.evault \
    --backup "$HOME/Library/Application Support/MobileSync/Backup/<device-id>" \
    --contact "+1 555-0100" --since 2024-01-01 --until 2024-06-30

#    Or from a Mac's Messages database (needs Full Disk Access for the terminal):
evault import --vault ~/Cases/example.evault --chat-db ~/Library/Messages/chat.db \
    --contact "alex@example.com"

# 5. Search, and tag what matters.
evault search --vault ~/Cases/example.evault '"pick up" OR pickup*' --contact "+1 555-0100"
evault tag --vault ~/Cases/example.evault <MESSAGE_GUID> "Missed Exchange"

# 6. Export Exhibit A.
evault export --vault ~/Cases/example.evault --contact "+1 555-0100" \
    --since 2024-01-01 --until 2024-06-30 \
    --exhibit A --tz America/Los_Angeles --appendix --out ~/Cases/exhibit-a

# 7. Check that nothing in the vault has been altered (non-zero exit on any problem).
evault verify --vault ~/Cases/example.evault
```

More commands: `evault vault info DIR` shows the case and every import's custody record, and
`evault vault tags DIR` lists the built-in family-law tags and your own. Run any command with
`--help` for its options.

Dates: `--since 2024-01-01` starts at midnight in your time zone, and `--until 2024-06-30`
includes all of June 30. Exact times (`2024-03-01 09:30`, or RFC 3339 with an offset) also work.
`--tz` sets the zone for the dates you type and the times shown; the default is this computer's
zone. Contacts match phone numbers in any format (by digits) and emails ignoring case. In
`search` and `export`, a contact's name also works.

## Phase 1 scope

Built now:

- Command-line tool `evault`, with the crates `vault-core` (encrypted vault, model, audit
  log), `ios-backup` (plain and encrypted backups, iOS 10 and newer), `ingest-imessage`
  (iMessage / SMS through `imessage-database`, contacts, HEIC to JPEG through `sips` on macOS and the Windows image codecs on Windows)
  and `export-engine` (Typst PDF, custody JSON, CSV).
- iMessage, SMS and RCS messages: text and `attributedBody`, tapbacks, inline replies, edit
  history, unsent markers, group chats, and attachments with hashes.

Not built yet:

- The USB backup trigger and the iOS companion app (the desktop app is in `apps/desktop`).
- Call history, voicemail and Apple Notes. (WhatsApp and documents came in Phase 2.)
- Saved assistant chats and search by meaning; the master timeline, tagged-exhibit packets with ±N messages of context,
  and HTML / Excel / Markdown exports.
- RFC 3161 trusted timestamps, auto-lock, Touch ID / Windows Hello, and secure wipe.
- Emoji, Arabic / Farsi and CJK text in PDFs need extra font files. The bundled fonts cover
  Latin, Greek and Cyrillic; other characters show as missing glyphs, and reactions also print
  their code points.
- Pre-iOS 10 backups (`Manifest.mbdb`).

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
