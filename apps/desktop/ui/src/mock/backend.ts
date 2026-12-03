/**
 * In-browser mock of the Rust backend. Used automatically when the UI is not inside Tauri.
 * Same commands, same events, same error shapes, fictional data, slow fake jobs.
 *
 * Mock rules worth knowing:
 * - Any passphrase or backup password works except the literal word `wrong`.
 * - "My iPhone" is an encrypted backup (asks for a password); "Old iPhone" is not.
 * - Messages on this Mac reports that Full Disk Access is needed.
 * - URL `?screen=home|import|documents|timeline|ask|exhibit|settings|open|first&look=chambers`
 *   (`&assistant=unavailable|new|ready` sets the records helper; see mock/assistant.ts)
 *   jumps straight to a screen with the sample case unlocked (for screenshots).
 * - URL `&items=20000` makes the sample case that many timeline items.
 * - URL `&backups=blocked` acts as if macOS hides the backups folder (no Full Disk Access).
 * - A chosen path without an extension is a folder of four fictional files.
 * - "My iPhone" also holds WhatsApp (three fictional chats listed with the Messages ones).
 * - A WhatsApp chat export file whose name contains "notes" is not a chat export.
 * - Search follows the vault's rules: whole words, each typed word also matching as the start
 *   of a word, and digits matching inside phone numbers (see `searchMatches`).
 */
import type { Backend, DropEvent, Unlisten } from "../api.ts";
import type {
  ApiError,
  AppState,
  Attachment,
  CaseHome,
  CommandName,
  Commands,
  Document,
  DocumentKind,
  EventName,
  Events,
  ExportSpec,
  ExportedFile,
  ExtractionRecord,
  ImportStage,
  Look,
  Message,
  Note,
  RecentVault,
  RecordingSummary,
  Settings,
  TimelineItem,
  TimelinePage,
  TimelineQuery,
} from "../ipc-types.ts";
import { EXPORT_CHAT, addVoiceNotes, buildSampleCase, rng, threadsFor, whatsappThreads, type SampleCase, type VoiceNote } from "./data.ts";
import { createMockAssistant } from "./assistant.ts";
import { createMockTranscribe } from "./transcribe.ts";
import { createMockOvernight, type OvernightCaseState } from "./overnight.ts";
import { createMockRecordings } from "./recordings.ts";
import { plural } from "../lib/format.ts";

/** A vault the mock holds in memory. */
export interface MockVault {
  path: string;
  case_name: string;
  data: SampleCase;
  notes: Map<string, Note[]>;
  exhibits_made: number;
  records: ExtractionRecord[];
  sorted: TimelineItem[] | null;
  /** Voice notes in the case (audio attachments with what they say, for the mock). */
  voice: VoiceNote[];
  /** Document pictures whose text has not been read yet. */
  unreadDocs: string[];
  ov: OvernightCaseState;
}

const SAMPLE_PATH = "/Users/example/Evidence Vault/Example custody case";
const PRACTICE_PATH = "/Users/example/Evidence Vault/Practice case";

function err(code: ApiError["code"], message: string): ApiError {
  return { code, message };
}

function delay(ms: number): Promise<void> {
  return new Promise((res) => setTimeout(res, ms));
}

function nowIso(): string {
  return new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
}

function emptyCase(): SampleCase {
  return { handles: [], chats: [], messages: [], attachments: [], documents: [], tags: new Map() };
}

function record(kind: ExtractionRecord["source_kind"], path: string, selection: string): ExtractionRecord {
  return {
    id: `rec-${Math.random().toString(16).slice(2, 10)}`,
    tool_name: "iOS Evidence Vault",
    tool_version: "0.2.0",
    extracted_at_utc: nowIso(),
    source_kind: kind,
    source_path: path,
    device: null,
    source_files: [],
    host: "macOS 27.2 arm64",
    selection,
    notes: [],
  };
}

/** Timeline sort key: dated items by time, undated documents last. */
export function itemTime(item: TimelineItem): string | null {
  if ("Recording" in item) return item.Recording.recorded_utc;
  return "Message" in item ? item.Message.sent_utc : item.Document.document_date_utc;
}

/** Stable id of a timeline item (message GUID, document id or recording id). */
export function itemId(item: TimelineItem): string {
  if ("Recording" in item) return item.Recording.id;
  return "Message" in item ? item.Message.guid : item.Document.id;
}

/** Puts recordings into a sorted timeline at their shown time (no time: after everything). */
export function withRecordings(items: TimelineItem[], recs: RecordingSummary[]): TimelineItem[] {
  if (recs.length === 0) return items;
  const all: TimelineItem[] = [...items, ...recs.map((r) => ({ Recording: r }))];
  return all.sort((a, b) => {
    const ta = itemTime(a);
    const tb = itemTime(b);
    if (ta === null && tb === null) return 0;
    if (ta === null) return 1;
    if (tb === null) return -1;
    return ta.localeCompare(tb);
  });
}

/** Every item of a case in timeline order (documents' text trimmed to a 300-char preview). */
export function sortedItems(c: SampleCase): TimelineItem[] {
  const items: TimelineItem[] = [
    ...c.messages.map((m) => ({ Message: m })),
    ...c.documents.map((d) => ({
      Document: { ...d, text: d.text && d.text.length > 300 ? `${d.text.slice(0, 300)}…` : d.text },
    })),
  ];
  return items.sort((a, b) => {
    const ta = itemTime(a);
    const tb = itemTime(b);
    if (ta === null && tb === null) return itemId(a).localeCompare(itemId(b));
    if (ta === null) return 1;
    if (tb === null) return -1;
    return ta.localeCompare(tb);
  });
}

/** Words the way SQLite's unicode61 tokenizer splits them: letters and digits, accents removed, lower case. */
export function searchTokens(text: string): string[] {
  return (
    text
      .normalize("NFD")
      .replace(/\p{M}/gu, "")
      .toLowerCase()
      .match(/[\p{L}\p{N}]+/gu) ?? []
  );
}

/**
 * The vault's search rules, for the mock: every typed word (or "quoted phrase") must match;
 * a typed word matches a word that starts with it ("pick" → "pickup"), a phrase matches those
 * words in a row; `OR` between two terms means either. Digits typed like a phone number
 * ("555-0123") also match inside any of `numbers`.
 */
export function searchMatches(query: string, hay: string, numbers: string[]): boolean {
  const words = searchTokens(hay);
  const trimmed = query.trim();
  if (/^[\d+\-(). ]+\*?$/.test(trimmed)) {
    const digits = trimmed.replace(/\D/g, "");
    if (digits.length >= 3 && numbers.some((n) => n.replace(/\D/g, "").includes(digits))) return true;
  }
  const terms: Array<{ tokens: string[]; prefix: boolean } | "OR"> = [];
  for (const m of trimmed.matchAll(/"([^"]*)"?|(\S+)/g)) {
    if (m[2] === "OR") {
      terms.push("OR");
      continue;
    }
    if (m[2] === "AND") continue;
    const tokens = searchTokens(m[1] ?? m[2] ?? "");
    if (tokens.length) terms.push({ tokens, prefix: m[1] === undefined });
  }
  const one = (t: { tokens: string[]; prefix: boolean }) =>
    words.some((_, i) =>
      t.tokens.every((tok, j) => {
        const w = words[i + j];
        if (w === undefined) return false;
        return t.prefix && j === t.tokens.length - 1 ? w.startsWith(tok) : w === tok;
      }),
    );
  // AND binds every term; "a OR b" is one term that needs either side.
  let ok = true;
  let i = 0;
  let any = false;
  while (i < terms.length) {
    const t = terms[i];
    if (t === "OR" || t === undefined) {
      i += 1;
      continue;
    }
    any = true;
    let hit = one(t);
    while (terms[i + 1] === "OR" && terms[i + 2] && terms[i + 2] !== "OR") {
      hit = hit || one(terms[i + 2] as { tokens: string[]; prefix: boolean });
      i += 2;
    }
    ok = ok && hit;
    i += 1;
  }
  return any && ok;
}

