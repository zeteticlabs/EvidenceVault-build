/**
 * Mock of the overnight case review, the morning review and Patterns (docs/OVERNIGHT.md
 * sections 1.2, 2, 4, 5, 6). A six-hour night on her laptop is compressed to about 30 seconds;
 * the time-left and estimate figures stay at her laptop's scale (the contract's formula with
 * `DEFAULT_SPEED`, or the speed check's numbers once it has run).
 *
 * URL switches (with `?screen=`):
 * - `&overnight=stopped`  a run the computer stopped during step 3 (Case home shows Continue)
 * - `&overnight=paused`   a run paused during step 5, with a partial review to read
 * - `&overnight=finished` a finished run whose review is ready (default for `?screen=review`)
 * - `&overnight=opened`   the same, already read once (Make an exhibit is next)
 * - `&overnight=fail`     the next run fails in step 4 (out of memory)
 * - `&speed=known`        the speed check has run on this computer
 * - `&power=battery|low`  on battery (64%), or low (14%: a run pauses itself)
 * - `&disk=low`           only 3 GB free
 * - `&safety=on`          the review found danger cues (the safety block shows first)
 */
import type {
  AnswerSource,
  ApiError,
  CandidateState,
  CaseHome,
  CasePath,
  Commands,
  DurationRange,
  Events,
  ExtractionRecord,
  Message,
  ModelFileNeed,
  MorningReview,
  OvernightCounts,
  OvernightNeed,
  OvernightPlan,
  OvernightProgress,
  OvernightRunInfo,
  OvernightStage,
  OvernightStageId,
  PathStep,
  PatternCandidate,
  PatternCategoryId,
  PatternMetrics,
  PatternMetricsQuery,
  PersonMonth,
  PersonRef,
  PowerStatus,
  ReviewAnswer,
  ReviewCheck,
  ReviewMonth,
  RunState,
  Settings,
  SpeedProfile,
} from "../ipc-types.ts";
import { OWN_KEEP_TAG, PATTERN_CATEGORIES, zeroCounts } from "../lib/patterns.ts";
import { monthLabel } from "../lib/format.ts";
import type { SampleCase, VoiceNote } from "./data.ts";
import { SPEECH_MODEL, TRANSCRIPT_NOTICE } from "./transcribe.ts";

type Emit = <E extends keyof Events>(event: E, payload: Events[E]) => void;

/** What the overnight mock needs from a case the mock holds. */
export interface OvernightVault {
  path: string;
  case_name: string;
  data: SampleCase;
  exhibits_made: number;
  records: ExtractionRecord[];
  voice: VoiceNote[];
  /** Document pictures whose text has not been read (no text in the stored row). */
  unreadDocs: string[];
  ov: OvernightCaseState;
}

/** One overnight run (`review_runs` + its `review_units`). */
interface MockRun {
  id: string;
  state: RunState;
  stop_reason: string | null;
  started_utc: string;
  updated_utc: string;
  finished_utc: string | null;
  opened_utc: string | null;
  stage: OvernightStageId;
  /** unit key → stage it belongs to. */
  units: Map<string, OvernightStageId>;
  /** Voice notes that could not be listened to (Things to check). */
  failedVoice: string[];
  review: MorningReview | null;
  failNext: boolean;
}

/** Overnight bookkeeping kept in each mock case. */
export interface OvernightCaseState {
  runs: MockRun[];
  skipDocuments: boolean;
  /** Saved transcripts by attachment fingerprint. */
  transcripts: Map<string, VoiceNote>;
  /** Document pictures whose text was read (`document_texts`). */
  docsRead: Set<string>;
  decisions: Map<string, { state: CandidateState; decided_utc: string; addedTag: boolean }>;
  copiesSaved: number;
}

/** `case_review::DEFAULT_SPEED` (docs/OVERNIGHT.md section 8). */
export const DEFAULT_SPEED: SpeedProfile = {
  source: "Defaults",
  measured_utc: null,
  s_per_1k_prompt_tokens: 81.5,
  s_per_generated_token: 0.228,
  s_per_audio_minute: 11.25,
  s_per_document_page: 4.5,
  assistant_load_s: 3.9,
  speech_load_s: 3.45,
  threads: 4,
};

/** What the mock's speed check "measures" on a laptop like hers (fictional). */
const MEASURED_SPEED: Omit<SpeedProfile, "measured_utc"> = {
  source: "SpeedTest",
  s_per_1k_prompt_tokens: 61.5,
  s_per_generated_token: 0.171,
  s_per_audio_minute: 6.2,
  s_per_document_page: 2.4,
  assistant_load_s: 16.9,
  speech_load_s: 3.1,
  threads: 4,
};

const ASSISTANT_FILE = { id: "gemma4-e4b", name: "Standard (Gemma 4 E4B)", bytes: 5_154_941_280 };

export const STAGE_LABELS: Record<OvernightStageId, string> = {
  Prepare: "Get the AI helper files ready",
  Documents: "Read text from document pictures",
  VoiceNotes: "Listen to voice notes and recordings",
  Questions: "Answer 8 questions about your case",
  Months: "Read your messages month by month",
  Assemble: "Put together your morning review",
};
const STAGE_ORDER: OvernightStageId[] = ["Prepare", "Documents", "VoiceNotes", "Questions", "Months", "Assemble"];

export const OVERNIGHT_BUSY = "Your overnight review is running. Pause it first, or wait for it to finish.";
const LOCK_NOTE = "Your case file will lock itself when this finishes.";
const STOPPED_REASON = "The app or the computer stopped before it finished.";
const AI_NOTICE =
  "Written by the AI helper on this computer and checked line by line against your records. It can still be wrong. It is not legal advice.";
const SAFETY_BLOCK = [
  "If you or your children are in danger right now, call 911.",
  "National Domestic Violence Hotline: 1-800-799-7233, or text START to 88788 (24 hours).",
  "Childhelp National Child Abuse Hotline: 1-800-422-4453.",
  "If you are thinking about hurting yourself, call or text 988.",
  "A local domestic violence advocate can help with a safety plan and with protective orders.",
].join("\n");

const STARTER_LIST: ReadonlyArray<{ id: string; text: string }> = [
  { id: "late_exchanges", text: "Make a timeline of missed or late exchanges" },
  { id: "school_medical", text: "What does the record show about who handled school and medical?" },
  { id: "schedule_changes", text: "List every schedule change and who asked for it" },
  { id: "communication", text: "How do we communicate? Tone, reply times, who starts threads" },
  { id: "other_side", text: "What might the other side point to in my records?" },
  { id: "gaps_3_months", text: "What is missing or unclear in the last 3 months?" },
  { id: "attorney_questions", text: "Draft questions to bring to my lawyer" },
  { id: "children_wellbeing", text: "Show anything about the children's health, safety or wellbeing" },
];

function apiErr(code: ApiError["code"], message: string): ApiError {
  return { code, message };
}

function nowIso(): string {
  return new Date().toISOString().replace(/\.\d{3}Z$/, "Z");
}

function n(x: number): string {
  return x.toLocaleString("en-US");
}

function plural(x: number, one: string, many = `${one}s`): string {
  return `${n(x)} ${x === 1 ? one : many}`;
}

/** "YYYY-MM" of an instant in `tz`. */
export function monthOf(utc: string, tz: string): string {
  const p = new Intl.DateTimeFormat("en-CA", { timeZone: tz, year: "numeric", month: "2-digit" }).formatToParts(new Date(utc));
  const y = p.find((x) => x.type === "year")?.value ?? "0000";
  const m = p.find((x) => x.type === "month")?.value ?? "01";
  return `${y}-${m}`;
}

function hourOf(utc: string, tz: string): number {
  return Number(new Intl.DateTimeFormat("en-US", { timeZone: tz, hour: "numeric", hourCycle: "h23" }).format(new Date(utc))) % 24;
}

/** Every month from `first` to `last` ("YYYY-MM"), gaps included. */
function monthsBetween(first: string, last: string): string[] {
  const out: string[] = [];
  let [y, m] = first.split("-").map(Number) as [number, number];
  const [ly, lm] = last.split("-").map(Number) as [number, number];
  while (y < ly || (y === ly && m <= lm)) {
    out.push(`${y}-${String(m).padStart(2, "0")}`);
    m += 1;
    if (m > 12) {
      m = 1;
      y += 1;
    }
  }
  return out;
}

