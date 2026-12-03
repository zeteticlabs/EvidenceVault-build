# iOS Evidence Vault — Product & Technical Specification (Rust)

> **Working Name:** iOS Evidence Vault (working title — rename freely)  
> **Target Platform:** iPhone / iOS data sources only (macOS & Windows desktop app via Rust + Tauri v2, with optional iOS companion via SwiftUI + Rust `UniFFI`)  
> **Primary Language:** Rust  
> **Distribution:** Free, open-source, local-first (no $249 paywall, no required cloud servers)  
> **Purpose:** Allow an iPhone owner to privately extract, organize, search, analyze, and export their own iOS messages, call logs, media, and documents into court-ready evidence packages for family law / divorce / custody proceedings.

---

## 1. Executive Summary & Problem Statement

People going through a divorce or custody dispute often have years of critical evidence trapped inside their iPhone (iMessages, SMS/RCS, WhatsApp chats, call logs, voicemails, photos, emails, and PDFs). Current options fail most people:

- **Manual screenshots** lose timestamps, phone numbers, context, and take dozens of hours; courts routinely challenge cropped screenshots.
- **Commercial legal-export apps** (e.g., Dispute Buddy at $249, iMazing/Decipher at $30–$50+) are closed-source, expensive, or only export raw dumps without cross-document timeline analysis.
- **Consumer AI tools** require manual export first and risk leaking sensitive family/legal data to cloud servers without redaction or chain-of-custody citations.

**Goal:** Build a free, open-source, privacy-first Rust application tailored exclusively to **iPhone / iOS data** that:
1. Extracts data cleanly from an iPhone (via local encrypted or unencrypted iOS backup / USB) and user-selected documents.
2. Preserves **forensic metadata and chain of custody** (timestamps, sender phone/Apple ID, edits/unsends, attachments, SHA-256 hashes).
3. Organizes, searches, and optionally runs **strictly citation-backed AI analysis** (100% local LLM or Bring-Your-Own-Key with local PII redaction).
4. Exports **court-ready, Bates-numbered PDF exhibits**, chronological timelines, and attorney summary packets.

---

## 2. Critical iOS Platform Constraint & Recommended Architecture

Apple's iOS sandbox strictly prohibits third-party App Store apps from reading the system `sms.db` (iMessage/SMS), call history, voicemail, or other apps' databases directly on the phone.

To deliver a truly complete iPhone solution in Rust, the architecture splits cleanly into a **shared Rust core** powering two surfaces:

### Primary Product (MVP & v1.0): Desktop App for iPhone (Rust + Tauri v2)
- Runs natively on **macOS** and **Windows** (users plug their iPhone in over USB — or point to an existing Finder/iTunes local backup, or macOS `~/Library/Messages/chat.db`).
- **Why this is the right primary form factor:** It is the *only* way to legally and completely access an iPhone's full iMessage/SMS history, edited/retracted message metadata, call logs, voicemails, and third-party app backups without jailbreaking.
- Built with **Rust backend + Tauri v2** (tiny binary, native OS webview UI, zero Electron bloat).

### Optional Phase 2 Surface: iOS Companion App (SwiftUI shell + Rust Core via `UniFFI`)
- Apple requires a thin Swift/SwiftUI UI shell for the iOS App Store, while 90% of logic lives in the compiled Rust static library via Mozilla's **`uniffi`**.
- **What the iOS Companion CAN do on-device:**
  - Capture & OCR screenshots/photos (VisionKit), scan physical paper documents, import PDFs/emails/Files via the iOS Share Sheet, record contemporaneous dated journal notes, and sync encrypted packets over local Wi-Fi (LAN) to the Desktop Vault.
  - Cannot directly read `sms.db` (iOS OS restriction).

---

## 3. Scope, Authorization & Legal Guardrails

- **Owner-Authorized Data Only:** Designed strictly for data on a device the user owns and explicitly unlocks/authorizes (including entering their own iPhone passcode / backup password).
- **No Surveillance / No Spyware:** Explicitly out of scope to bypass passcodes, extract data from another person's locked device, or perform covert recording.
- **Not Legal Advice:** Built-in UI disclaimers on first launch and before AI analysis reminding users that the app organizes evidence and is not a substitute for a licensed family-law attorney.
- **Attorney-Client Privilege Warning:** Before any user enables an external cloud AI provider, display a clear confirmation dialog advising them to either use **100% Local AI mode** or confirm with their attorney first (as sharing legal strategy with third-party cloud tools can affect privilege/discovery).