/** Applies a timeline query's filters (not paging) the way the vault does. */
export function filterItems(
  items: TimelineItem[],
  q: TimelineQuery,
  c: Pick<SampleCase, "handles" | "chats" | "tags">,
  /** Title and transcript search for recordings (the vault searches both). */
  recordingMatches?: (id: string, query: string) => { title: boolean; transcript: boolean },
): TimelineItem[] {
  const text = q.text?.trim().toLowerCase() ?? "";
  const names = new Map(c.handles.map((h) => [h.key, `${h.display_name ?? ""} ${h.raw}`.toLowerCase()]));
  return items.filter((item) => {
    const isMsg = "Message" in item;
    const kind = isMsg ? "Message" : "Recording" in item ? "Recording" : "Document";
    if (q.kinds.length > 0 && !q.kinds.includes(kind)) return false;
    if ("Recording" in item) {
      const t = item.Recording.recorded_utc;
      if (q.since && (t === null || t < q.since)) return false;
      if (q.until && (t === null || t > q.until)) return false;
      if (q.tag && !c.tags.get(item.Recording.id)?.has(q.tag)) return false;
      if (q.chat_guids.length > 0 || q.handle_keys.length > 0) return false;
      if (text) {
        const m = recordingMatches?.(item.Recording.id, q.text ?? "");
        if (!m || (!m.title && !m.transcript)) return false;
      }
      return true;
    }
    const t = itemTime(item);
    if (q.since && (t === null || t < q.since)) return false;
    if (q.until && (t === null || t > q.until)) return false;
    if (q.tag && !c.tags.get(itemId(item))?.has(q.tag)) return false;
    if (isMsg) {
      const m = item.Message;
      if (q.chat_guids.length > 0 && !(m.chat_guid && q.chat_guids.includes(m.chat_guid))) return false;
      if (q.handle_keys.length > 0) {
        const chat = c.chats.find((ch) => ch.guid === m.chat_guid);
        const inChat = chat?.participants.some((p) => q.handle_keys.includes(p)) ?? false;
        if (!(m.sender && q.handle_keys.includes(m.sender)) && !inChat) return false;
      }
      if (text) {
        const hay = `${m.text ?? ""} ${m.sender ? (names.get(m.sender) ?? "") : ""}`;
        const chat = c.chats.find((ch) => ch.guid === m.chat_guid);
        const numbers = [m.sender, ...(chat?.participants ?? [])]
          .filter((k): k is string => !!k)
          .map((k) => c.handles.find((h) => h.key === k)?.raw ?? k);
        if (!searchMatches(q.text ?? "", hay, numbers)) return false;
      }
    } else if ("Document" in item) {
      if (q.chat_guids.length > 0 || q.handle_keys.length > 0) return false;
      if (text) {
        const d = item.Document;
        if (!searchMatches(q.text ?? "", `${d.title} ${d.original_name} ${d.text ?? ""}`, [])) return false;
      }
    }
    return true;
  });
}

function encodeCursor(p: number): string {
  return btoa(JSON.stringify({ p }));
}

function decodeCursor(c: string): number | null {
  try {
    const v = JSON.parse(atob(c)) as { p?: unknown };
    return typeof v.p === "number" && Number.isInteger(v.p) && v.p >= 0 ? v.p : null;
  } catch {
    return null;
  }
}

/** One page of filtered items with keyset-style opaque cursors (both directions). */
export function pageItems(filtered: TimelineItem[], q: TimelineQuery): TimelinePage {
  const total = filtered.length;
  const limit = Math.max(1, Math.min(1000, q.limit));
  let p: number;
  if (q.cursor === null) p = q.direction === "Forward" ? 0 : total;
  else {
    const d = decodeCursor(q.cursor);
    if (d === null) throw err("InvalidInput", "The timeline position was not understood. Please reload.");
    p = Math.min(d, total);
  }
  const [start, end] = q.direction === "Forward" ? [p, Math.min(total, p + limit)] : [Math.max(0, p - limit), p];
  return {
    items: filtered.slice(start, end),
    next_cursor: end < total ? encodeCursor(end) : null,
    prev_cursor: start > 0 ? encodeCursor(start) : null,
    total,
  };
}

function kindFromName(name: string): DocumentKind | null {
  const ext = name.toLowerCase().split(".").pop() ?? "";
  if (ext === "pdf") return "Pdf";
  if (ext === "eml" || ext === "mbox") return "Email";
  if (["jpg", "jpeg", "png", "heic", "tif", "tiff", "gif"].includes(ext)) return "Image";
  if (ext === "txt") return "Text";
  if (ext === "md") return "Markdown";
  if (ext === "csv") return "Csv";
  if (ext === "docx") return "Docx";
  return null;
}