/** Rounds a range outward: to 15 minutes, or 5 minutes under an hour (section 2.5). */
export function roundRange(low: number, high: number): DurationRange {
  const stepLow = low < 3600 ? 300 : 900;
  const stepHigh = high < 3600 ? 300 : 900;
  return { low_s: Math.floor(low / stepLow) * stepLow, high_s: Math.ceil(high / stepHigh) * stepHigh };
}

/** `case_review::estimate` (section 2.5): the work in seconds, before the range. */
export function estimateBase(c: OvernightCounts, s: SpeedProfile): number {
  const k = s.s_per_1k_prompt_tokens;
  const g = s.s_per_generated_token;
  const documents = c.document_pages_to_read * s.s_per_document_page;
  // RECORDINGS.md 5.2: recordings are listened to in the same stage, and their voices told apart.
  const recMin = c.recording_minutes ?? 0;
  const voice =
    c.voice_notes_to_transcribe > 0 || recMin > 0
      ? s.speech_load_s + (c.voice_minutes + recMin) * s.s_per_audio_minute + (c.separate_minutes ?? 0) * (s.s_per_separate_minute ?? 9)
      : 0;
  const questions = c.questions > 0 ? 1.15 * k + c.questions * (2.05 * k + 350 * g) : 0;
  const months = c.batches > 0 ? 0.65 * k + c.batches * (2.05 * k + 110 * g) : 0;
  const load = c.questions > 0 || c.batches > 0 ? s.assistant_load_s : 0;
  return documents + voice + questions + months + load;
}

/** The before card's range: base x 1.1 to x 1.5, rounded outward. */
export function estimateRange(c: OvernightCounts, s: SpeedProfile): DurationRange {
  const base = estimateBase(c, s);
  return roundRange(base * 1.1, base * 1.5);
}

/** Messages with words (tapbacks, stickers and empty messages are left out of the AI pass). */
function hasWords(m: Message): boolean {
  return !!m.text && /[\p{L}\p{N}]/u.test(m.text) && !m.unsent;
}

/** Batches per month, built like the real code: compact lines grouped by day, about 2,000 tokens each. */
function monthBatches(data: SampleCase, voice: VoiceNote[], tz: string): Map<string, number> {
  const tokens = new Map<string, number>();
  const days = new Map<string, Set<string>>();
  const byGuid = new Map(voice.map((v) => [v.message_guid, v]));
  for (const m of data.messages) {
    const v = byGuid.get(m.guid);
    const text = v ? `${v.transcript} (voice note transcript)` : hasWords(m) ? (m.text ?? "") : null;
    if (text === null) continue;
    const month = monthOf(m.sent_utc, tz);
    tokens.set(month, (tokens.get(month) ?? 0) + Math.ceil((text.length + 14) / 3) + 4);
    const d = days.get(month) ?? new Set<string>();
    d.add(m.sent_utc.slice(0, 10));
    days.set(month, d);
  }
  const out = new Map<string, number>();
  for (const [month, t] of tokens) out.set(month, Math.max(1, Math.ceil((t + (days.get(month)?.size ?? 0) * 5) / 2000)));
  return out;
}

const NOTE_FOR: Record<string, string> = {
  "Can you do pickup Friday at 5:30 instead of 6?": "Alex asked to move a Friday pickup to 5:30.",
  "I'm running about 20 minutes late, sorry.": "Alex said they would be about 20 minutes late to an exchange.",
  "Please make sure the inhaler goes in the backpack.": "Alex asked about the inhaler for school.",
  "I won't be able to make the exchange this weekend.": "Alex said they could not make a weekend exchange.",
  "We agreed on alternating holidays. I'd like Thanksgiving this year.": "Alex asked to have the children for Thanksgiving.",
  "Can we talk about the school fees? I sent half yesterday.": "Alex raised the school fees and said they had sent half.",
  "Pickup is at the library today, not the school.": "Alex moved a pickup to the library on the day.",
  "The dentist moved the appointment to Tuesday at 4.": "Alex passed on a change to a dentist appointment.",
  "Stop changing the schedule at the last minute.": "Alex wrote sharply about last-minute schedule changes.",
  "That's the third missed exchange this month. Please confirm Sunday.": "You noted a third missed exchange and asked Alex to confirm Sunday.",
  "Waited until 6:30, nobody came. Heading home.": "You waited at an exchange until 6:30 and nobody came.",
  "The plan says we alternate. You had Thanksgiving last year.": "You wrote that the plan alternates holidays.",
  "I can't do Wednesday. Can we swap for Thursday?": "Alex asked to swap Wednesday for Thursday.",
  "I need the passports back by the 15th.": "Alex asked for the passports back by the 15th.",
};

/** Which sample texts the mock's month pass flags, with the exact words it quotes. */
const FLAGS: Array<{ text: string; category: PatternCategoryId; quote: string }> = [
  { text: "Stop changing the schedule at the last minute.", category: "Controlling", quote: "Stop changing the schedule at the last minute" },
  { text: "Please answer your phone when I call about the kids.", category: "Monitoring", quote: "Please answer your phone when I call about the kids" },
  { text: "I won't be able to make the exchange this weekend.", category: "ChildrenKeptAway", quote: "I won't be able to make the exchange this weekend" },
  { text: "The kids said they want to stay with me this week.", category: "ThroughTheChildren", quote: "The kids said they want to stay with me this week" },
  { text: "We agreed on alternating holidays. I'd like Thanksgiving this year.", category: "DenyingTheRecord", quote: "I'd like Thanksgiving this year" },
  { text: "That's the third missed exchange this month. Please confirm Sunday.", category: "BlameShifting", quote: "That's the third missed exchange this month" },
  { text: "Please reply in writing so we both have it.", category: "Controlling", quote: "Please reply in writing so we both have it" },
];

/** The answers the mock "writes" for each starter: lines with labels, and the sample texts they cite. */
const ANSWERS: Record<string, { lines: string[]; cites: string[] }> = {
  late_exchanges: {
    lines: [
      "**Missed or late exchanges**",
      "- Alex wrote that they could not make the exchange that weekend [S1].",
      "- You wrote \"Waited until 6:30, nobody came. Heading home.\" [S2]",
      "- Alex wrote that they were running about 20 minutes late [S3].",
      "- You asked Alex to confirm Sunday after a missed exchange [S4].",
    ],
    cites: [
      "I won't be able to make the exchange this weekend.",
      "Waited until 6:30, nobody came. Heading home.",
      "I'm running about 20 minutes late, sorry.",
      "That's the third missed exchange this month. Please confirm Sunday.",
    ],
  },
  school_medical: {
    lines: [
      "- Alex asked that the inhaler go in the backpack [S1], and you said it was in the front pocket [S2].",
      "- Alex passed on a dentist appointment change [S3], and you said you would take the children [S4].",
      "- You told Alex the report card is in the school portal [S5].",
    ],
    cites: [
      "Please make sure the inhaler goes in the backpack.",
      "Yes, the inhaler is in the front pocket.",
      "The dentist moved the appointment to Tuesday at 4.",
      "Tuesday at 4 is fine, I'll take them.",
      "The report card is in the school portal under documents.",
    ],
  },
  schedule_changes: {
    lines: [
      "- Alex asked to move Friday pickup to 5:30 [S1].",
      "- Alex asked to swap Wednesday for Thursday [S2], and you agreed [S3].",
      "- Alex moved a pickup to the library on the day [S4].",
      "- Alex wrote \"Stop changing the schedule at the last minute.\" [S5]",
    ],
    cites: [
      "Can you do pickup Friday at 5:30 instead of 6?",
      "I can't do Wednesday. Can we swap for Thursday?",
      "Thursday works. Same time?",
      "Pickup is at the library today, not the school.",
      "Stop changing the schedule at the last minute.",
    ],
  },
  communication: {
    lines: [
      "- You asked to keep messages about the children only [S1].",
      "- You asked Alex to reply in writing so you both have it [S2].",
      "- Alex asked you to answer the phone when they call about the children [S3].",
    ],
    cites: [
      "Can we keep these messages about the kids only?",
      "Please reply in writing so we both have it.",
      "Please answer your phone when I call about the kids.",
    ],
  },
  other_side: {
    lines: [
      "- Alex wrote that the children said they want to stay with Alex this week [S1].",
      "- Alex wrote that they paid for the field trip and asked for your half [S2]; you wrote that you sent it [S3].",
    ],
    cites: [
      "The kids said they want to stay with me this week.",
      "I paid for the field trip. Can you send your half?",
      "I've sent my half of the field trip money.",
    ],
  },
  gaps_3_months: {
    lines: [
      "- Alex asked for Thanksgiving [S1] and you wrote that the plan alternates holidays [S2]; no agreement follows in these messages.",
      "- Alex asked for the passports back by the 15th [S3]; you said you would bring them on the 14th [S4].",
    ],
    cites: [
      "We agreed on alternating holidays. I'd like Thanksgiving this year.",
      "The plan says we alternate. You had Thanksgiving last year.",
      "I need the passports back by the 15th.",
      "I'll bring the passports to the exchange on the 14th.",
    ],
  },
  attorney_questions: {
    lines: [
      "- How should I show the missed exchanges, like this one [S1]?",
      "- What should I do when the pickup place changes on the day [S2]?",
      "- How do we settle the holidays when we disagree about them [S3]?",
    ],
    cites: [
      "Waited until 6:30, nobody came. Heading home.",
      "Pickup is at the library today, not the school.",
      "We agreed on alternating holidays. I'd like Thanksgiving this year.",
    ],
  },
  children_wellbeing: {
    lines: ["- Alex reminded you about the inhaler [S1].", "- A parent in the carpool wrote that the kids did great today [S2]."],
    cites: ["Please make sure the inhaler goes in the backpack.", "The kids did great today."],
  },
};