---

## 4. Supported Data Sources (iOS-Focused)

### Tier 1 — MVP (Must-Have)
1. **iMessage, SMS & RCS (`sms.db` / `chat.db`)**
   - Source A: Local iPhone backup (Finder on macOS / Apple Devices or iTunes on Windows — **both unencrypted and encrypted backups**).
   - Source B: Direct USB backup triggered from inside the app (no Apple Finder/iTunes fiddling required).
   - Source C: Direct read of macOS `~/Library/Messages/chat.db` (when Messages in iCloud is synced on Mac, with user-granted Full Disk Access).
   - **Required fidelity:**
     - Decode legacy `text` AND modern iOS 16+ `attributedBody` (`NSArchiver` / `typedstream`) payloads.
     - Preserve exact UTC timestamps + converted local timezone timestamps.
     - Resolve sender handles (phone numbers & Apple ID emails) against iPhone `AddressBook.sqlitedb` so real contact names AND raw numbers/emails appear on every message.
     - Preserve **Tapbacks / reactions**, **inline threaded replies**, **iOS 16+ edited message history**, **unsent/retracted message markers**, and **group chat participants**.
     - Extract and link **all attachments** (HEIC/JPEG/PNG photos, videos, PDFs, audio voice messages, link previews), converting HEIC to JPEG/PNG automatically for PDF rendering.
2. **User-Selected Documents & Media (Manual Import Folder / Drag-and-Drop)**
   - PDFs (court orders, parenting plans, bank/credit card statements, school/medical notices, tax returns).
   - Emails (`.eml`, `.mbox`, Apple Mail exports).
   - Images / Screenshots (with built-in OCR text extraction so screenshots become searchable).
   - Plain text / Markdown / CSV / DOCX.

### Tier 2 — v1.1 (High Value for Family Court)
3. **iPhone Call History (`CallHistory.storedata`)** — incoming/outgoing/missed/FaceTime audio & video calls, exact timestamps, duration.
4. **iPhone Voicemails (`voicemail.db` + `.amr`/`.m4a` files)** — with optional local Whisper speech-to-text transcription.
5. **WhatsApp iOS Backup (`ChatStorage.sqlite` inside iOS backup + exported `.zip` chats)**.
6. **Apple Notes (`NoteStore.sqlite`)** — contemporaneous notes/journals already written on the iPhone.
7. **Co-Parenting App Exports** — import PDFs/CSVs from OurFamilyWizard, TalkingParents, and AppClose so everything merges into one master timeline.

---

## 5. Core Functional Requirements