/** Creates the mock backend with its sample vaults. */
export function createMockBackend(opts: { timeScale?: number; params?: string } = {}): Backend {
  const params =
    opts.params !== undefined
      ? new URLSearchParams(opts.params)
      : typeof location !== "undefined"
        ? new URLSearchParams(location.search)
        : new URLSearchParams();
  const timeScale = opts.timeScale ?? 1;
  const screen = params.get("screen");
  const lookParam = params.get("look");
  const backupsBlocked = params.get("backups") === "blocked";
  /** `folder=onedrive`: the folder picker returns a OneDrive folder (the cloud-folder warning). */
  const pickOneDrive = params.get("folder") === "onedrive";
  const look: Look = lookParam === "docket" || lookParam === "chambers" || lookParam === "plain" ? lookParam : "sky";

  const listeners = new Map<EventName, Set<(p: unknown) => void>>();
  const emit = <E extends EventName>(event: E, payload: Events[E]) => {
    listeners.get(event)?.forEach((cb) => cb(payload));
  };

  let settings: Settings = {
    auto_lock_minutes: 5,
    discreet_mode: false,
    look,
    default_timezone: "America/Chicago",
    context_messages: 10,
    late_night_start_hour: 23,
    late_night_end_hour: 5,
  };
  let firstRun = screen === null || screen === "first";
  const vaults = new Map<string, MockVault>();
  // `?items=20000` makes a bigger sample case for scroll testing (messages + 140 documents).
  const itemsParam = Number(params.get("items"));
  const sample = Number.isInteger(itemsParam) && itemsParam > 200 && itemsParam <= 100_000 ? buildSampleCase(itemsParam - 140, 140) : buildSampleCase();
  const sampleVoice = addVoiceNotes(sample);
  // Twelve screenshots were brought in before reading text from pictures was on (step 2 of the night).
  const unreadDocs = sample.documents.filter((d) => d.kind === "Image").slice(0, 12);
  for (const d of unreadDocs) {
    d.text = null;
    d.text_method = "None";
  }
  const freshState = (): OvernightCaseState => ({
    runs: [],
    skipDocuments: false,
    transcripts: new Map(),
    docsRead: new Set(),
    decisions: new Map(),
    copiesSaved: 0,
  });
  vaults.set(SAMPLE_PATH, {
    path: SAMPLE_PATH,
    case_name: "Example custody case",
    data: sample,
    notes: new Map(),
    exhibits_made: 0,
    records: [
      {
        ...record({ IosBackup: { encrypted: true } }, "/Users/example/Library/Application Support/MobileSync/Backup/00008110-001A2B3C4D5E801E", "Alex Example, Jordan Sample, Saturday carpool"),
        id: "rec-sample-1",
        extracted_at_utc: "2026-11-01T18:20:00Z",
      },
    ],
    sorted: null,
    voice: sampleVoice,
    unreadDocs: unreadDocs.map((d) => d.id),
    ov: freshState(),
  });
  // Seed one note so the side panel shows the feature.
  const firstAlex = sample.messages.find((m) => m.sender === "+15555550142");
  if (firstAlex) {
    vaults.get(SAMPLE_PATH)?.notes.set(firstAlex.guid, [
      { id: 1, message_guid: firstAlex.guid, body: "First message after the new schedule started.", created_at_utc: "2026-11-02T15:00:00Z" },
    ]);
  }
  vaults.set(PRACTICE_PATH, {
    path: PRACTICE_PATH,
    case_name: "Practice case",
    data: emptyCase(),
    notes: new Map(),
    exhibits_made: 0,
    records: [],
    sorted: null,
    voice: [],
    unreadDocs: [],
    ov: freshState(),
  });
  let recents: RecentVault[] = [
    { path: SAMPLE_PATH, case_name: "Example custody case", last_opened_utc: "2026-11-30T21:04:00Z" },
    { path: PRACTICE_PATH, case_name: "Practice case", last_opened_utc: "2026-10-12T16:40:00Z" },
  ];
  let unlocked: string | null = screen && !["first", "open"].includes(screen) ? SAMPLE_PATH : null;
  const sessions = new Map<string, { label: string; whatsapp?: boolean }>();
  const jobs = new Map<string, { cancelled: boolean }>();
  let lastActivity = Date.now();
  let nextNoteId = 100;

  const vault = (): MockVault => {
    const v = unlocked ? vaults.get(unlocked) : undefined;
    if (!v) throw err("NoCaseOpen", "No case is open. Open or start a case first.");
    return v;
  };
  const items = (v: MockVault): TimelineItem[] => {
    if (!v.sorted) v.sorted = withRecordings(sortedItems(v.data), recordings.summaries(v.path));
    return v.sorted;
  };
  const lock = (reason: "Idle" | "User" | "OvernightDone") => {
    if (!unlocked) return;
    overnight.onLock();
    unlocked = null;
    if (reason !== "User") emit("locked", { reason });
  };
  const timer = setInterval(() => {
    // The idle lock waits while the overnight review runs; it locks itself when it finishes.
    if (overnight.running()) lastActivity = Date.now();
    if (unlocked && settings.auto_lock_minutes > 0 && Date.now() - lastActivity > settings.auto_lock_minutes * 60_000) {
      lock("Idle");
    }
  }, 5000);
  (timer as unknown as { unref?: () => void }).unref?.();

  const touchRecent = (path: string, case_name: string) => {
    recents = [{ path, case_name, last_opened_utc: nowIso() }, ...recents.filter((r) => r.path !== path)];
  };

  const newJob = (): string => {
    const id = `job-${Math.random().toString(16).slice(2, 10)}`;
    jobs.set(id, { cancelled: false });
    return id;
  };

  const exportCounts = (spec: ExportSpec) => {
    const v = vault();
    const s = spec.selection;
    const msgs = v.data.messages;
    const inScope = (m: Message) =>
      (s.chat_guids.length === 0 && s.handle_keys.length === 0) ||
      (m.chat_guid !== null && s.chat_guids.includes(m.chat_guid)) ||
      (m.sender !== null && s.handle_keys.includes(m.sender)) ||
      v.data.chats.some((c) => c.guid === m.chat_guid && c.participants.some((p) => s.handle_keys.includes(p)));
    const inDates = (m: Message) => (!s.since || m.sent_utc >= s.since) && (!s.until || m.sent_utc <= s.until);
    const picked = new Set<number>();
    msgs.forEach((m, i) => {
      if (!inScope(m) || !inDates(m)) return;
      if (s.tags.length > 0 && !s.tags.some((t) => v.data.tags.get(m.guid)?.has(t))) return;
      picked.add(i);
    });
    const withContext = new Set(picked);
    if (s.tags.length > 0 && s.context > 0) {
      for (const i of picked) {
        const chat = msgs[i]?.chat_guid;
        let before = 0;
        for (let j = i - 1; j >= 0 && before < s.context; j -= 1) {
          if (msgs[j]?.chat_guid === chat) {
            withContext.add(j);
            before += 1;
          }
        }
        let after = 0;
        for (let j = i + 1; j < msgs.length && after < s.context; j += 1) {
          if (msgs[j]?.chat_guid === chat) {
            withContext.add(j);
            after += 1;
          }
        }
      }
    }
    const ordered = [...withContext].sort((a, b) => a - b);
    let gaps = 0;
    for (let k = 1; k < ordered.length; k += 1) if ((ordered[k] ?? 0) - (ordered[k - 1] ?? 0) > 1) gaps += 1;
    const chosen = ordered.map((i) => msgs[i]).filter((m): m is Message => !!m);
    const atts = chosen.reduce((n, m) => n + m.attachment_guids.length, 0);
    const missing = v.data.attachments.filter((a) => a.missing && chosen.some((m) => m.guid === a.message_guid)).length;
    return { picked: picked.size, context: withContext.size - picked.size, gaps, chosen, atts, missing };
  };

  const isCancelled = (job: string) => jobs.get(job)?.cancelled ?? false;
  const nameOf = (key: string | null) => sample.handles.find((h) => h.key === key)?.display_name ?? key ?? "Someone";
  const { state: assistantState, ...assistantHandlers } = createMockAssistant({
    mode: params.get("assistant") ?? (["overnight", "review"].includes(screen ?? "") ? "ready" : null),
    emit,
    newJob,
    isCancelled,
    messages: () => (unlocked ? (vaults.get(unlocked)?.data.messages ?? []) : []),
    name: nameOf,
    // Read at call time: `recordings` is made below.
    recordingSources: () => (unlocked ? recordings.askSources() : []),
  });
  const openVault = (): MockVault | null => (unlocked ? (vaults.get(unlocked) ?? null) : null);
  const overnight = createMockOvernight({
    params,
    emit,
    newJob,
    isCancelled,
    cancel: (job) => {
      const j = jobs.get(job);
      if (j) j.cancelled = true;
    },
    vault: () => vault(),
    openVault,
    settings: () => settings,
    name: nameOf,
    assistant: assistantState,
    speech: { present: () => speechState.present(), install: () => speechState.install() },
    lock: (reason) => lock(reason),
    timeScale,
    // Read at call time: `recordings` is made just below.
    recordings: {
      counts: () => (openVault() ? recordings.overnight() : {}),
      review: () => (openVault() ? recordings.review() : null),
    },
  });
  const { state: speechState, ...transcribeHandlers } = createMockTranscribe({
    params,
    emit,
    newJob,
    isCancelled,
    voice: () => openVault()?.voice ?? [],
    transcripts: () => openVault()?.ov.transcripts ?? null,
    busy: () => overnight.busy(),
    timeScale,
    recordings: () => (openVault() ? recordings.counts() : { recordings: 0, recordings_listened: 0 }),
  });
  const recordings = createMockRecordings({
    params,
    emit,
    newJob,
    isCancelled,
    vault: () => vault(),
    sessionHasMemos: (session) => {
      const s = sessions.get(session);
      return s ? !!s.whatsapp : null;
    },
    speechPresent: () => speechState.present(),
    tz: () => settings.default_timezone,
    busy: () => overnight.busy(),
    timeScale,
  });
  /** Heavy jobs wait while the overnight review runs. */
  const notBusy = () => {
    const words = overnight.busy();
    if (words) throw err("Busy", words);
  };
  // Starting states for screenshots (`&overnight=finished` etc.; the review screen needs one).
  {
    const which = params.get("overnight") ?? (screen === "review" ? "finished" : null);
    const v = vaults.get(SAMPLE_PATH);
    if (v && unlocked === SAMPLE_PATH) overnight.preset(v, which);
  }

  const handlers: { [K in CommandName]: (args: Commands[K]["args"]) => Promise<Commands[K]["result"]> } = {
    ...assistantHandlers,
    ...transcribeHandlers,
    ...overnight.handlers,
    ...recordings.handlers,
    async window_minimize() {
      return null;
    },
    async app_close_anyway() {
      return null;
    },
    async assistant_ask(args) {
      notBusy();
      return assistantHandlers.assistant_ask(args);
    },
    async app_state(): Promise<AppState> {
      await delay(40);
      const v = unlocked ? vaults.get(unlocked) : undefined;
      return {
        first_run: firstRun,
        recent_vaults: recents,
        settings,
        unlocked: v ? { path: v.path, case_name: v.case_name } : null,
      };
    },
    async acknowledge_disclaimer() {
      firstRun = false;
      return null;
    },
    async settings_get() {
      return settings;
    },
    async settings_set({ settings: s }) {
      const hour = (h: number) => Number.isInteger(h) && h >= 0 && h <= 23;
      if (s.auto_lock_minutes < 0 || s.context_messages < 0 || s.context_messages > 200 || !hour(s.late_night_start_hour) || !hour(s.late_night_end_hour)) {
        throw err("InvalidInput", "One of the settings is out of range.");
      }
      settings = { ...s };
      return settings;
    },
    async activity() {
      lastActivity = Date.now();
      return null;
    },
    async vault_create({ dir, case_name, passphrase }) {
      await delay(900);
      const name = case_name.trim();
      if (!name) throw err("InvalidInput", "Give the case a name.");
      if (passphrase.length < 8) throw err("InvalidInput", "The passphrase needs at least 8 characters.");
      const path = `${dir.replace(/\/$/, "")}/${name}`;
      if (vaults.has(path)) throw err("AlreadyExists", "A case with that name is already in this folder. Choose another name or folder.");
      vaults.set(path, {
        path,
        case_name: name,
        data: emptyCase(),
        notes: new Map(),
        exhibits_made: 0,
        records: [],
        sorted: null,
        voice: [],
        unreadDocs: [],
        ov: freshState(),
      });
      unlocked = path;
      lastActivity = Date.now();
      touchRecent(path, name);
      return { path, case_name: name };
    },
    async vault_open({ dir, passphrase }) {
      await delay(700);
      const v = vaults.get(dir);
      if (!v) throw err("NotFound", "There is no case in that folder. Choose the folder that holds vault.json.");
      if (passphrase === "wrong" || passphrase.length === 0) {
        throw err("WrongPassphrase", "That passphrase doesn't open this case. Check for caps lock and try again.");
      }
      unlocked = v.path;
      lastActivity = Date.now();
      touchRecent(v.path, v.case_name);
      return { path: v.path, case_name: v.case_name };
    },
    async vault_lock() {
      lock("User");
      return null;
    },
    async case_overview(): Promise<CaseHome> {
      await delay(80);
      const v = vault();
      const d = v.data;
      const dated = items(v).map(itemTime).filter((t): t is string => t !== null);
      const kinds = new Map<string, { kind: DocumentKind; count: number }>();
      for (const doc of d.documents) {
        const k = JSON.stringify(doc.kind);
        const e = kinds.get(k) ?? { kind: doc.kind, count: 0 };
        e.count += 1;
        kinds.set(k, e);
      }
      const tagCounts = new Map<string, number>();
      for (const set of d.tags.values()) for (const t of set) tagCounts.set(t, (tagCounts.get(t) ?? 0) + 1);
      const { path: basePath, overnight: run, next_step: next } = overnight.casePath(v);
      const rc = recordings.counts();
      // Step 1 is done with messages OR recordings (RECORDINGS.md 1.1).
      const path = {
        ...basePath,
        steps: basePath.steps.map((s) =>
          s.id !== "Messages" || rc.recordings === 0
            ? s
            : {
                ...s,
                state: "Done" as const,
                detail: [d.messages.length > 0 ? plural(d.messages.length, "message") : null, plural(rc.recordings, "recording")].filter(Boolean).join(", "),
              },
        ),
        next: basePath.next === "Messages" && rc.recordings > 0 ? (basePath.steps.find((s) => s.id === "Documents")?.state === "Todo" ? "Documents" : "Overnight") : basePath.next,
      };
      return {
        path,
        overnight: run,
        overview: {
          case_name: v.case_name,
          message_count: d.messages.length,
          chat_count: d.chats.length,
          handle_count: d.handles.length,
          attachment_count: d.attachments.length,
          document_count: d.documents.length,
          documents_by_kind: [...kinds.values()],
          first_utc: dated[0] ?? null,
          last_utc: dated[dated.length - 1] ?? null,
          records: v.records,
          tags: [...tagCounts].map(([tag, count]) => ({ tag, count })).sort((a, b) => b.count - a.count),
          ...rc,
        },
        exhibits_made: v.exhibits_made,
        next_step: next,
      };
    },
    async sources_discover() {
      await delay(500);
      const steps = [
            "Open System Settings, then Privacy & Security, then Full Disk Access.",
            "Turn on Evidence Vault in the list (use + to add it if it isn't there).",
            "Quit and reopen Evidence Vault, then come back to this step.",
          ];
      if (backupsBlocked) {
        return {
          backup_root: "/Users/example/Library/Application Support/MobileSync/Backup",
          backups: [],
          backups_need_full_disk_access: true,
          backup_help_steps: steps,
          mac_messages: { path: "/Users/example/Library/Messages/chat.db", state: "NeedsFullDiskAccess", help_steps: steps },
        };
      }
      return {
        backup_root: "/Users/example/Library/Application Support/MobileSync/Backup",
        backups_need_full_disk_access: false,
        backup_help_steps: [],
        backups: [
          {
            path: "/Users/example/Library/Application Support/MobileSync/Backup/00008110-001A2B3C4D5E801E",
            device: {
              device_name: "My iPhone",
              product_type: "iPhone16,2",
              ios_version: "18.1",
              build_version: "22B83",
              serial_number: null,
              udid: "00008110-001A2B3C4D5E801E",
              phone_number: "+15555550100",
              last_backup_utc: "2026-11-29T02:14:00Z",
            },
            encrypted: true,
            last_backup_utc: "2026-11-29T02:14:00Z",
            problem: null,
          },
          {
            path: "/Users/example/Library/Application Support/MobileSync/Backup/00008030-000E5D2A3C10802E",
            device: {
              device_name: "Old iPhone",
              product_type: "iPhone12,1",
              ios_version: "17.6.1",
              build_version: "21G93",
              serial_number: null,
              udid: "00008030-000E5D2A3C10802E",
              phone_number: null,
              last_backup_utc: "2025-08-14T19:40:00Z",
            },
            encrypted: false,
            last_backup_utc: "2025-08-14T19:40:00Z",
            problem: null,
          },
        ],
        mac_messages: {
          path: "/Users/example/Library/Messages/chat.db",
          state: "NeedsFullDiskAccess",
          help_steps: [
            "Open System Settings, then Privacy & Security, then Full Disk Access.",
            "Turn on Evidence Vault in the list (use + to add it if it isn't there).",
            "Quit and reopen Evidence Vault, then come back to this step.",
          ],
        },
      };
    },
    async source_open({ spec, password }) {
      await delay(900);
      if (spec === "MacMessages") {
        throw err("NeedsFullDiskAccess", "This Mac hasn't given Evidence Vault permission to read Messages yet.");
      }
      const path = "Backup" in spec ? spec.Backup.path : spec.MessagesDb.path;
      const encrypted = path.includes("001A2B3C4D5E801E");
      if (encrypted && password === null) {
        throw err("PasswordRequired", "This backup is protected with a backup password.");
      }
      if (encrypted && password === "wrong") {
        throw err("WrongPassword", "That backup password didn't work. It's the password you chose when you turned on encrypted backups in Finder, not your phone's passcode.");
      }
      const session = `src-${Math.random().toString(16).slice(2, 10)}`;
      const label = encrypted ? "My iPhone, backed up Nov 28, 2026" : path.endsWith(".db") ? "Chosen messages file" : "Old iPhone, backed up Aug 14, 2025";
      sessions.set(session, { label, whatsapp: encrypted });
      return {
        session,
        label,
        kind: "Backup" in spec ? { IosBackup: { encrypted } } : "RawMessagesDb",
        device: null,
        has_messages: true,
        whatsapp: encrypted ? ["WhatsApp"] : [],
        voice_memos: encrypted ? 3 : 0,
      };
    },
    async source_threads({ session }) {
      await delay(600);
      const s = sessions.get(session);
      if (!s) throw err("NotFound", "That source was closed. Please choose it again.");
      const threads = s.whatsapp ? [...threadsFor(sample), ...whatsappThreads()] : threadsFor(sample);
      return threads.sort((a, b) => b.message_count - a.message_count);
    },
    async chat_export_preview({ path }) {
      const v = vault();
      await delay(400);
      const file_name = path.split(/[\\/]/).pop() ?? path;
      if (/notes/i.test(file_name)) {
        throw err("InvalidInput", "This file could not be read as a WhatsApp chat export (no WhatsApp messages were found in this file). Choose the .zip or .txt file WhatsApp made with Export chat.");
      }
      return {
        path,
        file_name,
        warning: "WhatsApp chat export file (text written by WhatsApp; it can be edited after export, so it is weaker than a phone backup)",
        preview: {
          layout: "Iphone",
          date_order: "MonthFirst",
          date_order_note: "Dates were read month first (1/2/25 is January 2): a date like 1/13/25 in the file can only be read that way.",
          names: [
            { name: "Alex Example", message_count: 412 },
            { name: "Sam Parent", message_count: 389 },
          ],
          message_count: 806,
          first_local: "2025-01-03T09:15:03",
          last_local: "2026-11-28T20:41:10",
          chat_name: "Alex Example",
          media_files: 37,
          date_order_guessed: false,
          date_example: null,
          unrecognized_lines: 0,
        },
        time_zone: "America/Chicago",
        // The same chat with Alex already came in from the iPhone backup.
        same_chat_from_backup: v.data.chats.some((c) => c.guid === "whatsapp:15555550142@s.whatsapp.net") ? "Alex Example" : null,
      };
    },
    async chat_export_import({ path, owner_name }) {
      const v = vault();
      notBusy();
      const job = newJob();
      void (async () => {
        const stages: Array<[ImportStage, number]> = [["Opening", 1], ["ReadingMessages", 806], ["Saving", 806], ["Checking", 1]];
        for (const [stage, total] of stages) {
          for (let k = 1; k <= 6; k += 1) {
            if (jobs.get(job)?.cancelled) {
              emit("import-done", { job, summary: null, error: err("Cancelled", "Stopped. Nothing from this run was saved.") });
              return;
            }
            await delay(stage === "ReadingMessages" || stage === "Saving" ? 240 : 100);
            emit("import-progress", { job, stage, done: Math.round((total * k) / 6), total, message: null });
          }
        }
        const incoming = buildSampleCase(806, 0, [EXPORT_CHAT.guid], 20261203);
        const have = new Set(v.data.messages.map((m) => m.guid));
        const fresh = incoming.messages
          .filter((m) => !have.has(m.guid))
          .map((m) => (owner_name ? m : { ...m, is_from_me: false }));
        v.data.messages = [...v.data.messages, ...fresh].sort((a, b) => a.sent_utc.localeCompare(b.sent_utc));
        const hk = new Set(v.data.handles.map((h) => h.key));
        const newHandles = incoming.handles.filter((h) => !hk.has(h.key));
        v.data.handles.push(...newHandles);
        const newChats = incoming.chats.filter((c) => !v.data.chats.some((x) => x.guid === c.guid));
        v.data.chats.push(...newChats);
        v.sorted = null;
        const rec = record("WhatsAppChatExport", path, `the whole chat in this WhatsApp chat export; ${owner_name ? `she said she is "${owner_name}"` : "she said she is none of the names in it"}`);
        rec.notes.push("WhatsApp chat export file (text written by WhatsApp; it can be edited after export, so it is weaker than a phone backup)");
        v.records.push(rec);
        emit("import-done", {
          job,
          error: null,
          summary: {
            record_id: rec.id,
            record_added: true,
            handles_added: newHandles.length,
            chats_added: newChats.length,
            messages_added: fresh.length,
            messages_already_present: incoming.messages.length - fresh.length,
            messages_changed: 0,
            attachments_added: 37,
            attachments_already_present: 0,
            blobs_stored: 37,
            attachments_missing: 0,
            hash_mismatches: 0,
            notes: [],
          },
        });
      })();
      return { job };
    },
    async source_close({ session }) {
      sessions.delete(session);
      return null;
    },
    async import_start({ session, selection }) {
      const v = vault();
      notBusy();
      if (!sessions.has(session)) throw err("NotFound", "That source was closed. Please choose it again.");
      const memoKeys = selection.recordings ?? [];
      if (selection.chat_guids.length === 0 && selection.handle_keys.length === 0 && memoKeys.length === 0) {
        throw err("InvalidInput", "Choose at least one conversation or recording.");
      }
      const job = newJob();
      const onlyMemos = selection.chat_guids.length === 0 && selection.handle_keys.length === 0;
      let recSummary: import("../ipc-types.ts").RecordingImportSummary | null = null;
      const stages: Array<[ImportStage, number]> = onlyMemos
        ? [
            ["Opening", 3],
            ["Saving", 3],
            ["Checking", 3],
          ]
        : [
            ["Opening", 3],
            ["ReadingContacts", 4],
            ["ReadingMessages", 2400],
            ["CopyingAttachments", 84],
            ["Saving", 2400],
            ["Checking", 120],
          ];
      void (async () => {
        await delay(200);
        for (const [stage, total] of stages) {
          if (stage === "Saving" && memoKeys.length > 0) {
            recSummary = await recordings.importMemos(job, memoKeys, (p) => emit("import-progress", p));
          }
          const steps = 8;
          for (let s = 1; s <= steps; s += 1) {
            if (jobs.get(job)?.cancelled) {
              emit("import-done", { job, summary: null, error: err("Cancelled", "Stopped. Nothing from this run was saved.") });
              return;
            }
            await delay(stage === "ReadingMessages" || stage === "Saving" ? 260 : 110);
            const done = Math.round((total * s) / steps);
            emit("import-progress", { job, stage, done, total, message: null });
          }
        }
        const incoming = onlyMemos ? emptyCase() : buildSampleCase(2860, 0, selection.chat_guids.length ? selection.chat_guids : null);
        const have = new Set(v.data.messages.map((m) => m.guid));
        const fresh = incoming.messages.filter(
          (m) => !have.has(m.guid) && (!selection.since || m.sent_utc >= selection.since) && (!selection.until || m.sent_utc <= selection.until),
        );
        const freshGuids = new Set(fresh.map((m) => m.guid));
        const atts: Attachment[] = incoming.attachments.filter((a) => freshGuids.has(a.message_guid));
        v.data.messages = [...v.data.messages, ...fresh].sort((a, b) => a.sent_utc.localeCompare(b.sent_utc));
        v.data.attachments.push(...atts);
        const hk = new Set(v.data.handles.map((h) => h.key));
        const newHandles = incoming.handles.filter((h) => !hk.has(h.key));
        v.data.handles.push(...newHandles);
        const ck = new Set(v.data.chats.map((c) => c.guid));
        const newChats = incoming.chats.filter((c) => !ck.has(c.guid));
        v.data.chats.push(...newChats);
        v.sorted = null;
        const label = sessions.get(session)?.label ?? "backup";
        const rec = record(
          { IosBackup: { encrypted: true } },
          label,
          [selection.chat_guids.length ? `${selection.chat_guids.length} conversations` : null, memoKeys.length ? `${memoKeys.length} Voice Memos recordings` : null].filter(Boolean).join(" and "),
        );
        v.records.push(rec);
        const missing = atts.filter((a) => a.missing).length;
        emit("import-done", {
          job,
          error: null,
          recordings: recSummary,
          summary: {
            record_id: rec.id,
            record_added: true,
            handles_added: newHandles.length,
            chats_added: newChats.length,
            messages_added: fresh.length,
            messages_already_present: incoming.messages.length - fresh.length,
            messages_changed: 0,
            attachments_added: atts.length - missing,
            attachments_already_present: 0,
            blobs_stored: atts.length - missing,
            attachments_missing: missing,
            hash_mismatches: 0,
            notes: [],
          },
        });
      })();
      return { job };
    },
    async documents_import({ paths: chosen }) {
      const v = vault();
      if (chosen.length === 0) throw err("InvalidInput", "Choose at least one file.");
      notBusy();
      // Folders (no extension) are walked, like the real import does.
      const paths = chosen.flatMap((p) =>
        /\.[A-Za-z0-9]+$/.test(p) ? [p] : ["Letter from school.pdf", "Pickup times.eml", "Screenshot 1.png", "Receipt.pdf"].map((n) => `${p}/${n}`),
      );
      const job = newJob();
      void (async () => {
        const r = rng(paths.length * 7919);
        const docs: Document[] = [];
        const skipped: { path: string; reason: string }[] = [];
        for (let i = 0; i < paths.length; i += 1) {
          if (jobs.get(job)?.cancelled) {
            emit("docs-done", { job, summary: null, documents: [], skipped: [], error: err("Cancelled", "Stopped. Files already read were not saved.") });
            return;
          }
          const path = paths[i] ?? "";
          const name = path.split(/[\\/]/).pop() ?? path;
          const kind = kindFromName(name);
          emit("docs-progress", {
            job,
            done: i,
            total: paths.length,
            current: name,
            message: kind === "Image" ? "Reading text from the picture" : "Reading the file",
          });
          await delay(kind === "Image" ? 900 : 450);
          if (!kind) {
            skipped.push({ path, reason: "This kind of file can't be read yet. It was not added." });
            continue;
          }
          const undated = /scan|note/i.test(name);
          const t = Date.UTC(2025, Math.floor(r() * 20), 1 + Math.floor(r() * 27), 15, 0, 0);
          const doc: Document = {
            id: `doc-${Math.random().toString(16).slice(2, 14)}`,
            sha256: Array.from({ length: 64 }, () => Math.floor(r() * 16).toString(16)).join(""),
            size_bytes: 30_000 + Math.floor(r() * 900_000),
            original_name: name,
            original_path: path,
            kind,
            mime_type: null,
            title: name.replace(/\.[^.]+$/, ""),
            text: kind === "Image" ? "Text read from the screenshot (example)." : "Example text from the file.",
            text_method: kind === "Image" ? { Ocr: { engine: "Apple Vision" } } : "Embedded",
            document_date_utc: undated ? null : new Date(t).toISOString().replace(/\.\d{3}Z$/, "Z"),
            date_source: undated ? null : kind === "Email" ? "EmailHeader" : kind === "Image" ? "Exif" : kind === "Pdf" ? "PdfMetadata" : "FileModified",
            detected_dates: [],
            email: null,
            page_count: kind === "Pdf" ? 3 : null,
            local_path: null,
            notes: undated ? ["No date was found in this file."] : [],
          };
          docs.push(doc);
        }
        emit("docs-progress", { job, done: paths.length, total: paths.length, current: null, message: null });
        const have = new Set(v.data.documents.map((d) => d.sha256));
        const fresh = docs.filter((d) => !have.has(d.sha256));
        v.data.documents.push(...fresh);
        v.sorted = null;
        const rec = record("ImportedFiles", paths[0] ?? "", `${paths.length} files`);
        v.records.push(rec);
        emit("docs-done", {
          job,
          error: null,
          summary: {
            record_id: rec.id,
            documents_added: fresh.length,
            documents_already_present: docs.length - fresh.length,
            document_ids: docs.map((d) => d.id),
            notes: skipped.map((s) => `${s.path}: ${s.reason}`),
          },
          documents: docs,
          skipped,
        });
      })();
      return { job };
    },
    async job_cancel({ job }) {
      const j = jobs.get(job);
      if (j) j.cancelled = true;
      return null;
    },
    async timeline({ query }) {
      await delay(60);
      const v = vault();
      const page = pageItems(filterItems(items(v), query, v.data, recordings.matches), query);
      const text = query.text?.trim();
      const transcript_matches = text
        ? recordings.summaries().filter((r) => recordings.matches(r.id, text).transcript).map((r) => r.id)
        : [];
      return { ...page, transcript_matches };
    },
    async message_context({ guid, mode }) {
      await delay(120);
      const v = vault();
      const msgs = v.data.messages;
      const i = msgs.findIndex((m) => m.guid === guid);
      const anchor = msgs[i];
      if (!anchor) throw err("NotFound", "That message is not in this case.");
      const same = msgs.filter((m) => m.chat_guid === anchor.chat_guid);
      let out: Message[];
      if ("Around" in mode) {
        const k = same.findIndex((m) => m.guid === guid);
        out = same.slice(Math.max(0, k - mode.Around.n), k + mode.Around.n + 1);
      } else {
        const fmt = new Intl.DateTimeFormat("en-CA", { timeZone: mode.Day.tz, year: "numeric", month: "2-digit", day: "2-digit" });
        const day = fmt.format(new Date(anchor.sent_utc));
        out = same.filter((m) => fmt.format(new Date(m.sent_utc)) === day);
      }
      const ids = new Set(out.map((m) => m.guid));
      return {
        anchor_guid: guid,
        chat: v.data.chats.find((c) => c.guid === anchor.chat_guid) ?? null,
        messages: out,
        attachments: v.data.attachments.filter((a) => ids.has(a.message_guid)),
      };
    },
    async document_get({ id }) {
      await delay(60);
      const d = vault().data.documents.find((x) => x.id === id);
      if (!d) throw err("NotFound", "That document is not in this case.");
      return d;
    },
    async people() {
      const v = vault();
      return { handles: v.data.handles, chats: v.data.chats };
    },
    async tags_list() {
      const v = vault();
      const counts = new Map<string, number>();
      for (const set of v.data.tags.values()) for (const t of set) counts.set(t, (counts.get(t) ?? 0) + 1);
      const presets = [
        "Custody / Parenting Time",
        "Missed Exchange",
        "Disparagement / Alienation",
        "Financial / Assets",
        "Threats / Harassment",
        "Medical / School",
        "Contradiction",
        "Agreement / Promise",
      ];
      const all = new Set([...presets, ...counts.keys()]);
      return [...all].map((tag) => ({ tag, count: counts.get(tag) ?? 0, preset: presets.includes(tag) }));
    },
    async tags_for({ guid }) {
      return [...(vault().data.tags.get(guid) ?? [])].sort();
    },
    async tag_add({ guid, tag }) {
      const t = tag.trim();
      if (!t) throw err("InvalidInput", "A tag needs a name.");
      if (t.length > 200) throw err("InvalidInput", "That tag is too long (200 characters at most).");
      const v = vault();
      const set = v.data.tags.get(guid) ?? new Set<string>();
      const added = !set.has(t);
      set.add(t);
      v.data.tags.set(guid, set);
      return added;
    },
    async tag_remove({ guid, tag }) {
      const set = vault().data.tags.get(guid);
      return set ? set.delete(tag) : false;
    },
    async note_add({ guid, body }) {
      const b = body.trim();
      if (!b) throw err("InvalidInput", "The note is empty.");
      const v = vault();
      const note: Note = { id: nextNoteId++, message_guid: guid, body: b, created_at_utc: nowIso() };
      v.notes.set(guid, [...(v.notes.get(guid) ?? []), note]);
      return note;
    },
    async notes_for({ guid }) {
      return vault().notes.get(guid) ?? [];
    },
    async document_set_date({ id, date }) {
      const v = vault();
      const d = v.data.documents.find((x) => x.id === id);
      if (!d) throw err("NotFound", "That document is not in this case.");
      if (Number.isNaN(Date.parse(date))) throw err("InvalidInput", "That date was not understood.");
      d.document_date_utc = date;
      d.date_source = "UserSet";
      v.sorted = null;
      return d;
    },
    async export_preview({ spec }) {
      await delay(300);
      const c = exportCounts(spec);
      const warnings: string[] = [];
      if (c.missing > 0) warnings.push(`${c.missing} pictures were listed in these messages but were missing from the backup. The PDF says so where each one belongs.`);
      const recs = recordings.summaries().filter((r) => (spec.recording_ids ?? []).includes(r.id));
      if (c.picked === 0 && spec.document_ids.length === 0 && recs.length === 0) warnings.push("Nothing matches these choices yet.");
      const unnamed = recs.filter((r) => r.state === "NeedsNames").length;
      if (unnamed > 0) warnings.push(`${unnamed === 1 ? "1 recording has" : `${unnamed} recordings have`} voices that are not named yet. ${unnamed === 1 ? "Its" : "Their"} transcript shows them as Voice 1, Voice 2.`);
      const unchecked = recs.filter((r) => r.needs_time_check).length;
      if (unchecked > 0)
        warnings.push(
          `${unchecked === 1 ? "1 recording has" : `${unchecked} recordings have`} a recorded time you have not checked. The exhibit prints "Not checked" next to ${unchecked === 1 ? "it" : "each one"}. You can check it on the recording's page.`,
        );
      return {
        recordings: recs.length,
        recording_audio_bytes: spec.include_recording_audio === false ? 0 : recs.reduce((a, r) => a + r.size_bytes, 0),
        selected_messages: c.picked,
        context_messages: c.context,
        gaps: c.gaps,
        documents: spec.document_ids.length,
        attachments: c.atts,
        first_utc: [c.chosen[0]?.sent_utc, ...recs.map((r) => r.recorded_utc)].filter((x): x is string => !!x).sort()[0] ?? null,
        last_utc: [c.chosen[c.chosen.length - 1]?.sent_utc, ...recs.map((r) => r.recorded_utc)].filter((x): x is string => !!x).sort().pop() ?? null,
        bates_prefix: `EX-${spec.exhibit_label}-`,
        warnings,
      };
    },
    async export_run({ spec }) {
      const v = vault();
      if (!spec.out_dir) throw err("InvalidInput", "Choose a folder for the exhibit.");
      notBusy();
      const c = exportCounts(spec);
      const job = newJob();
      void (async () => {
        const stages = ["Gathering", "Rendering", "Writing", "Hashing"] as const;
        const recs = recordings.summaries().filter((r) => (spec.recording_ids ?? []).includes(r.id));
      const pages = Math.max(2, Math.ceil((c.chosen.length + c.context) / 9) + spec.document_ids.length + 1 + recs.length * 3);
        for (const stage of stages) {
          for (let s = 1; s <= 6; s += 1) {
            if (jobs.get(job)?.cancelled) {
              emit("export-done", { job, result: null, error: err("Cancelled", "Stopped. No files were written.") });
              return;
            }
            await delay(stage === "Rendering" ? 320 : 140);
            emit("export-progress", { job, stage, done: s, total: 6, message: stage === "Rendering" ? `Page ${Math.round((pages * s) / 6)} of ${pages}` : null });
          }
        }
        const r = rng(pages);
        const hex = () => Array.from({ length: 64 }, () => Math.floor(r() * 16).toString(16)).join("");
        const pad = (n: number) => String(n).padStart(4, "0");
        const dir = `${spec.out_dir}/Exhibit ${spec.exhibit_label}`;
        const pdfSha = hex();
        v.exhibits_made += 1;
        const docFiles: ExportedFile[] = spec.document_ids.flatMap((id, i) => {
          const d = v.data.documents.find((x) => x.id === id);
          return d ? [{ path: `${dir}/documents/D-${i + 1} ${d.original_name}`, kind: "Document" as const, sha256: d.sha256, size_bytes: d.size_bytes }] : [];
        });
        // Stamped copies (with the court's page numbers) and the list of events, when chosen.
        const copies = spec.stamped_copies
          ? spec.document_ids.flatMap((id, i) => {
              const d = v.data.documents.find((x) => x.id === id);
              return d ? [{ path: `${dir}/stamped copies/D-${i + 1} ${d.title}.pdf`, kind: "DocumentCopy" as const, sha256: hex(), size_bytes: d.size_bytes + 12_000 }] : [];
            })
          : [];
        const chronology = [
          ...(spec.chronology_docx ? [{ path: `${dir}/List of events.docx`, kind: "ChronologyDocx" as const, sha256: hex(), size_bytes: 28_000 + c.chosen.length * 90 }] : []),
          ...(spec.chronology_xlsx ? [{ path: `${dir}/List of events.xlsx`, kind: "ChronologyXlsx" as const, sha256: hex(), size_bytes: 16_000 + c.chosen.length * 60 }] : []),
        ];
        const audio =
          spec.include_recording_audio === false
            ? []
            : recs.map((r, i) => ({
                path: spec.print_recording_titles
                  ? `${dir}/recordings/R-${i + 1} ${r.file_name}`
                  : `${dir}/recordings/R-${i + 1}${/\.[A-Za-z0-9]+$/.exec(r.file_name)?.[0] ?? ""}`,
                kind: "RecordingAudio" as const,
                sha256: r.sha256,
                size_bytes: r.size_bytes,
              }));
        docFiles.push(...copies, ...chronology, ...audio);
        emit("export-done", {
          job,
          error: null,
          result: {
            out_dir: dir,
            files: [
              { path: `${dir}/Exhibit ${spec.exhibit_label}.pdf`, kind: "Pdf", sha256: pdfSha, size_bytes: 180_000 + pages * 41_000 },
              { path: `${dir}/chain-of-custody.json`, kind: "CustodyJson", sha256: hex(), size_bytes: 14_200 },
              { path: `${dir}/messages.csv`, kind: "Csv", sha256: hex(), size_bytes: 9_000 + c.chosen.length * 180 },
              ...docFiles,
              { path: `${dir}/SHA256SUMS`, kind: "Checksums", sha256: hex(), size_bytes: 80 * (4 + docFiles.length) },
            ],
            bates_first: `EX-${spec.exhibit_label}-${pad(spec.bates_start)}`,
            bates_last: `EX-${spec.exhibit_label}-${pad(spec.bates_start + pages - 1)}`,
            page_count: pages,
            pdf_sha256: pdfSha,
          },
        });
      })();
      return { job };
    },
    async vault_verify() {
      await delay(1600);
      const v = vault();
      const blobs = v.data.attachments.filter((a) => !a.missing).length + v.data.documents.length;
      return {
        ok: true,
        documents_checked: v.data.documents.length,
        documents_altered: [],
        documents_without_bytes: [],
        blobs_checked: blobs,
        blobs_ok: blobs,
        blobs_bad: [],
        blobs_missing: [],
        audit_entries: 42 + v.records.length * 3,
        audit_chain_ok: true,
        audit_first_bad_seq: null,
        messages_checked: v.data.messages.length,
        messages_altered: [],
        attachments_without_bytes: [],
        raw_digest_matches: true,
      };
    },
    async case_wipe({ dir, passphrase }) {
      await delay(1200);
      const v = vaults.get(dir);
      if (!v) throw err("NotFound", "There is no case in that folder.");
      if (passphrase === "wrong" || passphrase.length === 0) {
        throw err("WrongPassphrase", "That passphrase doesn't match this case. Nothing was deleted.");
      }
      vaults.delete(dir);
      recents = recents.filter((r) => r.path !== dir);
      if (unlocked === dir) unlocked = null;
      return { path: dir, files_removed: 3 + v.data.attachments.length + v.data.documents.length, bytes_removed: 48_000_000 };
    },
    async reveal_in_folder() {
      return null;
    },
  };

  return {
    isMock: true,
    async invoke(cmd, args) {
      const h = handlers[cmd] as (a: typeof args) => Promise<Commands[typeof cmd]["result"]>;
      return h(args);
    },
    async listen(event, cb) {
      const set = listeners.get(event) ?? new Set();
      set.add(cb as (p: unknown) => void);
      listeners.set(event, set);
      return () => set.delete(cb as (p: unknown) => void);
    },
    async pickFolder(title, defaultPath) {
      await delay(150);
      if (/open|unlock/i.test(title)) return SAMPLE_PATH;
      if (pickOneDrive && !defaultPath) return "C:\\Users\\example\\OneDrive\\Documents";
      return defaultPath ? `${defaultPath}\\Evidence Vault exhibits` : "/Users/example/Documents/Evidence";
    },
    async pickFiles(_title, filter) {
      await delay(150);
      if (filter?.extensions.includes("m4a")) {
        return [
          "/Users/example/Downloads/School gate 2025-04-14 08.05.12.m4a",
          "/Users/example/Downloads/Recording_20250419_171500.wav",
          "/Users/example/Downloads/Voicemail from Alex.mp3",
          "/Users/example/Desktop/Soccer pickup.m4a",
        ];
      }
      return [
        "/Users/example/Downloads/Parenting plan (signed).pdf",
        "/Users/example/Downloads/Re pickup on Friday.eml",
        "/Users/example/Desktop/Screenshot 2026-09-14 at 6.12 PM.png",
        "/Users/example/Desktop/scan-receipt.jpg",
        "/Users/example/Downloads/Archive.zip",
      ];
    },
    async pickFile(title) {
      await delay(150);
      return /whatsapp/i.test(title) ? "/Users/example/Downloads/WhatsApp Chat - Alex Example.zip" : "/Users/example/Downloads/file.txt";
    },
    async onFileDrop(_cb: (e: DropEvent) => void): Promise<Unlisten> {
      return () => undefined;
    },
    async setWindowTitle(title) {
      document.title = title;
    },
  };
}