/** Builds the overnight, review and Patterns handlers. */
export function createMockOvernight(ctx: {
  params: URLSearchParams;
  emit: Emit;
  newJob: () => string;
  isCancelled: (job: string) => boolean;
  cancel: (job: string) => void;
  /** The open case (throws NoCaseOpen). */
  vault: () => OvernightVault;
  /** The open case, or null. */
  openVault: () => OvernightVault | null;
  settings: () => Settings;
  name: (key: string | null) => string;
  assistant: {
    available: () => boolean;
    unavailableReason: () => string | null;
    noticeAcknowledged: () => boolean;
    installed: () => boolean;
    install: () => void;
    model: () => { id: string; name: string; download_bytes: number } | undefined;
  };
  speech: { present: () => boolean; install: () => void };
  /** Locks the case and emits `locked`. */
  lock: (reason: "OvernightDone") => void;
  timeScale: number;
  /** Recorded conversations (RECORDINGS.md 5.2): tonight's counts and the review section. */
  recordings?: {
    counts: () => Pick<OvernightCounts, "recordings" | "recordings_to_listen" | "recording_minutes" | "separate_minutes" | "recordings_relisten_named">;
    review: () => MorningReview["recordings"];
  };
}) {
  const { params, emit } = ctx;
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms * ctx.timeScale));
  let speed: SpeedProfile | null =
    params.get("speed") === "known" ? { ...MEASURED_SPEED, measured_utc: "2026-12-01T03:12:00Z" } : null;
  let live: { job: string; vaultPath: string; run: MockRun; progress: OvernightProgress | null } | null = null;
  let speedJob: string | null = null;
  const tz = () => ctx.settings().default_timezone;
  const power = (): PowerStatus => {
    const p = params.get("power");
    return {
      on_ac_power: p === "battery" || p === "low" ? false : true,
      battery_percent: p === "low" ? 14 : p === "battery" ? 64 : 100,
      free_disk_bytes: params.get("disk") === "low" ? 3_100_000_000 : 48_600_000_000,
      keep_awake_supported: true,
      models_free_disk_bytes: params.get("disk") === "low" ? 3_100_000_000 : 48_600_000_000,
      available_memory_bytes: params.get("memory") === "low" ? 4_200_000_000 : 9_800_000_000,
      restart_pending: params.get("restart") === "pending",
      modern_standby: true,
    };
  };

  // ---- what the case holds

  const caseMonths = (v: OvernightVault): string[] => {
    const set = new Set(v.data.messages.map((m) => monthOf(m.sent_utc, tz())));
    return [...set].sort();
  };
  const batchesFor = (v: OvernightVault) => monthBatches(v.data, v.voice, tz());
  const unfinishedRun = (v: OvernightVault): MockRun | null =>
    [...v.ov.runs].reverse().find((r) => r.state === "Running" || r.state === "Paused" || r.state === "Stopped" || r.state === "Failed") ?? null;
  const lastFinished = (v: OvernightVault): MockRun | null => [...v.ov.runs].reverse().find((r) => r.state === "Finished") ?? null;
  const isLive = (r: MockRun) => live !== null && live.run === r;

  const runInfo = (r: MockRun): OvernightRunInfo => {
    const state: RunState = r.state === "Running" && !isLive(r) ? "Stopped" : r.state;
    return {
      run_id: r.id,
      state,
      stop_reason: r.state === "Running" && !isLive(r) ? STOPPED_REASON : r.stop_reason,
      started_utc: r.started_utc,
      updated_utc: r.updated_utc,
      finished_utc: r.finished_utc,
      stage: r.stage,
      stage_number: STAGE_ORDER.indexOf(r.stage) + 1,
      stage_label: STAGE_LABELS[r.stage],
    };
  };

  /** Every unit the run has to do, in order, and the stage each belongs to. */
  const unitsFor = (v: OvernightVault, run: MockRun | null): Array<{ key: string; stage: OvernightStageId }> => {
    const out: Array<{ key: string; stage: OvernightStageId }> = [];
    const ai = ctx.assistant.available();
    const done = (key: string) => run?.units.has(key) ?? false;
    if (ai && !ctx.assistant.installed()) out.push({ key: `file:${ASSISTANT_FILE.id}`, stage: "Prepare" });
    if (!ctx.speech.present() && v.voice.length > 0) out.push({ key: `file:${SPEECH_MODEL.id}`, stage: "Prepare" });
    if (!speed && ai) out.push({ key: "speed", stage: "Prepare" });
    for (const id of v.unreadDocs) if (!v.ov.docsRead.has(id) || done(`doc:${id}`)) out.push({ key: `doc:${id}`, stage: "Documents" });
    for (const note of v.voice) if (!v.ov.transcripts.has(note.sha256) || done(`voice:${note.sha256}`)) out.push({ key: `voice:${note.sha256}`, stage: "VoiceNotes" });
    if (ai) {
      for (const s of STARTER_LIST) out.push({ key: `q:${s.id}`, stage: "Questions" });
      const batches = batchesFor(v);
      for (const month of [...batches.keys()].sort().reverse()) {
        for (let b = 1; b <= (batches.get(month) ?? 1); b += 1) out.push({ key: `month:${month}:${b}`, stage: "Months" });
      }
    }
    out.push({ key: "assemble", stage: "Assemble" });
    return out;
  };

  const countsFrom = (v: OvernightVault, units: Array<{ key: string; stage: OvernightStageId }>): OvernightCounts => {
    const todoVoice = v.voice.filter((x) => units.some((u) => u.key === `voice:${x.sha256}`));
    const months = new Set(units.filter((u) => u.stage === "Months").map((u) => u.key.split(":")[1]));
    return {
      messages: v.data.messages.length,
      months: months.size,
      batches: units.filter((u) => u.stage === "Months").length,
      voice_notes: v.voice.length,
      voice_notes_to_transcribe: todoVoice.length,
      voice_minutes: Math.ceil(todoVoice.reduce((a, x) => a + x.duration_ms, 0) / 60_000),
      documents_to_read: units.filter((u) => u.stage === "Documents").length,
      document_pages_to_read: units.filter((u) => u.stage === "Documents").length,
      questions: units.filter((u) => u.stage === "Questions").length,
      ...(ctx.recordings?.counts() ?? {}),
    };
  };

  /** Seconds a unit takes on her laptop (feeds the time left and the bar). */
  const unitSeconds = (key: string, v: OvernightVault, s: SpeedProfile): number => {
    const k = s.s_per_1k_prompt_tokens;
    const g = s.s_per_generated_token;
    if (key === `file:${ASSISTANT_FILE.id}`) return ASSISTANT_FILE.bytes / 12e6;
    if (key === `file:${SPEECH_MODEL.id}`) return SPEECH_MODEL.bytes / 12e6;
    if (key === "speed") return 120;
    if (key.startsWith("doc:")) return s.s_per_document_page;
    if (key.startsWith("voice:")) {
      const note = v.voice.find((x) => key === `voice:${x.sha256}`);
      return (note ? note.duration_ms / 60_000 : 0.75) * s.s_per_audio_minute + s.speech_load_s / Math.max(1, v.voice.length);
    }
    if (key.startsWith("q:")) return 2.05 * k + 350 * g + (1.15 * k + s.assistant_load_s) / 8;
    if (key.startsWith("month:")) return 2.05 * k + 110 * g;
    return 1;
  };

  const stageViews = (
    v: OvernightVault,
    units: Array<{ key: string; stage: OvernightStageId }>,
    run: MockRun | null,
    current: OvernightStageId | null,
  ): OvernightStage[] => {
    const ai = ctx.assistant.available();
    const reason = ctx.assistant.unavailableReason() ?? "The AI helper can't run on this computer.";
    return STAGE_ORDER.map((id, i) => {
      const mine = units.filter((u) => u.stage === id);
      const done = mine.filter((u) => run?.units.has(u.key)).length;
      let state: OvernightStage["state"] = "Later";
      let note: string | null = null;
      // A step this run already did stays "Done" after a pause (the Rust plan does the same).
      const didInRun = run !== null && [...run.units.values()].includes(id);
      if (mine.length === 0 && didInRun) {
        state = "Done";
      } else if (mine.length === 0) {
        state = "Skipped";
        note =
          id === "Prepare"
            ? "Already on this computer"
            : id === "Documents"
              ? "No document pictures need reading"
              : id === "VoiceNotes"
                ? v.voice.length === 0
                  ? "No voice notes in your case"
                  : "All voice notes already listened to"
                : id === "Months" && v.data.messages.length === 0
                  ? "No messages yet"
                  : !ai
                    ? reason
                    : null;
      } else if (done === mine.length && current !== id) {
        state = "Done";
      } else if (current === id) {
        state = "Now";
      }
      if (state !== "Skipped") {
        if (id === "Prepare") {
          const dl = mine.filter((u) => u.key.startsWith("file:")).length;
          note = dl > 0 ? `${(downloadBytes(mine) / 1e9).toFixed(1)} GB to download, then a 2-minute speed check` : "A 2-minute speed check";
        } else if (id === "Documents") note = `${done} of ${plural(mine.length, "document picture")}`;
        else if (id === "VoiceNotes") {
          const failed = run?.failedVoice.length ?? 0;
          note = state === "Done" && failed > 0 ? `${done - failed} of ${plural(mine.length, "voice note")}; ${failed} couldn't be listened to` : `${done} of ${plural(mine.length, "voice note")}`;
        } else if (id === "Questions") note = `${done} of ${mine.length} questions`;
        else if (id === "Months") {
          const months = new Set(mine.map((u) => u.key.split(":")[1])).size;
          note = `${plural(months, "month")} in ${plural(mine.length, "part")}`;
        } else note = null;
      }
      return { id, number: i + 1, label: STAGE_LABELS[id], state, units_done: done, units_total: mine.length, note };
    });
  };

  const downloadBytes = (units: Array<{ key: string }>) =>
    units.reduce((a, u) => a + (u.key === `file:${ASSISTANT_FILE.id}` ? ASSISTANT_FILE.bytes : u.key === `file:${SPEECH_MODEL.id}` ? SPEECH_MODEL.bytes : 0), 0);

  const needs = (dl: number): OvernightNeed[] => {
    const p = power();
    return [
      {
        id: "Power",
        label: "Plugged in to power",
        state: p.on_ac_power === null ? "Unknown" : p.on_ac_power ? "Ok" : "NotYet",
        hint: p.on_ac_power === false ? `The laptop is on battery (${p.battery_percent ?? "?"}%). Plug in the charger.` : null,
      },
      {
        id: "Disk",
        label: "Enough free space",
        state: p.free_disk_bytes === null ? "Unknown" : p.free_disk_bytes >= dl + 2e9 ? "Ok" : "NotYet",
        hint:
          p.free_disk_bytes !== null && p.free_disk_bytes < dl + 2e9
            ? `It needs about ${((dl + 2e9) / 1e9).toFixed(1)} GB free; this computer has ${(p.free_disk_bytes / 1e9).toFixed(1)} GB.`
            : null,
      },
      ...(dl > 0
        ? [
            {
              id: "Internet" as const,
              label: "Connected to the internet until the download finishes",
              state: "Unknown" as const,
              hint: "Only the AI helper files are downloaded. Your case never leaves this computer.",
            },
          ]
        : []),
      {
        id: "OtherApps",
        label: "Close your web browser and other apps",
        state: (p.available_memory_bytes ?? 0) >= 6.5e9 ? "Ok" : "NotYet",
        hint:
          (p.available_memory_bytes ?? 0) >= 6.5e9
            ? null
            : `About ${((p.available_memory_bytes ?? 0) / 1e9).toFixed(1)} GB of memory is free and the AI helper needs about 6.5 GB. Close your web browser and other apps.`,
      },
      {
        id: "LidOpen",
        label: "Keep the lid open",
        state: "Unknown",
        hint: p.modern_standby
          ? "This laptop goes to sleep when the lid is closed, even while the app is working. Leave it open; the app dims its own window."
          : null,
      },
      {
        id: "NoShutdown",
        label: "Don't shut down or restart",
        state: "Unknown",
        hint: "If Windows asks to restart for updates tonight, choose a later time.",
      },
      ...(p.restart_pending
        ? [
            {
              id: "Restart" as const,
              label: "Restart for the waiting Windows update first",
              state: "NotYet" as const,
              hint: "Windows wants to restart for an update, and it may do that tonight, which stops the review. Restart the computer now (Start, Power, Update and restart), open your case again, then start the review.",
            },
          ]
        : []),
    ];
  };

  const plan = (): OvernightPlan => {
    const v = ctx.vault();
    const unfinished = unfinishedRun(v);
    const all = unitsFor(v, unfinished);
    const remaining = unfinished ? all.filter((u) => !unfinished.units.has(u.key)) : all;
    const counts = countsFrom(v, remaining);
    const s = speed ?? DEFAULT_SPEED;
    const files: ModelFileNeed[] = [];
    if (ctx.assistant.available()) {
      files.push({ kind: "Assistant", id: ASSISTANT_FILE.id, name: ASSISTANT_FILE.name, bytes: ASSISTANT_FILE.bytes, present: ctx.assistant.installed() });
    }
    if (v.voice.length > 0) files.push({ kind: "Speech", id: SPEECH_MODEL.id, name: SPEECH_MODEL.name, bytes: SPEECH_MODEL.bytes, present: ctx.speech.present() });
    const dl = files.filter((f) => !f.present).reduce((a, f) => a + f.bytes, 0);
    const finished = lastFinished(v);
    return {
      counts,
      // An unfinished run shows what it already did; a new one lists every stage as Later.
      stages: unfinished
        ? stageViews(v, all, unfinished, null)
        : stageViews(v, remaining, null, null).map((st) => ({ ...st, state: st.state === "Skipped" ? "Skipped" : "Later", units_done: 0 })),
      estimate: estimateRange(counts, s),
      speed: s,
      needs: needs(dl),
      downloads: files,
      download_bytes: dl,
      assistant_available: ctx.assistant.available(),
      unavailable_reason: ctx.assistant.available() ? null : ctx.assistant.unavailableReason(),
      notice_needed: ctx.assistant.available() && !ctx.assistant.noticeAcknowledged(),
      unfinished: unfinished ? runInfo(unfinished) : null,
      last_finished: finished ? runInfo(finished) : null,
    };
  };

  // ---- the review

  const findMsg = (v: OvernightVault, text: string, fromEnd = true): Message | undefined => {
    const list = v.data.messages;
    if (fromEnd) {
      for (let i = list.length - 1; i >= 0; i -= 1) if (list[i]?.text === text) return list[i];
      return undefined;
    }
    return list.find((m) => m.text === text);
  };
  const who = (m: Message) => (m.is_from_me ? "You" : ctx.name(m.sender));
  const source = (label: string, m: Message): AnswerSource => ({
    label,
    item_id: m.guid,
    kind: "message",
    when_utc: m.sent_utc,
    who: who(m),
    excerpt: m.text ?? "",
  });

  /** Every candidate the month pass found, with her decisions applied. */
  const candidates = (v: OvernightVault, months: Set<string> | null): PatternCandidate[] => {
    const out: PatternCandidate[] = [];
    const chat = "iMessage;-;+15555550142";
    for (const f of FLAGS) {
      const hits = v.data.messages.filter((m) => m.chat_guid === chat && m.text === f.text);
      for (const m of hits.filter((_, i) => i % 4 === 0).slice(0, 2)) {
        const month = monthOf(m.sent_utc, tz());
        if (months && !months.has(month)) continue;
        const id = `${m.guid}|${f.category}`;
        const d = v.ov.decisions.get(id);
        out.push({
          id,
          category: f.category,
          message_guid: m.guid,
          quote: f.quote,
          sent_utc: m.sent_utc,
          month,
          sender_name: m.is_from_me ? "You" : ctx.name(m.sender),
          from_me: m.is_from_me,
          chat_name: "Alex Example",
          state: d?.state ?? "Pending",
          decided_utc: d?.decided_utc ?? null,
        });
      }
    }
    const rank = { Pending: 0, Kept: 1, NotRelevant: 2 } as const;
    return out.sort((a, b) => rank[a.state] - rank[b.state] || a.sent_utc.localeCompare(b.sent_utc));
  };

  const buildReview = (v: OvernightVault, run: MockRun): MorningReview => {
    const zone = tz();
    const safety = params.get("safety") === "on";
    const monthUnits = [...run.units.keys()].filter((k) => k.startsWith("month:"));
    const batches = batchesFor(v);
    const read = new Set([...batches.keys()].filter((m) => (batches.get(m) ?? 1) <= monthUnits.filter((k) => k.startsWith(`month:${m}:`)).length));
    const allMonths = caseMonths(v);
    const partial = run.state !== "Finished" && read.size < allMonths.length;

    const answers: ReviewAnswer[] = [];
    for (const s of STARTER_LIST) {
      if (!run.units.has(`q:${s.id}`)) continue;
      const a = ANSWERS[s.id];
      if (!a) continue;
      const msgs = a.cites.map((t) => findMsg(v, t));
      if (msgs.some((m) => !m)) continue;
      answers.push({
        starter_id: s.id,
        label: s.text,
        question: s.text,
        text: a.lines.join("\n"),
        sources: msgs.map((m, i) => source(`S${i + 1}`, m as Message)),
        items_considered: 40 + s.id.length,
        safety: safety && s.id === "children_wellbeing",
      });
    }

    const cands = candidates(v, read);
    const byMonth = new Map<string, Message[]>();
    for (const m of v.data.messages) {
      const k = monthOf(m.sent_utc, zone);
      const list = byMonth.get(k) ?? [];
      list.push(m);
      byMonth.set(k, list);
    }
    const voiceByGuid = new Set(v.voice.map((x) => x.message_guid));
    const months: ReviewMonth[] = allMonths
      .filter((m) => read.has(m))
      .map((month) => {
        const msgs = byMonth.get(month) ?? [];
        const seen = new Set<string>();
        const picked: Message[] = [];
        for (const m of msgs) {
          if (m.text && NOTE_FOR[m.text] && !seen.has(m.text) && m.chat_guid === "iMessage;-;+15555550142") {
            seen.add(m.text);
            picked.push(m);
          }
          if (picked.length === 3) break;
        }
        return {
          month,
          label: monthLabel(month),
          messages: msgs.length,
          voice_notes: msgs.filter((m) => voiceByGuid.has(m.guid)).length,
          notes: picked.map((m, i) => ({ text: `${NOTE_FOR[m.text ?? ""]} [S${i + 1}]`, sources: [source(`S${i + 1}`, m)] })),
          candidates: cands.filter((c) => c.month === month && c.state !== "NotRelevant").length,
          safety: safety && month === allMonths[allMonths.length - 2],
        };
      });

    const heard = v.voice.filter((x) => v.ov.transcripts.has(x.sha256));
    const byGuid = new Map(v.data.messages.map((m) => [m.guid, m]));
    const items = heard
      .map((x) => {
        const m = byGuid.get(x.message_guid);
        return {
          message_guid: x.message_guid,
          attachment_sha256: x.sha256,
          sent_utc: m?.sent_utc ?? nowIso(),
          sender_name: m ? who(m) : "Someone",
          from_me: m?.is_from_me ?? false,
          duration_ms: x.duration_ms,
          excerpt: x.transcript.slice(0, 200),
          incomplete: false,
        };
      })
      .sort((a, b) => b.sent_utc.localeCompare(a.sent_utc));

    const checks: ReviewCheck[] = [];
    for (const guid of run.failedVoice) {
      const m = byGuid.get(guid);
      checks.push({
        kind: "VoiceNoteUnreadable",
        label: `A voice note from ${m ? who(m) : "someone"} couldn't be listened to`,
        detail: "The recording could not be read. Listen to it on the phone, and add a note about what it says.",
        message_guid: guid,
        document_id: null,
      });
    }
    if (answers.length < STARTER_LIST.length && run.units.has("q:children_wellbeing")) {
      for (const s of STARTER_LIST.filter((s) => !answers.some((a) => a.starter_id === s.id))) {
        checks.push({ kind: "AnswerNotChecked", label: `No checked answer for "${s.text}"`, detail: "Nothing the AI helper wrote could be checked against your records, so nothing is shown.", message_guid: null, document_id: null });
      }
    }
    if (partial) {
      const left = allMonths.filter((m) => !read.has(m));
      checks.push({
        kind: "MonthNotRead",
        label: `${plural(left.length, "month")} not read yet`,
        detail: `${monthLabel(left[0] ?? "")} to ${monthLabel(left[left.length - 1] ?? "")}. Press Continue tonight to read them.`,
        message_guid: null,
        document_id: null,
      });
    }
    checks.push({ kind: "LinesLeftOut", label: "7 lines the app could not check were left out", detail: "They named a source that doesn't exist or quoted words that aren't in the message.", message_guid: null, document_id: null });

    const pending = cands.filter((c) => c.state === "Pending").length;
    const minutes = Math.round(heard.reduce((a, x) => a + x.duration_ms, 0) / 60_000);
    const recReview = ctx.recordings?.review() ?? null;
    const recListened = recReview?.listened ?? 0;
    const recAwaiting = recReview?.awaiting_names.length ?? 0;
    const headlineParts = [
      `read ${plural(months.reduce((a, m) => a + m.messages, 0), "message")} from ${plural(months.length, "month")}`,
      heard.length > 0 ? `listened to ${plural(heard.length, "voice note")}` : null,
      recListened > 0 ? `listened to ${plural(recListened, "recording")}` : null,
      answers.length > 0 ? `answered ${plural(answers.length, "question")}` : null,
    ].filter((x): x is string => x !== null);
    const headline = `${partial ? "So far the app has" : "Overnight the app"} ${headlineParts.slice(0, -1).join(", ")}${headlineParts.length > 1 ? " and " : ""}${headlineParts[headlineParts.length - 1]}.`;
    const lookFirst: MorningReview["summary"]["look_first"] = [];
    if (safety) lookFirst.push({ label: "Some of your records mention harm or danger. Help is listed at the top.", section: "Patterns" });
    if (recAwaiting > 0)
      lookFirst.push({ label: `Who is speaking? ${recAwaiting === 1 ? "1 recording needs you" : `${recAwaiting} recordings need you`}`, section: "Recordings" });
    if (pending > 0) lookFirst.push({ label: `${plural(pending, "message is", "messages are")} worth a look in Patterns`, section: "Patterns" });
    if (checks.length > 0) lookFirst.push({ label: `${plural(checks.length, "thing")} to check`, section: "Checks" });
    if (answers.length > 0 && lookFirst.length < 3) lookFirst.push({ label: `Answers to ${plural(answers.length, "question")}`, section: "Answers" });
    const newest = months[months.length - 1];
    const oldest = months[0];

    return {
      run_id: run.id,
      finished_utc: run.finished_utc ?? run.updated_utc,
      model_name: ctx.assistant.model()?.name ?? ASSISTANT_FILE.name,
      speech_model_name: heard.length > 0 ? SPEECH_MODEL.name : null,
      safety,
      safety_block: SAFETY_BLOCK,
      summary: {
        headline,
        found: [
          answers.length > 0 ? `${plural(answers.length, "question")} answered, each with its sources` : null,
          months.length > 0 ? `${plural(months.length, "month")} read, with short notes` : null,
          pending > 0 ? `${plural(pending, "message")} worth a look for patterns, from both of you` : "No messages picked out for patterns",
          heard.length > 0 ? `${plural(heard.length, "voice note")} turned into text (${minutes} minutes)` : null,
          recListened > 0 ? `${plural(recListened, "recording")} turned into text, with the voices told apart.` : null,
        ]
          .filter((x): x is string => x !== null)
          .slice(0, 4),
        look_first: lookFirst.slice(0, 3),
      },
      answers,
      months,
      patterns: {
        categories: [...PATTERN_CATEGORIES],
        candidates: cands,
        pending,
        kept: cands.filter((c) => c.state === "Kept").length,
        not_relevant: cands.filter((c) => c.state === "NotRelevant").length,
      },
      voice_notes: { transcribed: heard.length, minutes, items, notice: TRANSCRIPT_NOTICE },
      recordings: recReview,
      checks,
      ai_notice: AI_NOTICE,
      left_out_note: "Lines the app could not check were left out: 7.",
      partial:
        partial && newest && oldest
          ? `Read so far: ${newest.label} back to ${oldest.label}. Press Continue tonight to read the older months.`
          : null,
    };
  };

  // ---- the run

  const changesFor = (v: OvernightVault, run: MockRun): string[] => {
    const review = run.review;
    const out: string[] = [];
    const units = [...run.units.keys()];
    const docs = units.filter((k) => k.startsWith("doc:")).length;
    const voice = units.filter((k) => k.startsWith("voice:")).length - run.failedVoice.length;
    const qs = review?.answers.length ?? 0;
    if (review) out.push(`Read ${plural(v.data.messages.length, "message")}, month by month (${plural(review.months.length, "month")})`);
    if (voice > 0) out.push(`Listened to ${plural(voice, "voice note")}`);
    if (qs > 0) out.push(`Answered ${plural(qs, "question")}, with sources`);
    if (docs > 0) out.push(`Read text from ${plural(docs, "document picture")}`);
    if (review && review.patterns.pending > 0) out.push(`Found ${plural(review.patterns.pending, "message")} worth a look in Patterns`);
    return out;
  };

  const activityFor = (key: string, stage: OvernightStageId, i: number, total: number, frac: number): string => {
    if (key === `file:${ASSISTANT_FILE.id}`) return `Downloading the AI helper: ${((ASSISTANT_FILE.bytes * frac) / 1e9).toFixed(1)} of ${(ASSISTANT_FILE.bytes / 1e9).toFixed(1)} GB`;
    if (key === `file:${SPEECH_MODEL.id}`) return `Downloading the speech files: ${((SPEECH_MODEL.bytes * frac) / 1e9).toFixed(1)} of ${(SPEECH_MODEL.bytes / 1e9).toFixed(1)} GB`;
    if (key === "speed") return "Checking this computer's speed";
    if (stage === "Documents") return `Reading text from document ${i} of ${total}`;
    if (stage === "VoiceNotes") return `Listening to voice note ${i} of ${total}`;
    if (stage === "Questions") {
      const s = STARTER_LIST.find((x) => key === `q:${x.id}`);
      const short: Record<string, string> = {
        late_exchanges: "Missed or late exchanges",
        school_medical: "Who handled school and medical",
        schedule_changes: "Schedule changes",
        communication: "How you communicate",
        other_side: "What the other side might point to",
        gaps_3_months: "What is missing in the last 3 months",
        attorney_questions: "Questions for your lawyer",
        children_wellbeing: "The children's health and wellbeing",
      };
      return `Answering: ${short[s?.id ?? ""] ?? "a question"} (question ${i} of ${total})`;
    }
    if (stage === "Months") {
      const [, month, part] = key.split(":");
      const parts = batchesFor(ctx.vault()).get(month ?? "") ?? 1;
      return `Reading messages from ${monthLabel(month ?? "")}${parts > 1 ? ` (part ${part} of ${parts})` : ""}`;
    }
    return "Putting together your morning review";
  };

  const run = async (job: string, v: OvernightVault, r: MockRun) => {
    const s = () => speed ?? DEFAULT_SPEED;
    const all = unitsFor(v, r);
    const totalWork = all.reduce((a, u) => a + unitSeconds(u.key, v, s()), 0);
    let lastFraction = 0;
    let warned = false;
    const progress = (key: string | null, stage: OvernightStageId, activity: string, partFrac: number): void => {
      const remaining = all.filter((u) => !r.units.has(u.key) && u.key !== key);
      const remain = remaining.reduce((a, u) => a + unitSeconds(u.key, v, s()), 0) + (key ? unitSeconds(key, v, s()) * (1 - partFrac) : 0);
      lastFraction = Math.max(lastFraction, Math.min(1, 1 - remain / Math.max(1, totalWork)));
      const p = power();
      const ev: OvernightProgress = {
        job,
        run_id: r.id,
        stage,
        activity,
        stages: stageViews(v, all, r, stage),
        time_left: { low_s: Math.max(60, remain), high_s: Math.max(60, remain * 1.3) },
        fraction: lastFraction,
        lock_note: LOCK_NOTE,
        warning: p.on_ac_power === false ? "The laptop is on battery. Plug it in so it doesn't run out overnight." : null,
      };
      if (live) live.progress = ev;
      emit("overnight-progress", ev);
    };
    const finish = (outcome: "Finished" | "Paused" | "Failed", stop: string | null, error: ApiError | null) => {
      r.updated_utc = nowIso();
      if (outcome === "Paused" && r.units.has("q:children_wellbeing")) {
        r.state = "Paused";
        r.review = buildReview(v, r);
      }
      r.state = outcome === "Finished" ? "Finished" : outcome;
      r.stop_reason = stop;
      if (outcome === "Finished") {
        r.finished_utc = nowIso();
        r.review = buildReview(v, r);
      }
      live = null;
      emit("overnight-done", { job, run_id: r.id, outcome, changes: outcome === "Finished" ? changesFor(v, r) : [], stop_reason: stop, error, locks_now: outcome === "Finished" });
      if (outcome === "Finished") void sleep(700).then(() => ctx.lock("OvernightDone"));
    };

    if (power().battery_percent !== null && (power().battery_percent ?? 100) < 20 && power().on_ac_power === false) {
      await sleep(300);
      finish("Paused", "Paused because the battery is low. Plug in the charger and press Continue.", null);
      return;
    }
    const counters = new Map<OvernightStageId, number>();
    for (const u of all) {
      if (r.units.has(u.key)) continue;
      if (u.stage !== "Prepare" && u.stage !== "Documents" && u.stage !== "VoiceNotes" && r.failNext && u.stage === "Questions") {
        await sleep(600);
        r.failNext = false;
        finish("Failed", null, apiErr("Internal", "The AI helper could not start: this computer ran out of memory."));
        return;
      }
      r.stage = u.stage;
      const ofStage = all.filter((x) => x.stage === u.stage);
      const i = (counters.get(u.stage) ?? ofStage.filter((x) => r.units.has(x.key)).length) + 1;
      counters.set(u.stage, i);
      const ticks = u.key.startsWith("file:") ? 12 : u.key === "speed" ? 8 : u.stage === "Questions" ? 3 : u.stage === "Months" ? 1 : 1;
      const tickMs = u.key.startsWith("file:") ? 250 : u.key === "speed" ? 250 : u.stage === "Questions" ? 200 : u.stage === "Months" ? 200 : u.stage === "VoiceNotes" ? 140 : u.stage === "Assemble" ? 500 : 260;
      for (let t = 0; t < ticks; t += 1) {
        if (ctx.isCancelled(job)) {
          finish("Paused", r.stop_reason ?? "You paused it.", null);
          return;
        }
        progress(u.key, u.stage, activityFor(u.key, u.stage, i, ofStage.length, t / ticks), t / ticks);
        await sleep(tickMs);
      }
      if (ctx.isCancelled(job)) {
        finish("Paused", r.stop_reason ?? "You paused it.", null);
        return;
      }
      // The unit is saved in one go (its results and its row), or not at all.
      if (u.key === `file:${ASSISTANT_FILE.id}`) ctx.assistant.install();
      if (u.key === `file:${SPEECH_MODEL.id}`) ctx.speech.install();
      if (u.key === "speed") speed = { ...MEASURED_SPEED, measured_utc: nowIso() };
      if (u.key.startsWith("doc:")) v.ov.docsRead.add(u.key.slice(4));
      if (u.key.startsWith("voice:")) {
        const note = v.voice.find((x) => u.key === `voice:${x.sha256}`);
        if (note?.unreadable) r.failedVoice.push(note.message_guid);
        else if (note) v.ov.transcripts.set(note.sha256, note);
      }
      r.units.set(u.key, u.stage);
      r.updated_utc = nowIso();
      if (!warned && power().on_ac_power === false) warned = true;
    }
    progress(null, "Assemble", "Putting together your morning review", 1);
    finish("Finished", null, null);
  };

  const startRun = (fresh: boolean): string => {
    const v = ctx.vault();
    if (live) throw apiErr("Busy", OVERNIGHT_BUSY);
    if (speedJob) throw apiErr("Busy", "The speed check is still running. It takes about 2 minutes.");
    let r = fresh ? null : unfinishedRun(v);
    if (r && fresh === false && r.state === "Finished") r = null;
    if (!r) {
      for (const old of v.ov.runs) if (old.state !== "Finished") old.state = "Stopped";
      r = {
        id: `run-${Math.random().toString(16).slice(2, 10)}`,
        state: "Running",
        stop_reason: null,
        started_utc: nowIso(),
        updated_utc: nowIso(),
        finished_utc: null,
        opened_utc: null,
        stage: "Prepare",
        units: new Map(),
        failedVoice: [],
        review: null,
        failNext: params.get("overnight") === "fail",
      };
      v.ov.runs.push(r);
    }
    r.state = "Running";
    r.stop_reason = null;
    const job = ctx.newJob();
    live = { job, vaultPath: v.path, run: r, progress: null };
    void run(job, v, r);
    return job;
  };

  /** Puts a case in one of the URL's starting states (for screenshots). */
  const preset = (v: OvernightVault, which: string | null): void => {
    if (!which || which === "fail" || which === "none") return;
    const units = unitsFor(v, null);
    const r: MockRun = {
      id: `run-preset-${which}`,
      state: "Running",
      stop_reason: null,
      started_utc: "2026-12-02T04:02:00Z",
      updated_utc: "2026-12-02T05:41:00Z",
      finished_utc: null,
      opened_utc: null,
      stage: "Prepare",
      units: new Map(),
      failedVoice: [],
      review: null,
      failNext: false,
    };
    ctx.assistant.install();
    const upTo = (stop: (u: { key: string; stage: OvernightStageId }, i: number) => boolean) => {
      units.forEach((u, i) => {
        if (stop(u, i)) return;
        r.units.set(u.key, u.stage);
        if (u.key === `file:${SPEECH_MODEL.id}`) ctx.speech.install();
        if (u.key === "speed") speed = { ...MEASURED_SPEED, measured_utc: "2026-12-02T04:05:00Z" };
        if (u.key.startsWith("doc:")) v.ov.docsRead.add(u.key.slice(4));
        if (u.key.startsWith("voice:")) {
          const note = v.voice.find((x) => u.key === `voice:${x.sha256}`);
          if (note?.unreadable) r.failedVoice.push(note.message_guid);
          else if (note) v.ov.transcripts.set(note.sha256, note);
        }
        r.stage = u.stage;
      });
    };
    if (which === "stopped") {
      let voiceSeen = 0;
      upTo((u) => u.stage === "VoiceNotes" && ++voiceSeen > 12);
      r.stage = "VoiceNotes";
      r.state = "Running";
    } else if (which === "paused") {
      let monthSeen = 0;
      upTo((u) => u.stage === "Assemble" || (u.stage === "Months" && ++monthSeen > 9));
      r.stage = "Months";
      r.state = "Paused";
      r.stop_reason = "You paused it.";
      r.review = buildReview(v, r);
    } else {
      upTo(() => false);
      r.state = "Finished";
      r.stage = "Assemble";
      r.finished_utc = "2026-12-02T11:48:00Z";
      r.updated_utc = r.finished_utc;
      if (which === "opened") r.opened_utc = "2026-12-02T14:05:00Z";
      r.review = buildReview(v, r);
    }
    v.ov.runs.push(r);
  };

  // ---- the guided path

  const casePath = (v: OvernightVault): { path: CasePath; overnight: OvernightRunInfo | null } => {
    const d = v.data;
    const fin = lastFinished(v);
    const newest = v.ov.runs[v.ov.runs.length - 1] ?? null;
    const unfinished = unfinishedRun(v);
    const broughtInAfter = fin?.finished_utc ? v.records.some((r) => r.extracted_at_utc > (fin.finished_utc ?? "")) : false;
    const overnightDone = !!fin && !broughtInAfter && !(unfinished && unfinished.started_utc > (fin.finished_utc ?? ""));
    const weekday = (utc: string) =>
      new Intl.DateTimeFormat("en-US", { timeZone: tz(), weekday: "long", hour: "numeric", minute: "2-digit" }).format(new Date(utc));
    const steps: PathStep[] = [
      {
        id: "Messages",
        number: 1,
        state: d.messages.length > 0 ? "Done" : "Todo",
        detail: d.messages.length > 0 ? `${plural(d.messages.length, "message")} from ${plural(d.chats.length, "conversation")}` : null,
      },
      {
        id: "Documents",
        number: 2,
        state: d.documents.length > 0 ? "Done" : v.ov.skipDocuments ? "Skipped" : "Todo",
        detail: d.documents.length > 0 ? plural(d.documents.length, "document") : v.ov.skipDocuments ? "Skipped" : "Optional",
      },
      {
        id: "Overnight",
        number: 3,
        state: overnightDone ? "Done" : "Todo",
        detail: overnightDone
          ? `Finished ${weekday(fin?.finished_utc ?? nowIso())}`
          : unfinished
            ? `Stopped at step ${STAGE_ORDER.indexOf(unfinished.stage) + 1} of 6`
            : broughtInAfter
              ? "New messages since your last review"
              : null,
      },
      {
        id: "Review",
        number: 4,
        state: fin?.opened_utc ? "Done" : "Todo",
        detail: fin && !fin.opened_utc ? "Ready to read" : fin ? "Read" : null,
      },
      {
        id: "Exhibit",
        number: 5,
        state: v.exhibits_made > 0 ? "Done" : "Todo",
        detail: v.exhibits_made > 0 ? `${plural(v.exhibits_made, "exhibit")} made` : null,
      },
    ];
    const next = steps.find((s) => s.state === "Todo")?.id ?? null;
    return { path: { steps, next }, overnight: newest ? runInfo(newest) : null };
  };

  const nextStepFor = (next: CasePath["next"]): CaseHome["next_step"] =>
    next === "Messages"
      ? "BringInMessages"
      : next === "Documents"
        ? "AddDocuments"
        : next === "Overnight"
          ? "PrepareOvernight"
          : next === "Review"
            ? "ReadReview"
            : next === "Exhibit"
              ? "MakeExhibit"
              : "ReviewTimeline";

  // ---- Patterns counts (code, no AI)

  const metrics = (q: PatternMetricsQuery): PatternMetrics => {
    const v = ctx.vault();
    const zone = tz();
    const msgs = v.data.messages;
    const counts = new Map<string, number>();
    for (const m of msgs) if (!m.is_from_me && m.sender) counts.set(m.sender, (counts.get(m.sender) ?? 0) + 1);
    const others = [...counts.entries()].sort((a, b) => b[1] - a[1]).slice(0, 3);
    const people: PersonRef[] = [{ key: "me", name: "You", is_me: true }, ...others.map(([key]) => ({ key, name: ctx.name(key), is_me: false }))];
    const keys = new Set(people.map((p) => p.key));
    const first = msgs[0];
    const last = msgs[msgs.length - 1];
    const months = first && last ? monthsBetween(monthOf(first.sent_utc, zone), monthOf(last.sent_utc, zone)) : [];
    const row = (person: string, month: string): PersonMonth => ({
      person,
      month,
      messages: 0,
      bursts: 0,
      late_night: 0,
      pressure_runs: 0,
      longest_run: 0,
      kept: zeroCounts(),
      candidates: zeroCounts(),
    });
    const rows = new Map<string, PersonMonth>();
    const get = (p: string, m: string) => {
      const k = `${p}|${m}`;
      let r = rows.get(k);
      if (!r) {
        r = row(p, m);
        rows.set(k, r);
      }
      return r;
    };
    const inLate = (h: number) =>
      q.late_start_hour === q.late_end_hour ? false : q.late_start_hour < q.late_end_hour ? h >= q.late_start_hour && h < q.late_end_hour : h >= q.late_start_hour || h < q.late_end_hour;
    const burstUntil = new Map<string, number>();
    const recent = new Map<string, number[]>();
    const runs = new Map<string, { person: string; len: number; month: string }>();
    const closeRun = (chat: string) => {
      const cur = runs.get(chat);
      if (!cur) return;
      const r = get(cur.person, cur.month);
      if (cur.len >= q.pressure_min_run) r.pressure_runs += 1;
      r.longest_run = Math.max(r.longest_run, cur.len);
      runs.delete(chat);
    };
    for (const m of msgs) {
      const person = m.is_from_me ? "me" : (m.sender ?? "");
      const chat = m.chat_guid ?? "";
      const cur = runs.get(chat);
      if (cur && cur.person !== person) closeRun(chat);
      if (!keys.has(person)) continue;
      const month = monthOf(m.sent_utc, zone);
      const r = get(person, month);
      r.messages += 1;
      if (inLate(hourOf(m.sent_utc, zone))) r.late_night += 1;
      const t = Date.parse(m.sent_utc);
      const list = (recent.get(person) ?? []).filter((x) => t - x <= q.burst_window_minutes * 60_000);
      list.push(t);
      recent.set(person, list);
      if (list.length >= q.burst_min_messages && t > (burstUntil.get(person) ?? 0)) {
        r.bursts += 1;
        burstUntil.set(person, t + q.burst_window_minutes * 60_000);
        recent.set(person, []);
      }
      const now = runs.get(chat);
      if (now) now.len += 1;
      else runs.set(chat, { person, len: 1, month });
    }
    for (const chat of [...runs.keys()]) closeRun(chat);
    for (const c of candidates(v, null)) {
      const person = c.from_me ? "me" : (v.data.messages.find((m) => m.guid === c.message_guid)?.sender ?? "");
      if (!keys.has(person)) continue;
      const r = get(person, c.month);
      if (c.state === "Kept") r.kept[c.category] += 1;
      else if (c.state === "Pending") r.candidates[c.category] += 1;
    }
    const allRows: PersonMonth[] = [];
    for (const month of months) for (const p of people) allRows.push(get(p.key, month));
    const totals = people.map((p) => {
      const t = row(p.key, "all");
      for (const r of allRows.filter((x) => x.person === p.key)) {
        t.messages += r.messages;
        t.bursts += r.bursts;
        t.late_night += r.late_night;
        t.pressure_runs += r.pressure_runs;
        t.longest_run = Math.max(t.longest_run, r.longest_run);
        for (const c of PATTERN_CATEGORIES) {
          t.kept[c.id] += r.kept[c.id];
          t.candidates[c.id] += r.candidates[c.id];
        }
      }
      return t;
    });
    return { query: q, timezone: zone, people, months, rows: allRows, totals };
  };

  const handlers = {
    async path_skip_documents({ skip }: Commands["path_skip_documents"]["args"]): Promise<CasePath> {
      const v = ctx.vault();
      v.ov.skipDocuments = skip;
      return casePath(v).path;
    },
    async overnight_plan(): Promise<OvernightPlan> {
      await sleep(120);
      return plan();
    },
    async power_status(): Promise<PowerStatus> {
      return power();
    },
    async overnight_start({ fresh }: Commands["overnight_start"]["args"]) {
      return { job: startRun(fresh) };
    },
    async overnight_pause(): Promise<null> {
      if (live) ctx.cancel(live.job);
      return null;
    },
    async overnight_status() {
      const v = ctx.vault();
      const newest = v.ov.runs[v.ov.runs.length - 1] ?? null;
      const mine = live && live.vaultPath === v.path ? live : null;
      return { job: mine?.job ?? null, progress: mine?.progress ?? null, run: newest ? runInfo(newest) : null };
    },
    async speed_test_run() {
      ctx.vault();
      if (live) throw apiErr("Busy", OVERNIGHT_BUSY);
      if (speedJob) throw apiErr("Busy", "The speed check is still running. It takes about 2 minutes.");
      if (!ctx.assistant.installed() || !ctx.speech.present()) throw apiErr("NotFound", "The AI helper files are not on this computer yet.");
      const job = ctx.newJob();
      speedJob = job;
      const steps = ["Loading the AI helper", "Reading a practice page of text", "Listening to a practice voice note", "Reading text from a practice picture"];
      void (async () => {
        for (let i = 0; i < steps.length; i += 1) {
          if (ctx.isCancelled(job)) {
            speedJob = null;
            emit("speed-test-done", { job, profile: null, error: apiErr("Cancelled", "The speed check was stopped. The earlier numbers are kept.") });
            return;
          }
          emit("speed-test-progress", { job, activity: steps[i] ?? "", done: i, total: steps.length });
          await sleep(900);
        }
        speed = { ...MEASURED_SPEED, measured_utc: nowIso() };
        speedJob = null;
        emit("speed-test-done", { job, profile: speed, error: null });
      })();
      return { job };
    },
    async review_get(): Promise<MorningReview | null> {
      await sleep(150);
      const v = ctx.vault();
      const fin = lastFinished(v);
      const r = fin ?? [...v.ov.runs].reverse().find((x) => (x.state === "Paused" || x.state === "Stopped" || (x.state === "Running" && !isLive(x))) && x.units.has("q:children_wellbeing")) ?? null;
      if (!r) return null;
      if (fin && !fin.opened_utc) fin.opened_utc = nowIso();
      return buildReview(v, r);
    },
    async review_decide({ candidate_id, decision }: Commands["review_decide"]["args"]): Promise<PatternCandidate> {
      const v = ctx.vault();
      const c = candidates(v, null).find((x) => x.id === candidate_id);
      if (!c) throw apiErr("NotFound", "That item is no longer in the review.");
      // Her own messages are kept "For my lawyer", never under a category name.
      const tag = c.from_me ? OWN_KEEP_TAG : (PATTERN_CATEGORIES.find((x) => x.id === c.category)?.tag ?? "");
      const prior = v.ov.decisions.get(candidate_id);
      if (decision === "Undo") {
        if (prior?.addedTag) v.data.tags.get(c.message_guid)?.delete(tag);
        v.ov.decisions.delete(candidate_id);
      } else if (decision === "Keep") {
        const set = v.data.tags.get(c.message_guid) ?? new Set<string>();
        const added = !set.has(tag);
        set.add(tag);
        v.data.tags.set(c.message_guid, set);
        v.ov.decisions.set(candidate_id, { state: "Kept", decided_utc: nowIso(), addedTag: added || (prior?.addedTag ?? false) });
      } else {
        if (prior?.addedTag) v.data.tags.get(c.message_guid)?.delete(tag);
        v.ov.decisions.set(candidate_id, { state: "NotRelevant", decided_utc: nowIso(), addedTag: false });
      }
      return candidates(v, null).find((x) => x.id === candidate_id) ?? c;
    },
    async review_save_copy({ dir }: Commands["review_save_copy"]["args"]): Promise<string> {
      const v = ctx.vault();
      await sleep(500);
      if (!lastFinished(v) && !v.ov.runs.some((r) => r.review)) throw apiErr("NotFound", "There is no morning review to save yet.");
      v.ov.copiesSaved += 1;
      const day = new Date().toISOString().slice(0, 10);
      return `${dir}/Morning review (AI draft) ${day}${v.ov.copiesSaved > 1 ? ` (${v.ov.copiesSaved})` : ""}.docx`;
    },
    async patterns_metrics({ query }: Commands["patterns_metrics"]["args"]): Promise<PatternMetrics> {
      await sleep(120);
      return metrics(query);
    },
  };

  return {
    handlers,
    casePath: (v: OvernightVault) => {
      const { path, overnight } = casePath(v);
      return { path, overnight, next_step: nextStepFor(path.next) };
    },
    preset,
    /** Busy words while the overnight review runs (other heavy jobs wait). */
    busy: (): string | null => (live ? OVERNIGHT_BUSY : null),
    /** True while an overnight job runs (auto-lock waits). */
    running: (): boolean => live !== null,
    /** The case is locking: a live run pauses ("The case was locked."). */
    onLock: (): void => {
      if (!live) return;
      live.run.stop_reason = "The case was locked.";
      ctx.cancel(live.job);
    },
    newCaseState: (): OvernightCaseState => ({
      runs: [],
      skipDocuments: false,
      transcripts: new Map(),
      docsRead: new Set(),
      decisions: new Map(),
      copiesSaved: 0,
    }),
    /** For the openVault hook (keeps the ctx param used). */
    hasOpenCase: (): boolean => ctx.openVault() !== null,
  };
}