### 5.1 One-Click iPhone Ingestion & Backup Decryption
- Auto-detect connected iPhone over USB and detect existing local macOS/Windows backups (`~/Library/Application Support/MobileSync/Backup/` or `%APPDATA%\Apple Computer\MobileSync\Backup\`).
- Support **iOS Encrypted Backups** natively in Rust:
  - Parse `Manifest.plist` and `BackupKeyBag`.
  - Derive protection class keys (PBKDF2-HMAC-SHA256 / SHA1 + AES-256 Key Unwrap) using the user's backup password held only in zeroized memory (`zeroize` crate).
  - Decrypt `Manifest.db` and selectively extract *only* the requested domains (`HomeDomain`, `AppDomainGroup-group.net.whatsapp.WhatsApp.shared`, etc.) without needing to dump a 200 GB photo library unless requested.
- **Strictly read-only** against the source backup/DB — never modifies original iPhone or backup files.

### 5.2 Forensic Integrity & Chain-of-Custody Engine
What judges and opposing counsel challenge most is authenticity. Every ingested item gets:
- **SHA-256 hash** of the raw source database (`sms.db`, `Manifest.db`), every attachment, and every imported document.
- **Extraction Audit Record:** Device model, iOS version, extraction UTC timestamp, tool version, backup source path, and file hashes.
- **Immutable Raw Archive:** Original extracted artifacts stored untouched inside an encrypted local case vault; user tags, notes, and redactions live in a separate overlay table.
- **Optional RFC 3161 Trusted Timestamping:** One-click cryptographic timestamp proof via a free public TSA (e.g., FreeTSA / DigiCert TSA) proving the evidence file existed unaltered on a specific date.

### 5.3 Unified Search, Filtering & Case Workspace
- **Case-Based Vaults:** Support multiple cases or distinct opposing parties.
- **Contact / Thread Picker:** Quickly select one contact (e.g., ex-spouse), specific group chats, and date ranges before indexing/exporting.
- **Instant Full-Text Search:** Sub-100ms search across tens of thousands of messages, OCR'd screenshots, voicemail transcripts, and PDFs (SQLite FTS5 or `tantivy`), supporting exact phrases, boolean operators, date filters, sender filters, and attachment-only filters.
- **Unified Master Timeline:** Interleaves iMessages, SMS, calls, voicemails, emails, and dated documents chronologically in a single scrollable view.
- **Tagging & Bookmarking:**
  - Built-in family-law tag presets: `Custody / Parenting Time`, `Missed Exchange`, `Disparagement / Alienation`, `Financial / Assets`, `Threats / Harassment`, `Medical / School`, `Contradiction`, `Agreement / Promise`.
  - Custom user tags + private notes attached to any message or document.
- **Context-Window Guarantee:** Clicking any bookmarked or search-matched message lets the user view and export **±N surrounding messages or the full day** so opposing counsel cannot claim cherry-picking.

### 5.4 Privacy-First AI Analysis Engine (Opt-In)
All AI features are **100% optional** and clearly separated from raw factual exhibits.

- **Two Execution Modes:**
  1. **Local-Only AI Mode (Default / Maximum Privacy):** Connects to a local OpenAI-compatible runtime (**Ollama** / **LM Studio** / embedded `llama.cpp`) on the user's own machine. **Zero bytes leave the computer.**
  2. **Bring-Your-Own-Key (BYOK) Cloud Mode:** User enters their own Anthropic / OpenAI / Google API key (stored in OS Keychain via `keyring` crate — never sent to the app developer).
- **Local PII Pseudonymization Proxy (Before Cloud Calls):**
  - Optional toggle that deterministically replaces real names, phone numbers, email addresses, street addresses, SSNs, and account numbers with tokens (`[PERSON_A]`, `[CHILD_1]`, `[ACCOUNT_1]`) locally in Rust before sending chunks to a cloud LLM, then maps tokens back locally when displaying results.
- **Core AI Analysis Pipelines (Map-Reduce over Long Histories):**
  1. **Chronological Incident Timeline Generator:** Extracts key events across months/years of texts + PDFs into a dated table.
  2. **Pattern & Topic Finder:** Surfaces candidate messages matching user-defined topics (e.g., "schedule changes," "comments about the other parent," "financial transfers," "unilateral medical/school decisions") — phrased neutrally and factually, never diagnosing mental illness or making legal conclusions.
  3. **Cross-Document Contradiction Checker:** Compares statements in texts/emails against dates, amounts, or claims in imported PDFs (e.g., financial affidavits, bank statements, calendar logs).
  4. **Attorney Prep Brief:** Produces a clean summary grouped by legal issue (custody, finances, communication) to reduce billable attorney review hours.
- **Strict Grounding / Zero-Hallucination Rule:**
  - Every single AI output item **must** carry structured citations (`message_id`, exact timestamp, sender, and verbatim excerpt) programmatically verified by Rust against the local SQLite database. Any claim whose quote/ID fails verification is automatically flagged or discarded.

### 5.5 Court-Ready Export Engine
- **Court-Admissible PDF Exhibits (Rendered natively via Rust `typst`):**
  - Clean chat-bubble or structured transcript layout.
  - **Every single message** prints: full sender name + phone number/Apple ID, exact date & time (with timezone), delivery/read/edited/unsent status, and inline thumbnails for image attachments (plus full-size image appendix).
  - Running headers/footers with Case Name, Exhibit ID, **Bates numbering** (`EX-A-0001`), page `X of Y`, and a cover page containing the **Chain-of-Custody & SHA-256 Verification Certificate**.
  - Support exporting:
    - Full date-range transcript (complete context).
    - Filtered/tagged exhibit packet (each flagged item bundled with configurable ±10 surrounding messages for context).
    - AI-assisted Attorney Summary Report (clearly labeled *"AI-Assisted Index — Verify Against Attached Raw Exhibits"*).
- **Additional Export Formats:**
  - **CSV / Excel (`.xlsx`)** for attorney e-discovery & paralegal sorting.
  - **Self-contained HTML archive** (offline clickable timeline with embedded media).
  - **JSON / Markdown** (for importing into NotebookLM, Obsidian, or other legal tools).

---

## 6. Security, Privacy & Domestic-Safety Requirements

Divorce cases can involve hostile or controlling spouses sharing a household. Security is a first-class feature:

- **100% Local-First:** No user accounts, no telemetry, no crash-report payloads containing user data, no developer cloud backend.
- **Encrypted Case Vault at Rest:** Case database encrypted using **SQLCipher** (or Argon2id key derivation + AES-256-GCM encrypted container); attachments encrypted on disk inside the vault.
- **Memory Hygiene:** Backup passwords, vault passphrases, and API keys wrapped in `secrecy` / `zeroize` types so secrets are wiped from RAM after use.
- **Auto-Lock & Discreet UI Mode:** Configurable idle auto-lock (e.g., 5 minutes), Touch ID / Windows Hello unlock, and neutral app window title / icon option.
- **Clean Uninstall / Secure Wipe:** One-click option to permanently delete a case vault and clear temporary decrypted extraction files from disk.

---

## 7. Recommended Rust Technical Architecture & Crate Stack

### Cargo Workspace Layout
```text
ios-evidence-vault/
├── Cargo.toml                  # Workspace root
├── crates/
│   ├── vault-core/             # Unified data model, encrypted SQLite/SQLCipher store, SHA-256 chain of custody
│   ├── ios-backup/             # Local backup discovery, Apple KeyBag decryption, Manifest.db parser, USB backup trigger
│   ├── ingest-imessage/        # Wrapper around `imessage-database` (sms.db / chat.db + AddressBook resolution + HEIC->PNG)
│   ├── ingest-ios-extra/       # CallHistory.storedata, voicemail.db, WhatsApp ChatStorage.sqlite, Apple Notes
│   ├── ingest-docs/            # PDF text extraction, EML/MBOX email parser, CSV/DOCX, OCR bridge, audio transcription bridge
│   ├── search-index/           # SQLite FTS5 / Tantivy unified search + timeline query engine
│   ├── ai-analyzer/            # Chunking/map-reduce, PII redactor, Ollama + BYOK clients, strict quote/ID citation verifier
│   ├── export-engine/          # Typst-based court PDF generator (Bates numbers, SHA-256 cert), CSV/HTML/MD/JSON exporters
│   └── uniffi-bridge/          # Optional UniFFI bindings for Phase 2 iOS SwiftUI companion app
└── apps/
    ├── desktop/                # Tauri v2 desktop app (Rust commands + lightweight TypeScript/React or Leptos UI)
    └── cli/                    # Headless Rust CLI for power users, scripting, and automated testing
```

### Battle-Tested Rust Crates to Leverage
| Layer | Recommended Crates / Tools | Notes |
|---|---|---|
| iMessage / SMS Parsing | `imessage-database` | Actively maintained Rust crate powering `imessage-exporter`; handles `attributedBody`, tapbacks, edits, replies |
| USB iPhone Backup | `idevice` (or bundled `libimobiledevice` FFI) | Triggers local backup over USB without needing Finder/iTunes |
| Backup Decryption | `plist`, `pbkdf2`, `sha2`, `hmac`, `aes`, `aes-kw`, `aes-gcm`, `zeroize` | Pure-Rust Apple KeyBag & protection-class decryption |
| Encrypted Vault DB | `rusqlite` (with `bundled-sqlcipher` + `fts5`) | Single-file encrypted case vault + fast full-text search |
| Image / HEIC Handling | `image`, `libheif-rs` (or macOS native `sips`/ImageIO) | Converts iPhone HEIC photos to standard JPEG/PNG for PDFs |
| Document & Email Parsing | `lopdf` / `pdf-extract`, `mail-parser`, `csv`, `zip` | Ingests PDFs, emails, WhatsApp `.zip` exports, co-parenting CSVs |
| Local OCR & Transcription | `ocrs` (pure Rust) or OS native Vision/WinRT; `whisper-rs` | Searchable screenshots + voicemail transcription 100% offline |
| Court PDF Rendering | `typst` (embedded Rust library) | Fast, deterministic, crisp legal typography, Bates numbering, inline images |
| AI HTTP & Secrets | `reqwest`, `serde`, `keyring`, `secrecy` | Talks to local Ollama or user's BYOK API; OS Keychain for keys |
| Desktop App Shell | `tauri` v2 | Native macOS (Apple Silicon + Intel) & Windows installers, signed & notarized |

---

## 8. User Experience & Core Workflows

### Flow 1: First-Time Extraction (Target: < 10 Minutes for Non-Technical User)
1. User opens app → creates a password-protected Case Vault.
2. Chooses **"Import from iPhone"** (plugs in USB cable or selects existing Mac/PC backup or Mac Messages DB).
3. If backup is encrypted, user enters their iPhone backup password (processed locally, never saved unless opted in).
4. App lists contacts/threads ranked by message count → user checks the relevant person(s) and optional date range.
5. App extracts messages + attachments + hashes into the local vault with a live progress bar.

### Flow 2: Add Supporting Documents
1. User drags & drops bank statements, parenting plans, emails, screenshots, and co-parenting app PDFs into the Case Vault.
2. App extracts text/OCR, detects dates, computes SHA-256 hashes, and merges everything into the unified timeline.

### Flow 3: Review, Search & Optional AI Analysis
1. User searches keywords, filters by date, or runs an AI workflow (e.g., *"Build a timeline of missed pickups or disparaging remarks about Parent A, with exact quotes"*).
2. Every AI result links straight to the exact message in the raw timeline so the user can verify surrounding context and click **"Add to Exhibit Packet"**.

### Flow 4: Export for Attorney / Court
1. User clicks **"Generate Court Packet"**.
2. Chooses: Full Thread PDF, Tagged Exhibits PDF (with ±N messages of context), Attorney Summary, and/or CSV/ZIP bundle.
3. App outputs Bates-numbered PDF(s) + `chain-of-custody.json` + SHA-256 verification sheet ready to hand to an attorney.

---

## 9. Phased Build Roadmap

### Phase 1 — CLI + Core Engine MVP (Weeks 1–3)
- `vault-core`, `ios-backup` (unencrypted + encrypted backup decryption), `ingest-imessage` (via `imessage-database`), `export-engine` (Typst court PDF with sender/timestamp on every bubble + SHA-256 cover sheet).
- Deliverable: Working Rust CLI that turns an iPhone backup into a court-ready PDF for selected contacts/date ranges.

### Phase 2 — Desktop GUI & Document Ingestion (Weeks 4–7)
- Tauri v2 desktop app (macOS + Windows) with clean wizard UI, thread picker, unified timeline viewer, full-text search (FTS5), tagging/bookmarking, PDF/EML/image OCR import.
- Deliverable: Non-technical users can use the app end-to-end without touching a terminal.

### Phase 3 — Local + BYOK AI Analyzer & Extra iOS Sources (Weeks 8–11)
- `ai-analyzer` with Ollama local mode, BYOK cloud mode, local PII pseudonymization, map-reduce timeline/contradiction pipelines, and programmatic quote/ID verification.
- Add `CallHistory.storedata`, voicemails (+ `whisper-rs`), WhatsApp iOS backup, and Apple Notes.
- Deliverable: Full feature parity with (and beyond) $249 commercial tools, 100% free and local-first.

### Phase 4 — Polish, Distribution & Optional iOS Companion (Weeks 12+)
- Code-signed macOS DMG (Apple notarized) and Windows MSI installer via GitHub Actions.
- Optional SwiftUI + Rust `UniFFI` iOS companion app for on-the-go document scanning, Share Sheet capture, and encrypted LAN sync to desktop.

---

## 10. Non-Goals & Licensing Notes

- **Non-Goals:** Android extraction (out of scope by design — iOS only), real-time spyware/monitoring, cloud-hosted SaaS storage, automated legal advice or court filing.
- **Open-Source License Options:**
  - **MIT / Apache-2.0:** Maximum adoption, easiest for contributors.
  - **AGPL-3.0 or GPL-3.0:** Prevents a company from taking your free open-source Rust code, slapping a $249 paywall on it, and closing the source (strong recommendation if your goal is keeping it free for everyone!).

---

## 11. Definition of Done (v1.0 Release Checklist)
- [ ] Reads unencrypted AND encrypted iOS 16–20 local backups cleanly without mutating source files.
- [ ] Accurately decodes iMessages, SMS, RCS, edited/retracted flags, tapbacks, group chats, and HEIC/media attachments.
- [ ] Resolves real contact names + raw phone/email handles from `AddressBook.sqlitedb`.
- [ ] Ingests user-dropped PDFs, `.eml` emails, and OCR'd screenshots into one searchable timeline.
- [ ] Generates Bates-numbered, court-ready PDF exhibits with sender, handle, date, timestamp (with timezone) on every message, plus SHA-256 Chain-of-Custody cover sheet.
- [ ] Optional AI analysis works 100% locally via Ollama AND via BYOK with local PII redaction and verified verbatim citations.
- [ ] Encrypted vault at rest, zero telemetry, clear legal/privilege warnings, signed macOS + Windows binaries.
