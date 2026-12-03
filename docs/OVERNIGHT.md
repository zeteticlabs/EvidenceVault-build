# Overnight case review, Patterns, and the guided path: implementation contract

Status: contract for three parallel builders (A, B, C), written 2026-12-03 on `main` after the
voice-note transcription and document-output branches were merged. Every name, field and event
here is binding: Rust and TypeScript follow it verbatim, so the integrator's merge is
mechanical. If a builder finds the contract wrong, they write the change at the end of this file
under "Contract changes" (who, what, why) and tell the other two; they never silently differ.

Read with: `docs/GUIDED-FLOW.md` (the UX rulebook, binding), `docs/AI-ASSISTANT.md` (prompt,
starters, verify), `docs/CONTRACT.md` (crate APIs, transcripts), `INSTALL-WINDOWS.md`.

Who it is for: one parent, not technical, under stress, on her own Windows laptop:
Intel 4-core 15 W laptop CPU (4 cores / 8 threads, 15 W, Intel UHD graphics, no usable GPU), 16 GB RAM
(15.7 usable), 1366x768 or 1920x1080 at 125-150% scaling. Everything here is sized for that
machine. We tell her: "Start it before bed. In the morning your review is ready."

---

## 1. The guided path

### 1.1 Sidebar

Numbered steps on top, tools below, exactly these words:

| # | Step id (`PathStepId`) | Sidebar label | Screen (`CaseScreen`) |
|---|---|---|---|
| 1 | `Messages` | Bring in your messages | `import` |
| 2 | `Documents` | Add your documents (optional) | `documents` |
| 3 | `Overnight` | Prepare my case overnight | `overnight` (new) |
| 4 | `Review` | Read your morning review | `review` (new) |
| 5 | `Exhibit` | Make an exhibit | `exhibit` |

Tools, below a thin rule: Timeline (`timeline`), Ask your records (`ask`), Settings
(`settings`). Case home (`home`) is the case name at the top of the sidebar.

- A finished step shows a check (`Done` or `Skipped`). The step whose screen is open shows "You
  are here" (computed by the UI from the open screen, not by the backend).
- Keyboard: Ctrl/Cmd+1..5 open steps 1-5, Ctrl/Cmd+6..8 the tools, Ctrl/Cmd+0 Case home.
- `CaseScreen` becomes `"home" | "import" | "documents" | "overnight" | "review" | "exhibit" |
  "timeline" | "ask" | "settings"`. The mock's `?screen=` accepts the two new ones.

### 1.2 Step states (computed by the backend, B)

`case_overview()` returns `CaseHome.path: CasePath`. Rules:

| Step | `Done` when | Otherwise | `detail` examples |
|---|---|---|---|
| Messages | `message_count > 0` | `Todo` | "9,812 messages from 3 conversations" |
| Documents | `document_count > 0` | `Skipped` if she pressed "I have no documents" (`path_skip_documents(true)`), else `Todo` | "14 documents" / "Optional" |
| Overnight | a run finished and nothing was brought in after it finished | `Todo` | "Finished Tuesday 6:10 AM" / "Stopped at step 3 of 6" / "New messages since your last review" |
| Review | the latest finished review was opened (`review_get` sets `opened_utc`) | `Todo` | "Ready to read" |
| Exhibit | `exhibits_made > 0` | `Todo` | "2 exhibits made" |

`CasePath.next` = the first step that is neither `Done` nor `Skipped` (null when all are).
"Nothing brought in after it finished" = no extraction record and no document imported with
`imported_at_utc` later than the run's `finished_utc`.

`NextStep` (existing enum) gains variants so old callers keep working:
`"BringInMessages" | "AddDocuments" | "PrepareOvernight" | "ReadReview" | "MakeExhibit" |
"ReviewTimeline"`; `next_step` maps from `path.next` (`null` -> `ReviewTimeline`).

### 1.3 Case home

- Title: the case name. One sentence: where she is ("You have brought in your messages. Next,
  let the app read through them overnight.").
- One big primary button: "Next: <step label>" opening `path.next`'s screen.
- If `CaseHome.overnight` is a run in state `Paused` or `Stopped` (or `Running` with no live
  job, which means the app or computer stopped), a card ABOVE the Next button:
  "Your overnight review stopped at step 3 of 6 (Listening to voice notes)." Button
  "Continue" -> `overnight_start(false)`. Secondary: "Start over" (in "More options").
- Below: the counts card that exists today, unchanged.

### 1.4 The shared JobCard (C owns, every long job uses it)

`apps/desktop/ui/src/components/JobCard.tsx`. Used by: bring in messages, add documents, the
AI-file downloads (assistant and speech), the speed test, the overnight review, make an
exhibit. One component, four phases; never a bare spinner.

```ts
export type JobPhase = "before" | "running" | "paused" | "done" | "failed";

export interface JobStepView {
  id: string;
  label: string;                          // "Listen to voice notes"
  state: "done" | "now" | "later" | "skipped" | "failed";
  note: string | null;                    // "41 voice notes" | "Skipped: no voice notes in your case"
}

export interface JobNeed {
  id: string;
  label: string;                          // "Plugged in to power"
  state: "ok" | "not_yet" | "unknown";    // ok = ticked by the app; unknown = a reminder only
  hint: string | null;                    // "Plug in the charger" (shown when not_yet)
}

export interface JobAction { label: string; onPress: () => void; disabled?: boolean }

export interface JobCardProps {
  title: string;                          // "Prepare my case overnight"
  phase: JobPhase;
  /** before: one card answering the four questions (GUIDED-FLOW section 3). */
  before?: {
    willDo: string[];                     // ["Read 9,812 messages, month by month", "Listen to 41 voice notes", ...]
    duration: { low_s: number; high_s: number } | null;   // her laptop, from DurationRange
    durationNote: string | null;          // "Based on a speed check of this computer" | "A first guess; ..."
    needs: JobNeed[];
    willNot: string[];                    // ["Nothing leaves this computer", "Nothing is changed or deleted"]
    start: JobAction;                     // the one primary button
    more?: JobAction[];                   // behind "More options"
  };
  /** running / paused. */
  running?: {
    activity: string;                     // "Listening to voice note 12 of 41"
    steps: JobStepView[];
    timeLeft: { low_s: number; high_s: number } | null;
    fraction: number | null;              // 0..1, never moves backwards (the card clamps it)
    meanwhile: string;                    // "You can leave this running and go to bed."
    lockNote: string | null;              // "Your case file will lock itself when this finishes."
    warning: string | null;               // "The laptop is on battery. Plug it in." (shown above the steps)
    pause?: JobAction;                    // running only
    resume?: JobAction;                   // paused only (the primary button then)
    stop?: JobAction;                     // short jobs without pause (import, export)
  };
  done?: {
    changes: string[];                    // "Read 9,812 messages", "Transcribed 39 voice notes"
    needsYou: JobAction[];                // "2 voice notes couldn't be read: listen to them"
    next: JobAction;                      // the one next step
  };
  failed?: {
    what: string;                         // "The AI helper file did not finish downloading."
    safe: string;                         // always "Your case file is safe. Nothing was changed."
    fix: JobAction;                       // one button: "Try again"
    details: string | null;               // error code + message, inside a "Details" fold
  };
}
```

Rules the component enforces: durations print as a range rounded outward ("about 3½ to 5
hours", "about 10 to 15 minutes"; under 1 minute: "less than a minute"); `fraction` is clamped
so the bar never goes back; `prefers-reduced-motion` cross-fades between phases; the card stays
readable at 200% text and 1366x768 (the step list scrolls inside the card, the primary button
stays visible). `formatRange(low_s, high_s)` lives in `ui/src/lib/format.ts` with tests.

---

## 2. The overnight job

### 2.1 What she sees before it starts (the before card)

Screen `overnight`, title "Prepare my case overnight", sentence: "The app reads through your
whole case on this computer and writes you a review to read in the morning."

- willDo (from `OvernightPlan.counts`; skip lines with zero): "Download the AI helper files
  (5.8 GB, once)"; "Read text from 12 document pictures"; "Listen to 41 voice notes (31
  minutes)"; "Answer 8 questions about your case, with sources"; "Read 9,812 messages month by
  month (18 months) and look for patterns"; "Put together your morning review".
- duration: `OvernightPlan.estimate` with note: speed test known -> "Based on a speed check of
  this computer."; defaults -> "A first guess for a laptop like yours. It gets more exact once
  the AI helper files are on this computer."; plus "The download adds about 10-45 minutes,
  depending on your internet." when `download_bytes > 0`.
- needs (`OvernightPlan.needs`, ticked by the app where it can tell): Plugged in to power
  (`Power`, ticked from the OS); Enough free space (`Disk`, ticked: free >= download_bytes +
  2 GB); Keep the lid open (`LidOpen`, reminder: `Unknown`); Don't shut down or restart
  (`NoShutdown`, reminder: `Unknown`). The UI re-reads `power_status()` every 30 s while the
  card is open.
- willNot: "Nothing leaves this computer. The only time the app goes online is to download the
  AI helper files, and only if they are missing."; "Nothing in your case is changed or
  deleted. The review is kept inside your case file, locked with your passphrase.".
- If `notice_needed` (the assistant's opt-in notice was never acknowledged), the before card
  shows the notice text from the Ask screen in a fold "About the AI helper" that is open by
  default, and the start button reads "I understand, start tonight". Pressing it calls
  `assistant_acknowledge_notice()` then `overnight_start(false)`.
- If `assistant_available` is false (old processor, under 15 GB): stages 4-5 are listed as
  skipped with `unavailable_reason`, stages 1-3 still run (voice notes and document pictures
  do not need the AI helper).
- Primary button: "Start tonight". More options: "Check this computer's speed again" (runs
  the speed test), "Start over" (only when there is an unfinished run).

### 2.2 Stages

Ids, labels and units. A stage with nothing to do is `Skipped` with a reason; it is still
listed.

| # | `OvernightStageId` | Step label (her words) | Unit of work = checkpoint | Activity line while running | Skipped when (reason shown) |
|---|---|---|---|---|---|
| 1 | `Prepare` | Get the AI helper files ready | one model file (resumable `.part` download, SHA-256 checked) | "Downloading the AI helper: 2.1 of 5.2 GB" / "Checking this computer's speed" | every file present and speed known: "Already on this computer" |
| 2 | `Documents` | Read text from document pictures | one document | "Reading text from document 3 of 12" | no document without text: "No document pictures need reading" / OCR unavailable: "This computer can't read text from pictures (no reading language installed)" |
| 3 | `VoiceNotes` | Listen to voice notes | one audio file (by SHA-256) | "Listening to voice note 12 of 41" | none untranscribed: "No voice notes in your case" / "All voice notes already listened to" |
| 4 | `Questions` | Answer 8 questions about your case | one starter question | "Answering: Who handled school and medical (question 3 of 8)" | AI helper unavailable on this computer (its reason) |
| 5 | `Months` | Read your messages month by month | one batch of one month (about 2,000 tokens of messages) | "Reading messages from March 2024 (part 2 of 3)" | no messages: "No messages yet" / AI helper unavailable |
| 6 | `Assemble` | Put together your morning review | one unit (the review row) | "Putting together your morning review" | never |

Order is fixed. Stage 1 always runs first; it also runs the speed test (section 2.6) when no
speed is stored, right after the files are ready, so the time left becomes exact.

Stage 2 details (B): documents whose `text` is empty and whose bytes are stored and are a
picture or a scanned PDF (`ingest_docs` OCR, Windows.Media.Ocr / Apple Vision). The text is
derived data: saved to the new `document_texts` table (section 3), never into the raw
`documents` row. The month pass reads `documents.text` or, when empty, the `document_texts`
text, labelled "(text read from the picture)". Ask and stage 4 retrieval (`retrieval.rs`, A's
file) pick it up at integration: the integrator adds the same fallback there once both
branches are in (a few lines; listed in section 9 under Integration).

Stage 3 details (B): `vault.attachments_needing_transcripts()`, one `transcribe::Transcriber`
loaded once for the stage (about 1 GB, freed before stage 4), `Vault::save_transcript` per
note. A note that fails to decode becomes a Check ("voice note could not be listened to"), not
a stage failure. B calls the `transcribe` crate and the vault directly; A's
`transcription.rs` is not needed by B (both on `main` already).

Stage 4 details (B): the 8 starters from `case_assistant::starters()`, the same retrieval,
prompt and `verify()` as Ask, on the CPU budget (`CPU_EVIDENCE_TOKENS` = 2,000). `max_tokens`
600, temperature 0.2, `n_ctx` 4,096. The verified text (removed lines dropped) is saved; if no
line with a source survives, nothing is saved for that starter and a Check says "No checked
answer for <label>".

Stage 5 details (B): see section 4.4 (one prompt per batch gives both the month notes and the
pattern candidates). Months are read NEWEST FIRST, so a run that has to stop (morning, a big
case on a slow laptop) has covered the most recent months, which matter most; it continues
with older months the next time. Batches are built by code: the month's messages in time order in the
case's time zone (`Settings.default_timezone`), voice-note transcripts as their own lines
"(voice note transcript)", minus messages with no words (tapbacks, stickers, emoji only, empty
text), split at about 2,000 tokens (estimate tokens as `ceil(chars / 3) + 4` per line; Gemma
counts digits one by one). A month whose message fingerprint (SHA-256 of its sorted message
GUIDs plus transcript ids) matches a month of the last finished run is copied from that run
without a model call, so a second overnight run only reads new months.

Stage 6 (B): builds and saves the `MorningReview` (section 5): pure code, no model.

### 2.3 Running, pausing, resuming, crashes

- The overnight run is one job (`JobKind::Overnight`, one at a time; Busy otherwise). It emits
  `overnight-progress` at least every 2 s while a unit runs (time left moves) and at every
  unit end, and one `overnight-done` at the end.
- Checkpoint: each unit's results and its `review_units` row are written in ONE vault
  transaction. A unit is either fully saved or not at all.
- Pause (`overnight_pause()` or `job_cancel(job)`): the current unit stops at once (worker
  cancel, transcriber cancel) and is discarded; run state -> `Paused`; `overnight-done` with
  outcome `Paused`. Keep-awake is released and auto-lock works again while paused. If stage 4
  is finished, the pause also assembles a partial review from what is saved (pure code, under
  a second), so step 4 has something to read in the morning.
- Resume: `overnight_start(false)` continues the newest unfinished run (`Running` without a
  live job, `Paused` or `Stopped`) and skips every unit already in `review_units`.
- Manual lock while running: `lock_case` cancels jobs (as today): the run becomes `Paused` with
  `stop_reason` "The case was locked." The worker is killed (it holds case text).
- Crash, power loss, restart: the run is left `Running` in the vault with no live job. On the
  next unlock `overnight_status()` / `case_overview()` report it as `Stopped` with
  `stop_reason` "The app or the computer stopped before it finished." and Case home shows the
  Continue card.
- Battery: while running, every 60 s B reads the power status; on battery below 20% it pauses
  with `stop_reason` "Paused because the battery is low. Plug in the charger and press
  Continue." On battery above 20% the progress carries `warning` "The laptop is on battery.
  Plug it in so it doesn't run out overnight."
- Sleep: keep-awake prevents idle sleep; if the computer sleeps anyway (lid closed), the job
  simply continues on wake. Nothing to resume.
- Failure of a whole stage (model will not load, out of memory): run state `Failed`, done
  outcome `Failed` with an `ApiError`; finished units stay saved; Continue retries from there.

### 2.4 Keep-awake and auto-lock (B)

- `apps/desktop/src-tauri/src/power.rs`: `KeepAwake::start() -> Option<KeepAwake>` (RAII,
  released on drop). Windows: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)`
  called on the overnight job's own thread (the state belongs to that thread; reset with
  `ES_CONTINUOUS` on drop). The display may sleep; the system may not. macOS:
  `IOPMAssertionCreateWithName(kIOPMAssertionTypePreventUserIdleSystemSleep, ...)`, released
  with `IOPMAssertionRelease` (or `/usr/bin/caffeinate -i -w <pid>` killed on drop if the
  IOKit binding is not worth it). Other targets: `None`.
- `power_status() -> PowerStatus`: Windows `GetSystemPowerStatus` (`ACLineStatus` 1 = on AC,
  0 = battery, 255 = unknown; `BatteryLifePercent`); macOS `IOPSCopyPowerSourcesInfo` or
  parse `pmset -g ps` ("AC Power" / "Battery Power", "NN%"); free disk on the case folder's
  volume (`GetDiskFreeSpaceExW` / `statvfs`).
- Auto-lock: `Core::check_idle` already does nothing while any job runs, so the overnight job
  suspends it. The progress always carries `lock_note` "Your case file will lock itself when
  this finishes." When the run finishes (outcome `Finished`), B calls
  `lock_case(LockReason::OvernightDone)` after the done event, which emits `locked` with that
  reason. The Open screen then says: "Your overnight review is ready. Your case file locked
  itself to keep it private. Enter your passphrase to read it." A paused or failed run does
  not lock (auto-lock takes over as usual).

### 2.5 The estimate

All times are for HER computer. Never a best case.

Per-unit timings (`SpeedProfile`): `s_per_1k_prompt_tokens`, `s_per_generated_token`,
`s_per_audio_minute`, `s_per_document_page`, `assistant_load_s`, `speech_load_s`. Source: the
first-use speed test on her computer (stored in `settings.json`, section 2.6); until then the
defaults in `case_review::DEFAULT_SPEED` (= the CI benchmark numbers in section 8; x1.5 for
her 15 W chip only when the runner has 4 or more threads, x1.0 on today's 2-thread runner).

Work counted (B, `case_review::estimate(&OvernightCounts, &SpeedProfile) -> DurationRange`):

```
documents   = document_pages_to_read * s_per_document_page
voice       = speech_load_s + voice_minutes * s_per_audio_minute            (0 when no notes)
questions   = 1.15 * s_per_1k_prompt_tokens + 8 * (2.05 * s_per_1k_prompt_tokens + 350 * s_per_generated_token)
months      = 0.65 * s_per_1k_prompt_tokens + batches * (2.05 * s_per_1k_prompt_tokens + 110 * s_per_generated_token)
load        = assistant_load_s                                               (0 when stages 4-5 skip)
base        = documents + voice + questions + months + load
range       = [base * 1.1, base * 1.5]   rounded outward to the next 15 min (or 5 min under 1 h)
```

`batches` is counted by the same code that builds them (exact, from the case). The shared
instructions are read once per stage, not once per call, because the worker keeps them cached
(section 2.7): the Ask system prompt (1,150 tokens) once for stage 4, the month instructions
(650 tokens) once for stage 5. Each question then reads 2,000 tokens of evidence + 50 and
writes 350 tokens on average; each batch reads 2,000 tokens of messages + 50 and writes 110 on
average (capped at 200). Downloads are not in `base`; the before card adds a separate line.

When `range.high_s` is over 9 hours, the before card says so plainly instead of promising one
night: "This is a big case for this computer: about {low} to {high}. Start it tonight; in the
morning you can pause it and use your laptop. It reads your newest months first and carries on
where it stopped when you press Continue." The morning review then shows what was read so far
(section 5, `MorningReview.partial`).

Time left while running = the same formula over the units not yet done, using the speeds
measured so far in this run when at least 3 units of that kind are done (running averages),
times [1.0, 1.3]. It never shows less than 1 minute and never goes up by more than 20% between
two progress events unless the stage changes.

### 2.6 Speed test (B)

The before card's estimate is only as good as the speed numbers, so the speed test runs as soon
as both models are on the computer (automatically, as the first unit after the downloads in
stage 1, and from "Check this computer's speed again"). Until then the card says "A first guess
for a laptop like yours" and shows the default range.

`speed_test_run()` -> job (`JobKind::SpeedTest`), events `speed-test-progress` and
`speed-test-done`. Needs both models present (else returns `ErrorCode::NotFound` "The AI
helper files are not on this computer yet."). Steps, about 2 minutes on her laptop: load the
assistant model (`assistant_load_s`); one fixed fictional ~1,000-token prompt with 32 answer
tokens (`case_review::SPEED_PROMPT`, generated like `.github/scripts/bench.py`'s evidence
lines) -> prompt and generation speeds; transcribe the fictional 4.6 s clip
`crates/transcribe/testdata/en.opus` (embedded with `include_bytes!`) three times ->
`s_per_audio_minute` (load time measured separately); read one embedded fictional page
picture, `apps/desktop/src-tauri/assets/speed-page.png` (a typed letter from Alex Example) ->
`s_per_document_page` (when OCR is unavailable the default stays). Stored as `AppConfig.overnight.speed`
(no case data). Stage 1 runs it automatically when missing.

### 2.7 The worker keeps the shared instructions (B, `crates/local-llm`)

Prompt reading dominates on a CPU (section 8: about 10 tokens a second on the CI runner), and
every call of a stage starts with the same instructions. The worker therefore keeps its llama
context between requests and, for a new request, keeps the cached tokens up to the first token
that differs from the previous prompt (`llama_memory_seq_rm` from that position), decoding
only the rest. Requests gain `"keep_prefix": true` (default false keeps today's behaviour for
Ask); `done` gains `"cached_tokens": n`. The cache is dropped when `n_ctx` changes, after an
error, and with the process on lock. The prompt order is fixed so the shared part comes first:
system text, then the items, then the question. Tests: two requests with the same system text
report `cached_tokens` >= its length and the same answer as without the cache (temperature 0).

---

## 3. Vault schema 5 (B)

`SCHEMA_VERSION` "5"; `UPGRADE_4_TO_5` like `UPGRADE_3_TO_4`: no existing row changes; the
upgrade checks the raw digest first and records a `schema_upgraded` event (same rules as 3->4).
A new vault runs SCHEMA + every upgrade (same tables either way).

```sql
-- Bookkeeping for overnight runs (not evidence; not digested).
CREATE TABLE review_runs (
    id              TEXT PRIMARY KEY,           -- uuid
    state           TEXT NOT NULL,              -- 'Running' | 'Paused' | 'Stopped' | 'Finished' | 'Failed'
    stop_reason     TEXT,
    started_utc     TEXT NOT NULL,
    updated_utc     TEXT NOT NULL,
    finished_utc    TEXT,
    opened_utc      TEXT,                       -- first time the finished review was opened
    stage           TEXT NOT NULL,              -- OvernightStageId
    plan_json       TEXT NOT NULL,              -- counts, model ids, time zone, late-night hours, estimate
    review_json     TEXT                        -- the assembled MorningReview (stage 6), verified content only
);
CREATE TABLE review_units (
    run_id          TEXT NOT NULL REFERENCES review_runs(id),
    unit_key        TEXT NOT NULL,              -- 'file:gemma4-e4b', 'doc:<id>', 'voice:<sha256>', 'q:<starter_id>', 'month:2024-03:2', 'assemble'
    stage           TEXT NOT NULL,
    state           TEXT NOT NULL,              -- 'Done' | 'Failed' | 'Skipped' | 'Copied'
    detail          TEXT,                       -- failure words for Things to check
    ms              INTEGER NOT NULL,           -- time it took (feeds time left)
    finished_utc    TEXT NOT NULL,
    PRIMARY KEY (run_id, unit_key)
);

-- Derived data (digested as review_digest; every save audited).
CREATE TABLE document_texts (
    document_id     TEXT PRIMARY KEY,           -- documents.id
    method          TEXT NOT NULL,              -- 'Ocr:<engine>'
    text            TEXT NOT NULL,
    created_utc     TEXT NOT NULL,
    content_sha256  TEXT NOT NULL
);
CREATE TABLE review_answers (
    run_id          TEXT NOT NULL REFERENCES review_runs(id),
    starter_id      TEXT NOT NULL,
    text            TEXT NOT NULL,              -- verified text with [S#] labels
    sources_json    TEXT NOT NULL,              -- AnswerSource[]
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
    month           TEXT NOT NULL,              -- 'YYYY-MM' in the run's time zone
    batch           INTEGER NOT NULL,           -- 1-based
    fingerprint     TEXT NOT NULL,              -- of the whole month (section 2.2)
    notes_json      TEXT NOT NULL,              -- ReviewNote[] (verified)
    message_count   INTEGER NOT NULL,
    safety          INTEGER NOT NULL,
    model_id        TEXT NOT NULL,
    created_utc     TEXT NOT NULL,
    content_sha256  TEXT NOT NULL,
    PRIMARY KEY (run_id, month, batch)
);
CREATE TABLE pattern_candidates (
    message_guid    TEXT NOT NULL,
    category        TEXT NOT NULL,              -- PatternCategoryId
    quote           TEXT NOT NULL,              -- verified word for word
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
    decision        TEXT NOT NULL,              -- 'Kept' | 'NotRelevant'
    decided_utc     TEXT NOT NULL,
    PRIMARY KEY (message_guid, category)
);
```

Integrity, exactly like transcripts:
- `review_digest(conn)`: digest over `document_texts`, `review_answers`, `review_months`,
  `pattern_candidates` (rows in key order, each row's `content_sha256`), kept apart from
  `raw_digest` and `transcript_digest`.
- Every save of derived rows is audited (`review_saved` with `{run_id, unit_key,
  review_digest}`); one event per unit, never per row. A save is refused
  (`VaultError::Corrupt`) when the tables no longer match their last recorded digest.
- `verify()` re-hashes every derived row (`review_rows_altered`) and reports
  `review_digest_matches: Option<bool>` (added to `VerifyReport` and `is_ok()`).
- Decisions: `pattern_decide(guid, category, decision)` writes the row and an audit event
  `pattern_decision` `{message_guid, category, decision}`; `Kept` also calls `add_tag` with the
  category's tag (its own `tag_added` event, as today). Undo (`decision` null) deletes the row
  and removes the tag only if this decision added it (audited `pattern_decision_undone`).
- Run bookkeeping writes (`review_runs`, `review_units` without derived rows) are not audited
  individually; `review_started`, `review_paused`, `review_finished` events are.
- Wiping or deleting nothing: no command deletes derived review rows in v1 (a fresh run adds a
  new run; months copy forward).

vault-core API (B, `crates/vault-core/src/review.rs`, re-exported from lib.rs): `begin_run`,
`run`, `runs`, `set_run_state`, `unit_done(run, unit_key) -> bool`, `save_unit(run, UnitSave)`
(one transaction: derived rows + unit row + audit), `month_fingerprint(month, tz)`,
`latest_finished_run`, `copy_month(from_run, to_run, month)`, `save_review(run, json)`,
`mark_review_opened`, `pattern_candidates(filter)`, `pattern_decide`, `document_text(id)`,
`documents_needing_text()`. Exact signatures are B's; the tables above are the contract.

---

## 4. Patterns in the messages

### 4.1 Categories (ids, plain names, one-sentence descriptions, tags)

Our own wording, informed by the power-and-control categories domestic-violence advocates use.
Applied to both parents the same way. The UI shows the name and the sentence; "Keep this"
adds the tag.

| `PatternCategoryId` | Name (UI) | Description (UI, one sentence) | Tag added on "Keep this" |
|---|---|---|---|
| `Threats` | Threats | Messages that threaten the children, custody, money or someone's safety. | Threats |
| `Insults` | Insults and name-calling | Messages that call someone names or put them down. | Insults and name-calling |
| `Controlling` | Controlling demands | Messages that tell the other parent where to go, who to see, how to spend money or how the schedule must be. | Controlling demands |
| `Monitoring` | Checking up and tracking | Messages that keep checking where someone is or who they are with, or show they are being watched or tracked. | Checking up and tracking |
| `ChildrenKeptAway` | Keeping the children away | Messages about keeping the children from the other parent or breaking the agreed schedule. | Keeping the children away |
| `ThroughTheChildren` | Running the other parent down through the children | Messages that put the other parent down to the children, or use the children to pass on messages or pressure. | Running the other parent down through the children |
| `DenyingTheRecord` | Denying what the record shows | Messages that deny something the other messages show was said or happened. | Denying what the record shows |
| `BlameShifting` | Blaming the other parent | Messages that put the blame for a problem on the other parent instead of dealing with it. | Blaming the other parent |
| `AffectionAfterConflict` | Sudden affection after a conflict | Messages with intense affection, apologies or big promises soon after an argument (the cycle people call love bombing). | Sudden affection after a conflict |

`case_review::PATTERN_CATEGORIES: [PatternCategory; 9]` holds these strings (B); the mock
copies them verbatim (C). Each tag is its category's name, so Patterns, the tag list and the
exhibit use the same words (round 1 hardening, 2026-12-03; earlier builds used names such as
"Monitoring / Tracking"). Her own messages are never tagged with a category: "Keep for my
lawyer" adds `case_review::OWN_KEEP_TAG`, "For my lawyer". `case_review::PATTERN_TAGS` holds
the nine names and "For my lawyer"; they appear in the tag picker after the presets.

Fixed wording (UI, C):
- Intro: "These describe what the messages say. Whether they amount to abuse or anything else
  is for the court to decide."
- Caution: "The AI helper picked these out, and it can get things wrong: it can miss sarcasm or
  jokes. Treat this list as a starting point. Nothing is tagged until you press Keep this."
- People: "Talk these through with your lawyer. A domestic violence advocate can also help:
  call 1-800-799-7233 or text START to 88788."
- Her own messages, on each such item: "Your lawyer should see these too."
- When `MorningReview.safety` is true: the existing SAFETY BLOCK at the very top of the review
  and at the top of Patterns, never inside a fold.

### 4.2 Candidates and decisions

```ts
// ipc-types.ts (C); Rust in types.rs (B) with the same fields
export type PatternCategoryId =
  | "Threats" | "Insults" | "Controlling" | "Monitoring" | "ChildrenKeptAway"
  | "ThroughTheChildren" | "DenyingTheRecord" | "BlameShifting" | "AffectionAfterConflict";

export interface PatternCategory {
  id: PatternCategoryId;
  name: string;
  description: string;
  tag: string;
}

export type CandidateState = "Pending" | "Kept" | "NotRelevant";

export interface PatternCandidate {
  /** `${message_guid}|${category}`: stable across runs. */
  id: string;
  category: PatternCategoryId;
  message_guid: string;
  /** Word for word from the message (checked). */
  quote: string;
  sent_utc: UtcString;
  /** "YYYY-MM" in the case time zone. */
  month: string;
  /** Display name of the sender, "You" for her. */
  sender_name: string;
  from_me: boolean;
  chat_name: string | null;
  state: CandidateState;
  decided_utc: UtcString | null;
}

export type PatternDecision = "Keep" | "NotRelevant" | "Undo";
```

Rust: `pub enum PatternCategoryId { Threats, Insults, ... }` (unit variants, default serde,
`Ord` so it can key a `BTreeMap`), `pub enum CandidateState`, `pub enum PatternDecision`,
`pub struct PatternCategory { id, name: String, description: String, tag: String }`,
`pub struct PatternCandidate { id: String, category, message_guid: String, quote: String,
sent_utc: DateTime<Utc>, month: String, sender_name: String, from_me: bool, chat_name:
Option<String>, state: CandidateState, decided_utc: Option<DateTime<Utc>> }`.

### 4.3 Code-computed metrics (no AI)

```ts
export interface PatternMetricsQuery {
  late_start_hour: number;       // default Settings.late_night_start_hour (23)
  late_end_hour: number;         // default Settings.late_night_end_hour (5); window wraps midnight
  burst_min_messages: number;    // default 5
  burst_window_minutes: number;  // default 10
  pressure_min_run: number;      // default 3
}

export interface PersonRef {
  /** "me" for her, else the handle key. */
  key: string;
  name: string;
  is_me: boolean;
}

export interface PersonMonth {
  person: string;                // PersonRef.key
  month: string;                 // "YYYY-MM", or "all" in totals
  messages: number;
  /** Times this person sent >= burst_min_messages within burst_window_minutes. */
  bursts: number;
  /** Messages sent inside the late-night window, in the case time zone. */
  late_night: number;
  /** Runs of >= pressure_min_run messages in a row from this person before the other replied. */
  pressure_runs: number;
  longest_run: number;
  /** Category counts of messages she kept ("Keep this"). Every category present, 0 if none. */
  kept: Record<PatternCategoryId, number>;
  /** Category counts of AI candidates still Pending (not "Not relevant"). */
  candidates: Record<PatternCategoryId, number>;
}

export interface PatternMetrics {
  query: PatternMetricsQuery;
  timezone: string;
  /** Her first, then the other people by message count (at most 4; the rest are left out). */
  people: PersonRef[];
  /** Every month from the first to the last message, oldest first, gaps included. */
  months: string[];
  rows: PersonMonth[];
  totals: PersonMonth[];
}
```

Rules: a burst is counted once per window (the next burst starts after the window closes);
a pressure run is broken by any message from anyone else in the same chat; group chats count
like one-to-one chats. Computed in `case_review::metrics` from vault-core queries; on her
laptop for 10k messages it must answer in under 2 s (it is called when the Patterns section
opens and when she changes the late-night hours).

UI (C): per category and per metric, simple horizontal bars per month, her and each other
person side by side, labelled with numbers (not colour alone). Kept and candidate counts are
drawn differently (solid vs outlined) and named in a legend: "you kept" / "worth a look".
Above the bars one line says what late night means with a "Change" link: "Late night here
means 11 PM to 5 AM." Changing it saves `Settings.late_night_start_hour` / `_end_hour` and
re-reads `patterns_metrics`. Counts only, no AI: the screen says "Counted by the app, not the
AI helper."

### 4.4 The month pass (stage 5): prompt, output and checks (B)

One model call per batch. System prompt `case_review::MONTH_PROMPT` (used word for word; B may
tune it against the fictional test case and records each change here):

```
You read part of a parent's own message records for a child custody case, on her computer.
Work only from the ITEMS below. You are not a lawyer. Do not give legal advice.
In the items, "You" is the parent who keeps these records; call her "you" and everyone else by
the first name shown in the items.

Write two kinds of lines, nothing else: first the FLAG lines, then the NOTE lines.

FLAG lines (at most 4): a message that fits one of these categories, applied to both
parents the same way:
Threats: threatens the children, custody, money or someone's safety.
Insults: calls someone names or puts them down.
Controlling: tells the other parent where to go, who to see, how to spend money or how the schedule must be.
Monitoring: keeps checking where someone is or who they are with, or shows they are watched or tracked.
ChildrenKeptAway: keeps the children from the other parent or breaks the agreed schedule.
ThroughTheChildren: puts the other parent down to the children or uses the children to pass on messages or pressure.
DenyingTheRecord: denies something the other items show was said or happened.
BlameShifting: puts the blame for a problem on the other parent.
AffectionAfterConflict: intense affection, apologies or big promises soon after an argument.
FLAG: <Category> | [S#] | <sender exactly as in the item> | <YYYY-MM-DD> | "<exact words copied from that one item>"

NOTE lines (at most 3, after the FLAG lines): what happened in these items, neutrally:
exchanges of the children, schedule changes and who asked, school and medical matters, and the
tone of the messages. Sum up; do not retell each message.
NOTE: <one short sentence> [S#]
Every NOTE ends with the label of each item it is based on. Stop after the third NOTE.

Rules: describe, do not judge. Never call anyone abusive, a liar, a narcissist or unfit, and
never say what anything means legally. Quote word for word or not at all. If nothing fits a
category, write no FLAG. If there is nothing to note, write: NOTE: Nothing to note.
A recorded conversation's speaker is the one shown on its line. A line whose speaker says
"(not confirmed)" may be called only by that label, never by a name, "you", he, she or a role.

ITEMS
Each item is: [S#] HH:MM sender: text, under the date it was sent.
{ITEMS}
```

Items, compact to save tokens on the CPU, grouped by day: a day line `2024-03-14`, then one
line per item `[S7] 18:02 Alex: Can we swap this weekend?` (first name or "You"; a voice note
line ends with "(voice note transcript)"; a document line `[S9] document: <title>: <text>`).
FLAG dates are checked against the item's day line. `max_tokens` 260, temperature
0.1, `n_ctx` 4,096, `keep_prefix` true.

Checks (B, `case_review::check_batch(output, &Batch) -> BatchResult`); anything that fails
is dropped silently and counted, never shown:
- NOTE: every label exists in the batch; no quote unless it passes the quote check; no line
  that labels a person (abusive, abuser, liar, narcissist, manipulative, unfit, crazy, psycho,
  toxic: `case_review::LABEL_WORDS`). This word check applies to the AI's own words only, never
  to a FLAG quote: quotes are her records and stay exactly as written.
- FLAG: category is one of the 9 ids; exactly one label, present in the batch; the sender
  matches the item's sender (case-insensitive, first name or full name, "You" for her); the
  date matches the item's local date; the quote is word for word in that item's text (same
  normalisation as `case_assistant::verify`: whitespace, curly quotes, ellipsis), at least 2
  words, at most 60. Fails -> candidate dropped.
- Danger cues: the same word list the Ask screen uses (move `question_needs_safety`'s list to
  `case_assistant::safety::danger_cue(text) -> bool`, B) on every batch's item text; any hit
  sets the month's `safety`.
- A candidate that already exists for (message, category) is not added twice; a decision she
  made in an earlier run stays.

---

## 5. The morning review (screen `review`, B builds it, C shows it)

```ts
export type ReviewSection = "Answers" | "Months" | "Patterns" | "VoiceNotes" | "Checks";

export interface LookFirst {
  label: string;                 // "12 messages are worth a look in Patterns"
  section: ReviewSection;
}

export interface ReviewSummary {
  /** One sentence, made by code: "Overnight the app read 9,812 messages from 18 months, listened to 39 voice notes and answered 8 questions." */
  headline: string;
  /** At most 4 short lines of what was found, made by code from counts. */
  found: string[];
  /** At most 3, in this order of priority: safety, patterns pending, things to check, answers. */
  look_first: LookFirst[];
}

export interface ReviewAnswer {
  starter_id: string;
  label: string;                 // the starter's button text
  question: string;
  /** Verified text with [S#] labels; every label is in sources. */
  text: string;
  sources: AnswerSource[];       // existing type from Ask
  items_considered: number;
  safety: boolean;
}

export interface ReviewNote {
  text: string;                  // one sentence with [S#] labels
  sources: AnswerSource[];
}

export interface ReviewMonth {
  month: string;                 // "2024-03"
  label: string;                 // "March 2024"
  messages: number;
  voice_notes: number;
  notes: ReviewNote[];           // empty: "Nothing to note."
  candidates: number;            // Pending + Kept for this month
  safety: boolean;
}

export interface ReviewPatterns {
  categories: PatternCategory[]; // all 9, in table order
  candidates: PatternCandidate[];// Pending first (oldest first), then Kept, then NotRelevant
  pending: number;
  kept: number;
  not_relevant: number;
}

export interface VoiceNoteItem {
  message_guid: string;
  attachment_sha256: Sha256Hex;
  sent_utc: UtcString;
  sender_name: string;
  from_me: boolean;
  duration_ms: number;
  /** First 200 characters of the transcript. */
  excerpt: string;
  incomplete: boolean;
}

export interface ReviewVoiceNotes {
  transcribed: number;
  minutes: number;
  items: VoiceNoteItem[];        // newest first
  /** Transcript::notice() short form, shown once above the list. */
  notice: string;
}

export type CheckKind =
  | "VoiceNoteUnreadable" | "DocumentUnreadable" | "AnswerNotChecked"
  | "MonthNotRead" | "StageSkipped" | "LinesLeftOut";

export interface ReviewCheck {
  kind: CheckKind;
  label: string;                 // "2 voice notes couldn't be listened to"
  detail: string | null;         // plain words; no codes
  message_guid: string | null;   // opens it in the timeline
  document_id: string | null;
}

export interface MorningReview {
  run_id: string;
  finished_utc: UtcString;
  model_name: string;            // "Standard (Gemma 4 E4B)"
  speech_model_name: string | null;
  /** True when any danger cue was found: the SAFETY BLOCK shows first, unfolded. */
  safety: boolean;
  safety_block: string;          // case_assistant::SAFETY_BLOCK
  summary: ReviewSummary;
  answers: ReviewAnswer[];
  months: ReviewMonth[];         // oldest first
  patterns: ReviewPatterns;
  voice_notes: ReviewVoiceNotes;
  checks: ReviewCheck[];
  /** Shown at the top in small print. */
  ai_notice: string;             // "Written by the AI helper on this computer and checked line by line against your records. It can still be wrong. It is not legal advice."
  /** "Lines the app could not check were left out: 7." (null when 0) */
  left_out_note: string | null;
  /** Set when the run stopped before every month was read: "Read so far: March 2025 back to
   *  October 2024. Press Continue tonight to read the older months." Shown under the summary. */
  partial: string | null;
}
```

Layout (C, GUIDED-FLOW section 7): the safety block (when `safety`), then the summary
(headline, found, look first as buttons that scroll to the section), then five folding
sections in this order: "Answers to your questions", "Month by month", "Patterns in the
messages", "Voice notes listened to", "Things to check". About 5 items show before "Show more".
Each source chip (`[S3] Mar 14, Alex`) opens the message in the Timeline (focus item) and has
"Tag this" (opens the existing tag picker for that message). Pattern items: quote, date, who
sent it, category name, "Keep this" (primary) and "Not relevant"; after a decision, a small
"Undo".

Kept only in the case file: the review is never added to an exhibit, a CSV or the custody
JSON. Its "Save a copy" (in "More options") first shows: "This copy is an AI draft, not
evidence. The other side may be able to ask for it. Ask your lawyer before you save or share
it." Buttons: "Save a copy" / "Cancel". It writes `Morning review (AI draft) YYYY-MM-DD.docx`
into the folder she picks (create-new; " (2)" if taken), with the AI notice on top of every
page, and records `review_copy_saved {run_id, sha256}` in the audit log.

---

## 6. IPC: commands, types, events

Conventions as `ipc-types.ts` states (snake_case fields, default externally tagged enums,
`Option<T>` = `T | null`, `DateTime<Utc>` = RFC 3339). Commands use
`#[tauri::command(rename_all = "snake_case")]`; argument objects are listed with their exact
keys. Every Rust struct derives `Clone, Debug, PartialEq, Serialize, Deserialize`.

### 6.1 New and changed shared types

```ts
// ---- guided path
export type PathStepId = "Messages" | "Documents" | "Overnight" | "Review" | "Exhibit";
export type PathStepState = "Done" | "Skipped" | "Todo";
export interface PathStep { id: PathStepId; number: number; state: PathStepState; detail: string | null }
export interface CasePath { steps: PathStep[]; next: PathStepId | null }
// CaseHome gains:   path: CasePath;   overnight: OvernightRunInfo | null;
// NextStep becomes: "BringInMessages" | "AddDocuments" | "PrepareOvernight" | "ReadReview" | "MakeExhibit" | "ReviewTimeline"
// Settings gains:   late_night_start_hour: number (0-23, default 23); late_night_end_hour: number (0-23, default 5)
// LockReason gains: "OvernightDone"

// ---- overnight
export type OvernightStageId = "Prepare" | "Documents" | "VoiceNotes" | "Questions" | "Months" | "Assemble";
export type StageState = "Done" | "Now" | "Later" | "Skipped" | "Failed";
export interface OvernightStage {
  id: OvernightStageId;
  number: number;                // 1-6
  label: string;                 // section 2.2 "Step label"
  state: StageState;
  units_done: number;
  units_total: number;
  note: string | null;           // skip reason, or a result such as "39 of 41 voice notes"
}
export interface DurationRange { low_s: number; high_s: number }
export type NeedId = "Power" | "Disk" | "LidOpen" | "NoShutdown";
export type NeedState = "Ok" | "NotYet" | "Unknown";
export interface OvernightNeed { id: NeedId; label: string; state: NeedState; hint: string | null }
export interface OvernightCounts {
  messages: number;
  months: number;
  batches: number;
  voice_notes: number;           // all audio attachments
  voice_notes_to_transcribe: number;
  voice_minutes: number;         // of those to transcribe, rounded up
  documents_to_read: number;
  document_pages_to_read: number;
  questions: number;             // 8, or 0 when the AI helper is unavailable
}
export type ModelKind = "Assistant" | "Speech";
export interface ModelFileNeed { kind: ModelKind; id: string; name: string; bytes: number; present: boolean }
export type SpeedSource = "SpeedTest" | "Defaults";
export interface SpeedProfile {
  source: SpeedSource;
  measured_utc: UtcString | null;
  s_per_1k_prompt_tokens: number;
  s_per_generated_token: number;
  s_per_audio_minute: number;
  s_per_document_page: number;
  assistant_load_s: number;
  speech_load_s: number;
  threads: number;
}
export type RunState = "Running" | "Paused" | "Stopped" | "Finished" | "Failed";
export interface OvernightRunInfo {
  run_id: string;
  state: RunState;               // "Running" only while a live job runs; otherwise "Stopped"
  stop_reason: string | null;
  started_utc: UtcString;
  updated_utc: UtcString;
  finished_utc: UtcString | null;
  stage: OvernightStageId;
  stage_number: number;
  stage_label: string;
}
export interface OvernightPlan {
  counts: OvernightCounts;
  stages: OvernightStage[];      // all 6, "Later" or "Skipped" (with note)
  estimate: DurationRange;
  speed: SpeedProfile;
  needs: OvernightNeed[];
  downloads: ModelFileNeed[];    // every model the run needs, present or not
  download_bytes: number;        // sum of the missing ones
  assistant_available: boolean;
  unavailable_reason: string | null;
  notice_needed: boolean;
  unfinished: OvernightRunInfo | null;
  last_finished: OvernightRunInfo | null;
}
export interface PowerStatus {
  on_ac_power: boolean | null;   // null: cannot tell (desktop PC without battery reports true)
  battery_percent: number | null;
  free_disk_bytes: number | null;
  keep_awake_supported: boolean;
}
export interface OvernightProgress {
  job: string;
  run_id: string;
  stage: OvernightStageId;
  activity: string;              // section 2.2 "Activity line"
  stages: OvernightStage[];
  time_left: DurationRange | null;
  /** 0..1 of the estimated work; never smaller than in the previous event. */
  fraction: number;
  lock_note: string;             // "Your case file will lock itself when this finishes."
  warning: string | null;        // battery, keep-awake refused
}
export type OvernightOutcome = "Finished" | "Paused" | "Failed";
export interface OvernightDone {
  job: string;
  run_id: string;
  outcome: OvernightOutcome;
  /** For the done card (Finished only): counts lines in her words. */
  changes: string[];
  stop_reason: string | null;
  error: ApiError | null;
  /** True when the case locks right after this event (Finished). */
  locks_now: boolean;
}
export interface OvernightStatus {
  job: string | null;            // the live overnight job, if one runs
  progress: OvernightProgress | null;  // its latest progress
  run: OvernightRunInfo | null;  // newest run (any state)
}
export interface SpeedTestProgress { job: string; activity: string; done: number; total: number }
export interface SpeedTestDone { job: string; profile: SpeedProfile | null; error: ApiError | null }
```

Rust (`types.rs`, B) mirrors each one: `PathStepId`, `PathStepState`, `OvernightStageId`,
`StageState`, `NeedId`, `NeedState`, `ModelKind`, `SpeedSource`, `RunState`,
`OvernightOutcome`, `CheckKind`, `ReviewSection`, `PatternCategoryId`, `CandidateState`,
`PatternDecision` are unit-variant enums; numbers are `u64` (counts, bytes, ms), `u32`
(`number`, `stage_number`, hours as `u8`), `f64` (seconds, `fraction`); `Record<PatternCategoryId,
number>` is `BTreeMap<PatternCategoryId, u64>` with every key present.

### 6.2 Commands (B registers and implements, C mirrors in `Commands` and `api.ts`)

| Command | args | result | Notes |
|---|---|---|---|
| `case_overview` (changed) | `{}` | `CaseHome` | gains `path`, `overnight` |
| `path_skip_documents` | `{ skip: boolean }` | `CasePath` | stored per case folder in `AppConfig.overnight.skipped_documents` |
| `overnight_plan` | `{}` | `OvernightPlan` | fast (< 1 s for 10k messages); no model loaded |
| `power_status` | `{}` | `PowerStatus` | polled every 30 s by the before card and while running |
| `overnight_start` | `{ fresh: boolean }` | `JobStarted` | `fresh: false` continues the unfinished run if any; events `overnight-progress`, `overnight-done` |
| `overnight_pause` | `{}` | `null` | same as `job_cancel(job)`; no-op when none runs |
| `overnight_status` | `{}` | `OvernightStatus` | for screens opened mid-run and after unlock |
| `speed_test_run` | `{}` | `JobStarted` | events `speed-test-progress`, `speed-test-done` |
| `review_get` | `{}` | `MorningReview \| null` | newest finished run, or the newest paused/stopped run that finished stage 4 (then `partial` is set); sets `opened_utc` the first time |
| `review_decide` | `{ candidate_id: string; decision: PatternDecision }` | `PatternCandidate` | Keep adds the tag; Undo reverts |
| `review_save_copy` | `{ dir: string }` | `string` | the full path written |
| `patterns_metrics` | `{ query: PatternMetricsQuery }` | `PatternMetrics` | no AI |

Transcription and exhibit commands (A implements in `transcription.rs` / `export.rs`; C
mirrors):

| Command | args | result | Notes |
|---|---|---|---|
| `transcribe_status` | `{}` | `TranscribeStatus` | |
| `transcribe_enable` | `{ enabled: boolean }` | `TranscribeStatus` | the Settings switch "Listen to voice notes and recordings" |
| `transcribe_download` | `{}` | `JobStarted` | events `transcribe-download-progress`, `transcribe-download-done` |
| `transcribe_import_model` | `{ dir: string }` | `TranscribeStatus` | folder holding the 4 files |
| `transcribe_remove_model` | `{}` | `null` | |
| `transcribe_run` | `{}` | `JobStarted` | transcribe every voice note not yet done, now; events `transcribe-progress`, `transcribe-done` |
| `transcript_get` | `{ sha256: Sha256Hex }` | `TranscriptView \| null` | for the timeline, under each audio attachment |
| `export_preview` / `export_run` (changed) | as today | as today | `ExportSpec` gains the fields below |

```ts
export interface TranscribeStatus {
  enabled: boolean;
  model_present: boolean;
  model_name: string;            // "Parakeet v3 (25 European languages)"
  download_bytes: number;        // 670,576,784
  attribution: string;           // PARAKEET_V3_INT8.attribution (shown in Settings)
  download: DownloadState | null;
  voice_notes_total: number;     // 0 when no case is open
  voice_notes_transcribed: number;
}
export interface TranscribeDownloadProgress { job: string; done_bytes: number; total_bytes: number }
export interface TranscribeDownloadDone { job: string; ok: boolean; error: ApiError | null }
export interface TranscribeProgress { job: string; done: number; total: number; activity: string }
export interface TranscribeFailure { message_guid: string; sender_name: string; sent_utc: UtcString; reason: string }
export interface TranscribeDone { job: string; transcribed: number; failed: TranscribeFailure[]; error: ApiError | null }
export interface TranscriptSegmentView { start_ms: number; end_ms: number; text: string }
export interface TranscriptView {
  text: string;
  language: string | null;
  segments: TranscriptSegmentView[];
  incomplete: boolean;
  /** Transcript::notice(): shown beside the text, always. */
  notice: string;
}
// ExportSpec gains (Rust: #[serde(default)] on each; the UI always sends them):
//   stamped_copies: boolean;            UI default true  ("Copies of your documents with the page numbers the court uses")
//   chronology_docx: boolean;           UI default true  ("A list of events for Word")
//   chronology_xlsx: boolean;           UI default true  ("A list of events for Excel")
//   chronology_private_notes: boolean;  UI default false ("Include my private notes in the list"; with the warning that the other side will see them)
//   print_tag_names: boolean;           UI default false ("Print tag names next to each message"; ask your lawyer first) (round 2)
// ExportFileKind gains: "DocumentCopy" | "ChronologyDocx" | "ChronologyXlsx"
```

`ExportSpec`/`ExportFileKind` Rust: `stamped_copies` deserialises missing as `true`
(`#[serde(default = "crate::util::default_true")]`), the other three missing as `false`.

### 6.3 Events

| Event | Payload | Emitted by |
|---|---|---|
| `overnight-progress` | `OvernightProgress` | B |
| `overnight-done` | `OvernightDone` | B (then `locked` with `OvernightDone` when `locks_now`) |
| `speed-test-progress` | `SpeedTestProgress` | B |
| `speed-test-done` | `SpeedTestDone` | B |
| `transcribe-download-progress` | `TranscribeDownloadProgress` | A |
| `transcribe-download-done` | `TranscribeDownloadDone` | A |
| `transcribe-progress` | `TranscribeProgress` | A |
| `transcribe-done` | `TranscribeDone` | A |
| `locked` (changed) | `Locked { reason: "Idle" \| "User" \| "OvernightDone" }` | B |

`JobKind` (Rust `core.rs`) gains `Overnight` and `SpeedTest` (B) and `TranscribeDownload`,
`Transcribe` (A). Busy words: "Your overnight review is running. Pause it first, or wait
for it to finish." / "The speed check is still running. It takes about 2 minutes." / "The
speech files are still downloading." / "Voice notes are still being listened to." While an
overnight job runs, `transcribe_run`, `assistant_ask`, `import_start`, `documents_import` and
`export_run` return Busy with the overnight words (one heavy job at a time on her laptop).

---

## 7. Words (C sweeps every existing screen too)

Main-path words follow GUIDED-FLOW section 2 ("case file", "AI helper", "fingerprint",
"reading text from pictures", "page numbers the court uses", "listen to voice notes").
Fixed strings used by more than one builder:

| Where | Text |
|---|---|
| overnight meanwhile | You can leave this running and go to bed. Keep the laptop plugged in with the lid open. |
| overnight lock note | Your case file will lock itself when this finishes. |
| overnight done (her next step) | Read your morning review |
| unfinished card | Your overnight review stopped at step {n} of 6 ({stage label}). |
| failed `safe` line | Your case file is safe. Nothing was changed. |
| transcript notice (short) | `vault_core::TRANSCRIPT_NOTICE` |
| transcript on exhibits | Machine-made transcript: check it against the audio. (A prints this line above every transcript in the PDF, then `Transcript::notice()`.) |
| Ask / review item label | a voice note line in retrieval reads "(voice note transcript)" |

---

## 8. Speed on a CPU-only Windows machine: measured numbers and the typical case

Measured by the `bench` job of `.github/workflows/windows.yml` (`.github/scripts/bench.py`),
run 47062283093 on commit 8f52f58 (the merge of voice-note transcription and document outputs),
2026-12-03: https://github.com/<private repo>/actions/runs/47062283093 (artifact
`bench-results`, `bench.json`).

The machine: GitHub's `windows-latest` runner for this private repo, Windows Server 2025, AMD
EPYC (Zen 4), **2 logical CPUs** (not the 4 the brief expected; private-repo runners have 2),
no GPU. The worker therefore ran with 2 threads; her laptop runs it with 4 (4 cores, 8
threads). The app's own build: `evidence-vault.exe --assistant-worker`, llama.cpp CPU code
with AVX2/FMA, the pinned E4B file; speech: `transcribe_bench.exe`, sherpa-onnx 2.0.3 with the
pinned Parakeet files.

| What | Measured |
|---|---|
| Assistant model load (5.15 GB, first time from disk) | 22.8 s |
| Prompt reading, 3,092 tokens (real system prompt + 1,977 tokens of fictional evidence) | 10.7 tokens/s first run, 9.9 tokens/s second run |
| Writing, 300 tokens | 4.7 tokens/s first run, 4.4 tokens/s second run |
| One question end to end (3,092 in, 300 out) | about 6 minutes (311 s reading + 68 s writing) |
| Speech model load | 4.1 s |
| Voice note: 106.7 s of fictional text-to-speech, 2 threads | 16.1 s: real-time factor 0.15, so 9.0 s per minute of audio |
| Transcript quality on that note | word for word apart from "3.30" for "three thirty" in the first copy |
| Document pages (OCR) | not measured in CI; default 3 s a page until her speed test |

Per-unit defaults the app ships (`case_review::DEFAULT_SPEED`, used until her own speed test),
from the slower of the two runs. The brief's x1.5 was for a runner faster than her laptop; this
runner has half her threads, so it is already the slower machine and the factor is x1.0
(`bench.py` applies x1.5 only on a runner with 4 or more threads):

| Unit | Default |
|---|---|
| `s_per_1k_prompt_tokens` | 100.6 |
| `s_per_generated_token` | 0.228 |
| `s_per_audio_minute` | 9.04 |
| `s_per_document_page` | 3.0 |
| `assistant_load_s` | 22.8 |
| `speech_load_s` | 4.1 |
| `threads` | 2 (the runner's thread count the numbers were measured with; a label only) |

The typical case: 10,000 messages over 18 months, 40 voice notes of 45 s on average (30
minutes), 30 document pages. With the section 2.5 formula (cached instructions, compact lines
grouped by day at about 24 tokens a message, 70% of messages in the AI pass): 84 batches.

| Stage | Minutes on the CI runner's speed |
|---|---|
| 2 Read document pictures (30 pages) | 1.5 |
| 3 Listen to voice notes (30 min of audio) | 4.6 |
| 4 Answer 8 questions | 40 |
| 5 Month by month and Patterns (84 batches, 180 tokens written each) | 347 |
| Assistant load | 0.4 |
| **Work in all (`base`)** | **about 6 h 35 min** |
| **What the before card shows with the defaults (`base` x 1.1 to x 1.5)** | **about 7 to 10 hours** |

What this means, plainly:
- The integration raised the written tokens per batch from 110 to 180 (the FLAG-first month
  prompt writes more; measured 130 to 220 on the fictional end-to-end case), which adds about
  22 minutes: `base` 6 h 10 min -> 6 h 35 min, the card's range 7 to 9½ -> 7 to 10 hours.
- Prompt reading is the whole story: 5½ of the 6½ hours are the model reading messages. Voice
  notes (5 minutes) and document pictures are small.
- At the measured speed, a typical case is one full night (start at 10 PM, done by 5-7 AM).
  The brief's 3-5½ hours needs her laptop to read prompts about twice as fast as this 2-thread
  runner. That is plausible (4 cores against the runner's 1 core with 2 threads) but it is NOT
  measured: her speed test decides, and the before card shows what it measures.
- Before the speed test (models not yet downloaded) the card shows the default range, "about 7
  to 10 hours" for a typical case, labelled a first guess. Its top end is over 9 hours, so the
  typical case gets the two-night wording until her own speed check says otherwise. This is
  OUTSIDE the brief's 3 to 5½ hours, and it is the measured number. Bigger cases also get
  the two-night wording (section 2.5); months run newest first, so the first night always covers
  the most recent months.
- Without the cached instructions (section 2.7) and the compact day-grouped lines (about 30
  tokens a message, 105 batches), the same formula gives about 9½ hours of work on this runner
  instead of 6: both are required, not optional.

Levers, if her speed test shows more than one night for her case (decisions for the owner, not
for the builders):
1. Read only the conversations with the other parent in stage 5 (the code already knows who
   they are); other chats keep the code-only counts.
2. Raise the code filter: leave out messages under 3 words from the AI pass (the counts still
   include them).
3. llama.cpp's Vulkan backend on her Intel UHD graphics for prompt reading (not built today;
   needs its own Windows test).

How much a lever has to save (round 3 arithmetic, same formula and CI speeds): the card's top
end is `base x 1.5`, so one night (9 hours) needs `base` at or under 6 h 00 min. The typical
case is 6 h 35 min, so about 35 minutes must go. One batch costs 2.05 x 100.6 s + 180 x
0.228 s = about 4.1 minutes, so 9 of the 84 batches (about 750 of the 7,000 messages in the AI
pass, roughly 1 in 9) have to leave the AI pass. Lever 1 does that whenever at least 1 in 9 of
her messages are in chats other than with the other parent; lever 2 does it whenever at least
1 in 9 of the messages with words are under 3 words. Both levers also drop text the Patterns
pass would otherwise see (short insults such as two-word name-calling under lever 2; messages
to relatives or friends under lever 1), which is why the choice is the owner's. Until the
owner decides, the two-night plan stands for the typical case at the default speeds.

The job "overnight speed benchmark (CPU only)" re-measures these numbers whenever the Windows
workflow runs on `main`. It has not run since the run above: from 2026-12-03 the workflow's
jobs are refused for account billing, so these are still the only Windows numbers. When a new
run moves them by more than 20%, update this section and `DEFAULT_SPEED` together.

Her own speed check runs for about 2 minutes, while a 15 W laptop chip still runs at its short
boost; over hours it settles lower. Speeds from the speed check are therefore stretched by
`case_review::SUSTAINED_LOAD` (x1.25) before the range is made, so the card never shows a
best case (round 1 hardening).

### 8.1 Measured while building the backend (B, 2026-12-03)

Not her laptop: the builder's Mac (Apple M4 Max, the worker on Metal), the pinned E4B file,
the same requests as `bench.py`. These show that the pieces work, not how long her night is.

| What | Measured |
|---|---|
| Model load (file already in memory) | 0.6 s |
| Prompt reading, 3,092 tokens, without the cache | 2.3 s (1,330 tokens/s), the same with `keep_prefix` on an empty cache |
| Writing, 300 tokens | 3.4 s (88 tokens/s) |
| Same instructions, a new question (`keep_prefix`) | 3,079 of 3,095 prompt tokens taken from the cache; the other 16 read in 31 ms |
| Answers with and without `keep_prefix` (temperature 0) | identical |
| A whole overnight run on the fictional 3-month case (`tests/overnight.rs`, `real_model_reads_one_month`: speed check, 8 questions, 3 months, review) | 31 s; 4 of 8 answers kept a checkable line (11 messages is little to go on), 9 notes, 3 candidates, no line left out |
| The same run on the scripted model (pause, crash, two resumes, a second run that copies every month) | under 1 s |
| `plan_months` for 10,000 messages (what `overnight_plan` does) | under 1 s (test `metrics_for_ten_thousand_messages_are_fast`) |

What the cache is worth on the CI runner's speed (100.6 s per 1,000 prompt tokens): the
Ask instructions (1,150 tokens) are read once instead of 8 times, about 13 minutes saved; the
month instructions (650 tokens) once instead of 84 times, about 1 h 30 min saved. That is
the difference between "about 6 h 10 min" of work and about 7 h 55 min for the typical case
(section 8 table), so the typical case and its "about 7 to 9½ hours" stay as measured above.

From the next push to `main`, `bench.py` also sends a third, short request with the same
instructions and checks that the worker takes them from its cache (`bench.json`
`assistant.cached_request`); the job fails if it does not. Its first CI numbers are not in yet:
this branch was not pushed.

Found by the real-model run and fixed: a worker shared by the speed check and the run said
"ready" once, so the run's own `wait_ready` waited 15 minutes for a second "ready"
(`WorkerHandle` now remembers it); and the progress bar kept the default speeds after the
speed check measured a much faster computer (the rest of the run is now estimated again with
the measured numbers).

---

## 9. Who owns which files

Each builder works on its own branch from `main` at the commit that adds this file, with
`CARGO_TARGET_DIR=<repo>/target-desktop` (shared; cargo's
lock serialises builds). Fictional people only in fixtures, mocks and screenshots (Alex
Example, Jordan Sample, Sam and Riley).

### Builder A: transcripts and exhibits (Rust only)

Owns:
- `apps/desktop/src-tauri/src/transcription.rs` (new): `TranscribeConfig` (stored in
  `AppConfig.transcribe`), the IPC types of section 6.2 (TranscribeStatus ... TranscriptView)
  defined there like `assistant.rs` defines its own, the Core methods and the
  `#[tauri::command]` functions for the seven `transcribe_*`/`transcript_get` commands (in
  this file, not in `commands.rs`).
- `apps/desktop/src-tauri/src/export.rs`: stamped document copies (default on), chronology
  `.docx`/`.xlsx` (private notes off unless asked), the transcript under each audio
  attachment in the PDF with the line "Machine-made transcript: check it against the audio."
  and `Transcript::notice()`, transcripts in the custody JSON (`transcripts: [{attachment_sha256,
  model_id, engine, text, incomplete, content_sha256, notice}]`).
- In `types.rs`, only the `ExportSpec`, `ExportFileKind` and `ExportResult` blocks (the fields
  in 6.2). Nothing else in `types.rs`.
- `crates/export-engine/**`, `crates/case-assistant/src/retrieval.rs` (transcripts as items,
  labelled "(voice note transcript)", within the same budget), `crates/vault-core/src/exhibit.rs`
  and `transcripts.rs` if needed.
- `crates/transcribe/**` except `examples/transcribe_bench.rs` (B).
- `apps/desktop/src-tauri/capabilities/transcription.json` (new; `allow-transcribe-*`,
  `allow-transcript-get`).
- `apps/desktop/src-tauri/Cargo.toml`: adds `transcribe` (A). Tests: `apps/desktop/src-tauri/tests/transcription.rs`,
  `tests/exhibit_outputs.rs`.

### Builder B: overnight backend (Rust)

Owns:
- `crates/case-review/**` (new crate): `PATTERN_CATEGORIES`, `PATTERN_TAGS`, `MONTH_PROMPT`,
  `LABEL_WORDS`, batching, `check_batch`, `metrics`, `estimate`, `DEFAULT_SPEED`,
  `SPEED_PROMPT`, review assembly, the `.docx` "Save a copy" writer (docx-rs).
- `crates/vault-core/src/review.rs` (new), `schema.rs` (schema 5), the `vault.rs` hooks
  (`verify`, `VerifyReport`, upgrade path), vault-core `lib.rs` re-exports,
  `crates/vault-core/src/tests_review.rs`.
- `crates/case-assistant/src/safety.rs` (new; the danger-cue list moved from the desktop's
  `assistant.rs`, which then calls it) and one `pub mod safety;` line in its `lib.rs`.
- `crates/local-llm/**`: the cached-instructions change (section 2.7).
- `apps/desktop/src-tauri/src/`: `types.rs` (everything except A's three blocks),
  `commands.rs`, `overnight.rs`, `power.rs`, `speed.rs`, `review.rs` (the CaseHome path
  rules), `core.rs` (`JobKind`, Busy words, `LockReason::OvernightDone`), `config.rs`
  (`AppConfig.overnight: OvernightConfig { speed: Option<SpeedProfile>, skipped_documents:
  BTreeSet<String> }`), `assets/speed-page.png`, `tests/overnight.rs`.
- `apps/desktop/src-tauri/capabilities/overnight.json` (new).
- `.github/workflows/windows.yml` bench job and `.github/scripts/bench.py` (keep the estimate
  formula there identical to `case_review::estimate`).

### Builder C: all UI (TypeScript, against the mock)

Owns everything under `apps/desktop/ui/**`: `ipc-types.ts`, `api.ts`, `mock/**`, `state/**`,
`components/JobCard.tsx`, new screens `Overnight.tsx`, `MorningReview.tsx`, Patterns
(inside the review, plus a "Patterns" view reachable from it with the metrics bars), the
sidebar path, Case home, the Settings "Listen to voice notes and recordings" opt-in with its download
JobCard and attribution, Make an exhibit's new options, transcripts under audio in the
timeline (with the notice), the plain-word sweep of every existing screen, and
`scripts/screenshots.ts` (new shots: path sidebar, before card, running, paused/continue card,
morning review summary, patterns, metrics, save-a-copy warning, transcripts in timeline, exhibit
options; at 1366x768 and 200%). The mock implements every command and event in section 6 with
fictional data (a 6-hour overnight compressed to about 30 s in the mock, with Pause and a
"stopped" run to continue).

### Shared files: exactly how to edit them so the merge is mechanical

| File | A | B | C |
|---|---|---|---|
| `apps/desktop/src-tauri/src/lib.rs` | adds `pub mod transcription;` after `pub mod util;`, and its 7 commands as `transcription::<name>,` at the END of `generate_handler!` (after `commands::assistant_ask,`) | adds `mod overnight; mod power; mod speed;` BEFORE `pub mod assistant;`, and its 12 new commands as `commands::<name>,` at the START of `generate_handler!` (before `commands::app_state,`) | - |
| `apps/desktop/src-tauri/build.rs` `COMMANDS` | appends its 7 names after `"assistant_ask",` | inserts its 12 names before `"app_state",` | - |
| `capabilities/*.json` | new `transcription.json` | new `overnight.json` | - |
| `core.rs` `JobKind` + Busy `match` | appends `TranscribeDownload, Transcribe` after `Ask` and their arms after `JobKind::Ask => ...` | inserts `Overnight, SpeedTest` before `Import` and their arms before `JobKind::Import => ...` | - |
| `config.rs` `AppConfig` | appends `pub transcribe: crate::transcription::TranscribeConfig,` after `assistant` | inserts `pub overnight: crate::overnight::OvernightConfig,` after `version` | - |
| `types.rs` | only `ExportSpec`, `ExportFileKind`, `ExportResult` | everything else | - |
| `Cargo.toml` (workspace) | - | adds `case-review` to `[workspace.dependencies]` after `case-assistant` | - |
| `apps/desktop/src-tauri/Cargo.toml` | adds `transcribe.workspace = true` | adds `case-review.workspace = true` (and `windows-sys` features `Win32_System_Power`, `Win32_Storage_FileSystem`) | - |
| `Cargo.lock` | regenerated | regenerated | - |
| `docs/CONTRACT.md` | its sections | its sections (vault-core schema 5, case-review) | - |
| `apps/desktop/ui/**` | - | - | everything |

Integration (by whoever merges): merge A, then B, then C into `main`; for `Cargo.lock` take
either side and run `cargo metadata --format-version 1 >/dev/null` to re-resolve; every other
file merges without conflicts if the table above was followed. Then two small joins that need
both sides: (1) `case_assistant` retrieval falls back to `Vault::document_text(id)` for a
document with no text (section 2.2, stage 2); (2) B's stage 3 and A's `transcribe_run` share
one "transcribe this attachment and save it" function (keep A's, call it from B's stage).
Then run the full gate and the Windows CI.

### Done means (each builder, before handing over)

- The gate is green on the builder's branch: `cargo fmt --all --check`; `cargo clippy
  --workspace --all-targets --all-features -- -D warnings`; `cargo test --workspace
  --all-features`; in `apps/desktop/ui`: `npm run build`, `npm run test`, `npm run contrast`.
- A: a test exhibit with a fictional voice note shows the transcript, the notice and the stamped
  copies; the custody JSON lists the transcript; Ask retrieval finds a word spoken only in a
  voice note and labels it "(voice note transcript)".
- B: `tests/overnight.rs` drives a whole run on a fictional case with a fake model (the worker's
  `EVIDENCE_VAULT_WORKER_ANY_MODEL` path, or a scripted `GenerateRequest` responder behind a
  trait) through pause, simulated crash (state left `Running`), resume without redoing units,
  a FLAG with a wrong quote/sender/date (dropped), the lock at the end, and the digest checks
  (tamper a `review_answers` row -> `verify()` reports it). Estimate tests reproduce section 8.
- C: vitest for JobCard phases and `formatRange`, the path rules in the mock, the review
  folding (5 before Show more), Keep/Not relevant/Undo, and screenshots of every new screen.

---

## Contract changes

Builder A (transcripts and exhibits), on branch `worktree-wf_54e0cc69-7fb-2`:

1. **No `JobKind::TranscribeDownload`.** The speech download runs on its own thread like the
   assistant's model download (it survives a lock and does not hold off the auto-lock), with
   its slot in `Core.transcribe: TranscribeState` (one more Core field, initialised in
   `Core::new`). `job_cancel` also stops it (one line). Only `JobKind::Transcribe` was added
   after `Ask`, with its Busy words and its `transcribe-done` failure event. B's stage 1 calls
   `Core::download_speech_model(job, cancel, &progress)`, which shares the same slot (Busy while
   the Settings download runs, and the other way round).
2. **`transcribe` dependency** is a path dependency in `apps/desktop/src-tauri/Cargo.toml`, not
   `transcribe.workspace = true`, so the root `Cargo.toml` stays B's alone. The same file gains
   two dev-dependencies, `lopdf` and `zip` (already in `Cargo.lock`), to read exhibit outputs in
   `tests/exhibit_outputs.rs`.
3. **The shared "transcribe this attachment and save it" function** (integration join 2):
   `Core::voice_notes_pending()`, `Core::load_speech_engine()` (keep it for the whole stage, drop
   it after), then `Core::transcribe_pending(engine, &notes, cancel, on_event, save)` or one note
   at a time with `Core::transcribe_voice_note(engine, note, cancel, save)`. `save` is a
   `SaveTranscript` closure (`FnMut(&mut Vault, &PendingVoiceNote, &Transcript) -> ApiResult<()>`):
   `transcribe_run` passes `save_in_vault`; B's stage 3 passes one that writes the transcript
   and its `review_units` row in one transaction. `VoiceNoteEvent::{Started, Finished { ms } }`
   feed the JobCard and the estimate; `listening_words(i, n)` gives "Listening to voice note 12
   of 41". A damaged or unknown recording is a `TranscribeFailure` (plain words, for "Things to
   check"), not a stop; Stop, a lock and unusable speech files stop the run with an `ApiError`
   (code `Cancelled`, `NoCaseOpen` or `Internal`), every transcript saved before it kept.
   "`transcribe_run` is Busy while the overnight job runs" is B's to add in its Busy rules.
4. **Custody JSON format version 3** (`CUSTODY_FORMAT_VERSION`): `transcripts`,
   `counts.transcripts`, each attachment's `transcript_in_pdf`; each transcript entry also has
   `language`, `duration_ms`, `created_utc` and `exhibit_line` besides the fields in section 9.
   The desktop's `vault` block adds `transcripts_checked` and `transcript_digest_matches`.
5. **case-assistant** (beyond `retrieval.rs`): `EvidenceItem.transcript` and `typed_text()`,
   `Verified.transcript_labels` / `transcript_quotes` (both `#[serde(default)]`) in `verify.rs`,
   and the `VOICE_NOTE_LABEL` / `voice_note_transcripts` re-exports in `lib.rs`.
   `AnswerSource.kind` is unchanged (the excerpt carries the label).
6. **vault-core `transcripts.rs`**: `audio_attachments()` and `Transcript::content_sha256()`.
   **apps/cli** `export.rs` fills `TranscriptInput.transcripts` too (one line).
7. **`tests/flow.rs`** gains the four new `ExportSpec` fields (all `false`) in its literal so it
   still compiles; `util.rs` gains `default_true()` for `ExportSpec.stamped_copies`.

B (overnight backend), 2026-12-03. Each line: what differs from the text above, and why.

1. **Tags (4.1).** `PATTERN_TAGS` has 6 entries, not 4: only "Threats / Harassment",
   "Disparagement / Alienation" and "Contradiction" are in `TAG_PRESETS`; the other six
   category tags are new. Why: counted against `vault_core::TAG_PRESETS`.
2. **Month fingerprint (2.2).** SHA-256 of the month's sorted message GUIDs, transcript ids
   AND the ids of documents dated in that month (documents with text are lines of the batch
   too). Built by `case_review::plan_months` (one place builds batches and fingerprints), not
   by a vault-core `month_fingerprint`. A month is copied from the last finished run only when
   the fingerprint matches AND that run read the same number of batches (unit key
   `month:YYYY-MM:copy`).
3. **Stage 3 checkpoint (2.3).** A voice note's transcript is saved by
   `Vault::save_transcript` (its own transaction and `transcript_digest` audit, as Ask and the
   exhibits read it), then the unit row. A crash between the two leaves no unit row, but the
   note no longer needs a transcript, so nothing is redone. Every other unit is one
   transaction, as written.
4. **Voice minutes (2.5).** Before a note is transcribed its length is not known: the plan
   guesses minutes from the file size and type (Opus/CAF 2 kB/s, AAC/M4A/MP3 12 kB/s, WAV/AIFF
   88 kB/s, FLAC 50 kB/s; at least 3 s a note).
5. **Audit (3).** `set_run_state` also audits `review_failed` (a stage failure is worth a
   line in the log). A saved copy is audited `review_copy_saved` `{run_id, sha256}` via
   `Vault::record_review_copy(run_id, bytes)`.
6. **Lock while running (2.3).** The vault is closed by the lock, so the run state cannot be
   written then: the run stays `Running` in the vault and the app remembers in memory that a
   lock stopped it. Until the app quits it reads as `Paused`, "The case was locked."; after a
   restart it reads as `Stopped` (the crash wording). Continue works the same either way.
7. **Pause wording.** `stop_reason` of a pause she pressed: "You paused it."
   (`desktop::PAUSED_REASON`). Lock and stop wordings are as written (`LOCKED_REASON`,
   `STOPPED_REASON`).
8. **Extra unit keys (3).** Besides `file:<model id>`, `doc:<id>`, `voice:<sha256>`,
   `q:<starter id>`, `month:YYYY-MM:<batch>`: `speed` (the speed check in stage 1),
   `month:YYYY-MM:copy`, `skip:<Stage>` (a stage skipped, with the plain reason in `detail`) and
   `assemble`. A month unit's `detail` holds "N lines left out" when the checks dropped lines.
   A question whose answer kept no checkable line is a `Failed` unit (shown under "Things to
   check"), not an answer row.
9. **Core and assistant (9).** B also owns the field `Core.overnight` (live run, engines,
   lock-stopped runs), `Core::check_not_busy(kind)` (Ask, the speed check and `overnight_start`
   call it first, so she hears about the running job before anything else) and
   `Core::end_job(job)` (the overnight job is forgotten just before `overnight-done`, so
   Continue right after the event is not refused). In `assistant.rs`: `shared_worker`,
   `overnight_assistant`, `download_assistant_now`, and `pub(crate)` on `evidence_needs_safety`,
   `llm_error`, `excerpt`. The run uses the Ask worker (same process, same lock kill).
10. **Engines seam (8, Done means).** `overnight.rs` defines `TextModel`, `SpeechModel` and
    `Engines` (`RealEngines` in the app); `Core::set_overnight_engines` (doc-hidden) lets
    `tests/overnight.rs` run on a scripted model. `lib.rs` re-exports them with the stop
    wordings and `KeepAwake` (one `pub use` line after `pub use crate::export::...`).
11. **Dependencies.** B's `apps/desktop/src-tauri/Cargo.toml` also adds
    `transcribe.workspace = true` (stage 3 and the speed check use it), and the workspace
    `Cargo.toml` gains `transcribe = { path = "crates/transcribe" }` after `case-review`. A adds
    the same desktop line: keep one when merging. `windows-sys` also gets
    `Win32_System_Power` and `Win32_Storage_FileSystem`.
12. **Commands (6.2).** 11 new commands (the "12" in section 9 counted the changed
    `case_overview`). `power_status` and `overnight_status` do not count as activity (they are
    polled), so they never keep the case from auto-locking.
13. **Testkit.** `vault_core::testkit::tamper(&Vault, sql)` runs raw SQL for the digest tests.
14. **Integration (after A is merged).** Add A's `JobKind::Transcribe` and
    `JobKind::TranscribeDownload` to `core.rs` `one_heavy_job` next to `Import` (refused while
    the overnight review runs, and the other way round); this branch cannot name them yet.

C (UI), on branch `worktree-wf_54e0cc69-7fb-4`:

- **C (UI), `formatRange` is named `formatDurationRange`.** What: section 1.4 calls the
  duration formatter `formatRange(low_s, high_s)`; in `ui/src/lib/format.ts` it is
  `formatDurationRange(low_s, high_s)` (and `formatTimeLeft` adds "left"). Why: `formatRange`
  already formats the case's date range there and is used across the timeline. Same rounding
  and words as the contract.
- **C (UI), there are six pattern tags, not four.** What: section 4 says "the four tags not in
  `TAG_PRESETS`". The table's tag column has six tags that are not presets (Monitoring /
  Tracking, Controlling Demands, Insults / Name-calling, Keeping Children Away, Blame-Shifting,
  Affection After Conflict). The UI derives `PATTERN_TAGS` from the table, so it offers all six.
  Why: the table is the source; B's `case_review::PATTERN_TAGS` should list the same six.
- **C (UI), mock options.** What: `createMockBackend({ timeScale, params })` takes the URL
  switches as a string so tests can set them (`?screen=review`, `&overnight=stopped|paused|
  finished|opened|fail`, `&speed=known`, `&power=battery|low`, `&disk=low`, `&safety=on`). Why:
  vitest runs in node with no `location`. No effect on the Rust side.
- **C (UI), locking while the overnight review runs.** What: the sidebar line under "Lock now"
  says locking *pauses* the overnight review and keeps what it finished; other jobs still say
  they stop. Why: section 2.4 makes a manual lock a `Paused` run, not a lost one.
- **C (UI), starter question wording (for B, not changed).** What: starter 7 reads "Draft
  questions to bring to my attorney" (`crates/case-assistant/src/prompt.rs`). The rest of the
  app says "lawyer". Why: plain words; B may change the string, the mock copies whatever B ships.

Integration (merge of A, B and C on `main`, 2026-12-03):

1. **Stage 3 uses A's function.** B's `SpeechModel` trait is now A's
   `transcription::SpeechEngine` (re-exported as `desktop::SpeechModel`); B's `SpeechFail` and
   `RealSpeech` are gone. Stage 3 lists notes with `Core::voice_notes_pending()` and listens and
   saves each with `Core::transcribe_voice_note`, whose save step writes the transcript and then
   the run's unit row (contract change B3). `Engines::download` gains the job id and an
   `Arc<AtomicBool>`; the speech download goes through `Core::download_speech_model` (one slot
   with the Settings download; when she already started it in Settings the run waits for it).
2. **One heavy job.** `JobKind::Transcribe` is refused while the overnight review runs, and the
   other way round; removing the speech files is refused while the review runs.
3. **Ask reads text from pictures.** `case_assistant` retrieval uses `Vault::document_text` for a
   document with no text of its own, labelled "(text read from the picture)"
   (`PICTURE_TEXT_LABEL`).
4. **Speed check without the speech files.** A case with no voice notes never downloads them, so
   the speed check (stage 1 and `speed_test_run`) needs only the AI helper; the listening speed
   then keeps its default.
5. **Found by the end-to-end run on a fictional case with the real E4B model** (examples
   `fictional_case` and `overnight_e2e` in `apps/desktop/src-tauri/examples`):
   - The run's stage is written to `review_runs` as it changes (`touch_run`), so after a crash
     Case home says "stopped at step 4 of 6", not step 1.
   - The month prompt asked for NOTE lines first; the model wrote a NOTE per message, ran out of
     its 200 tokens and never reached a FLAG (0 candidates on a case full of them). FLAG lines now
     come first, NOTEs are capped at 3 and sum up, `max_tokens` is 260, and she is "you" (the
     model wrote "the parent"). Same case: 12 candidates from both parents.
   - A NOTE cut off before its labels is dropped.
   - Notices the messaging app wrote itself (`whatsapp:system`) are neither read nor counted
     (they showed as a person in the counts).
   - Stage 4's note counts saved answers ("3 of 8 answered"), not finished units.
   - The saved copy shows answer headings in bold instead of `**`, and dates in the case time
     zone; the review screen shows an evidence line the AI copied as it is in plain words.
6. **Starter 7** says "lawyer" (C's note); `verify()` accepts both headings.

Round 2 (2026-12-03, review findings on her screen size and her first nights):

1. **Exhibits and tag names.** `ExportSpec.print_tag_names` (Rust `#[serde(default)]`, false;
   UI "Print tag names next to each message", off, with "Ask your lawyer first"). Off: the
   packet's per-message tags and `selected_by_tags` are emptied, the cover says "messages the
   device owner chose", and the list of events gets no tags, so no tag name (a Patterns
   category included) reaches the PDF, CSV, custody JSON or chronology. "Add the messages you
   kept from your morning review" adds to the ticked tags; it never unticks "For my exhibit".
2. **Before card (2.1, 2.5).** A numbered plan comes first ("Tonight", "In the morning"; or
   "Tonight", "Tomorrow morning: press Pause ...", "Tomorrow night: press Continue ..." when the
   top of the range is over 9 hours). Then the title reads "Your plan: about two nights" and the
   duration headline "This takes about two nights on this computer", with the range under it.
   A "Remember: plugged in · lid open · don't shut down or restart (· stay online for the
   download)" line sits beside the start button, inside the sticky button row, so it is never
   below the fold at 1366x768 and 125%. When files must be downloaded and `Disk` is `NotYet`,
   the start button is off, the reason says how much space to free, and "Check again" re-reads
   the plan and the power status. The page scrolls to the top when the run starts.
3. **Disk during the run (2.4).** Before each download the run checks the AI helper files'
   drive for the file's size (less any `.part` already there) plus 500 MB; short of that it
   pauses with `download_disk_low_reason` ("Paused before downloading ...: the drive this app is
   installed on (usually C:) needs about N GB free ...") instead of failing at 3 AM. The
   heartbeat also watches that drive and pauses with `MODELS_DISK_LOW_REASON` under 500 MB.
4. **Lever 1 / lever 2 (section 8)** are still the owner's decision; nothing changed in what
   stage 5 reads.


### Update, Dec 3: benchmark on a 4-thread runner

Run 47138566894 (public build copy, windows-latest with 4 logical CPUs, AMD) measured 18.6 prompt
tokens/s, 6.6 generated tokens/s, speech at 0.125x real time and a 2.6 s model load. Times 1.5
for a 15 W laptop chip, these are now `DEFAULT_SPEED`: 81.5 s per 1,000 prompt tokens, 0.228 s
per generated token, 11.25 s per audio minute, 4.5 s per document page, loads 3.9 s and 3.45 s.
The typical case (10k messages, 84 batches, 40 voice notes, 30 pages) is now about 5 h 35 min
of work, shown as **about 6 to 8½ hours**: one night, under the 9-hour two-night threshold.
Stages: questions 34.5 min, month-by-month and patterns 292.2 min, voice notes 5.7 min.
The earlier 2-thread numbers above overstated her time. Her own speed check still replaces
these defaults on first use.
