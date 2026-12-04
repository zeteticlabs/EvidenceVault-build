/**
 * Mock of recorded conversations (docs/RECORDINGS.md section 6), fictional data only.
 *
 * - The sample case starts with two recordings added from files: "Soccer pickup" (listened to,
 *   both voices named) and "Phone call about the dentist" (listened to, voices not named yet,
 *   voice 1 suggested as "you"; its time came from the file's date, so it needs a check).
 *   URL `&recordings=none` starts without them.
 * - "My iPhone" holds 3 Voice Memos ("Pickup talk", "Kitchen talk", "Phone call on speaker")
 *   and lists 1 more whose sound is not in the backup; "Old iPhone" holds none.
 * - "Add recording files" with the file picker brings in 4 files: one already in the case,
 *   one with only the file's date as its time. A path without an extension is a folder of
 *   those 4 files; a path ending in .txt or .pdf is not a recording.
 * - Listening runs in about 10 seconds. `&listen=fail` makes the second recording fail.
 * - Audio is a silent WAV made here, in 5-minute windows, so the player works in a browser.
 * - "A person in the case..." adds a typed person to the open case (a one-tap choice on every
 *   card after). `&people=none` hides the message people from "Who is speaking?", as in a case
 *   with recordings but no messages from the other parent.
 */
import type {
  AnswerSource,
  ApiError,
  Commands,
  Events,
  FoundRecording,
  Handle,
  ImportProgress,
  Message,
  PersonChoice,
  RecordingDetail,
  RecordingImportSummary,
  RecordingSummary,
  RecordingState,
  ReviewRecordings,
  SpeakerCard,
  SpeakerChoiceInput,
  SpeakerChoiceView,
  SpeakerSuggestion,
  TimeSourceView,
  TurnView,
  VoiceView,
} from "../ipc-types.ts";
import {
  RECORDING_EXHIBIT_LINE,
  TIME_SOURCE_WORDS,
  choiceLabel,
  personNameProblem,
  personNamed,
  samePersonName,
  tidyPersonName,
} from "../lib/recordings.ts";
import { searchMatches } from "./backend.ts";
import { transcriptNotice } from "./transcribe.ts";

type Emit = <E extends keyof Events>(event: E, payload: Events[E]) => void;

/** The part of a mock case the recordings mock reads. */
export interface RecordingsVault {
  path: string;
  data: { handles: Handle[]; messages: Message[] };
  /** Set to null to rebuild the timeline after recordings change. */
  sorted: unknown;
}

interface Line {
  voice: number;
  text: string;
}

/** A recording held by the mock. */
export interface MockRecording {
  summary: RecordingSummary;
  /** Empty until listened to. */
  turns: Array<{ voice: number; start_ms: number; end_ms: number; text: string }>;
  voices: Array<{ voice: number; speech_ms: number; clips: Array<{ start_ms: number; end_ms: number }> }>;
  decisions: Map<number, { choice: SpeakerChoiceView; via: boolean }>;
  sources: string[];
  script: Line[];
  /** The two-voice card where voice 1 looks like her (section 7, item 2). */
  suggestMe?: boolean;
}

const ALEX = "+15555550142";

const KITCHEN: Line[] = [
  { voice: 1, text: "Can you get Sam from soccer on Thursday? I have a late shift." },
  { voice: 2, text: "Thursday doesn't work for me. I told you that last week." },
  { voice: 1, text: "You said you would swap with me if I took Riley to the dentist." },
  { voice: 2, text: "I never agreed to that. You always change the plan at the last minute." },
  { voice: 1, text: "The appointment is at four. Riley needs a ride either way." },
  { voice: 2, text: "Then you take Riley. I'm not rearranging my week again." },
  { voice: 1, text: "Okay. I'll ask the school if Sam can stay for homework club." },
  { voice: 2, text: "Fine. Just text me when it's sorted." },
];
const PICKUP: Line[] = [
  { voice: 1, text: "You're forty minutes late. Sam was waiting at the gate." },
  { voice: 2, text: "Traffic was bad. I sent you a message." },
  { voice: 1, text: "I didn't get a message. Please call next time." },
  { voice: 2, text: "Don't start this in front of the kids." },
];
const DENTIST: Line[] = [
  { voice: 1, text: "Hi, it's about Riley's dentist appointment on the twentieth." },
  { voice: 2, text: "I saw the reminder. Who is taking Riley?" },
  { voice: 1, text: "I can take Riley if you pick up Sam from practice." },
  { voice: 2, text: "That works. I'll be there by five thirty." },
  { voice: 1, text: "Thank you. I'll send the address." },
];
const SPEAKER: Line[] = [
  { voice: 1, text: "We need to talk about the holiday schedule." },
  { voice: 2, text: "The kids are with me for the first week, like last year." },
  { voice: 3, text: "Mom, can I have a snack?" },
  { voice: 1, text: "In a minute, sweetheart. Last year we split it in half." },
  { voice: 2, text: "Check the parenting plan. It says the first week." },
];

function hex(seed: string): string {
  let h = 2166136261;
  let out = "";
  for (let i = 0; out.length < 64; i += 1) {
    h ^= seed.charCodeAt(i % seed.length) + i;
    h = Math.imul(h, 16777619) >>> 0;
    out += h.toString(16).padStart(8, "0");
  }
  return out.slice(0, 64);
}

function summary(p: {
  id: string;
  title: string;
  file: string;
  origin: "VoiceMemos" | "File";
  utc: string | null;
  source: TimeSourceView;
  minutes: number;
  state?: RecordingState;
  note?: string | null;
  sha?: string;
}): RecordingSummary {
  const needs = p.source === "FileDate" || p.source === "Unknown";
  return {
    id: p.id,
    title: p.title,
    origin: p.origin,
    recorded_utc: p.utc,
    time_source: p.source,
    time_note: p.note ?? null,
    time_set_by_user: false,
    as_read_utc: p.utc,
    needs_time_check: needs,
    time_confirmed: false,
    time_source_words: TIME_SOURCE_WORDS[p.source],
    duration_ms: Math.round(p.minutes * 60_000),
    size_bytes: Math.round(p.minutes * 60 * 16_000),
    sha256: p.sha ?? hex(p.file),
    file_name: p.file,
    recently_deleted: false,
    state: p.state ?? "NotListened",
  };
}

/** Spreads a script over the recording: each line one turn, the script repeated to fill it. */
function turnsFor(r: MockRecording): MockRecording["turns"] {
  const total = r.summary.duration_ms ?? 60_000;
  const out: MockRecording["turns"] = [];
  let t = 1_200;
  let i = 0;
  while (t < total - 4_000 && out.length < 60) {
    const line = r.script[i % r.script.length];
    if (!line) break;
    const len = 2_500 + line.text.length * 60;
    const end = Math.min(total, t + len);
    out.push({ voice: line.voice, start_ms: t, end_ms: end, text: line.text });
    // A long recording has quiet stretches between the talking.
    t = end + (total > 20 * 60_000 ? 30_000 + (i % 3) * 7_000 : 900);
    i += 1;
  }
  return out;
}

function voicesFor(turns: MockRecording["turns"]): MockRecording["voices"] {
  const by = new Map<number, MockRecording["turns"]>();
  for (const t of turns) by.set(t.voice, [...(by.get(t.voice) ?? []), t]);
  return [...by.entries()].map(([voice, ts]) => {
    const longest = [...ts].sort((a, b) => b.end_ms - b.start_ms - (a.end_ms - a.start_ms));
    const clips: Array<{ start_ms: number; end_ms: number }> = [];
    for (const t of longest) {
      if (clips.length >= 3) break;
      if (clips.some((c) => Math.abs(c.start_ms - t.start_ms) < 30_000)) continue;
      clips.push({ start_ms: t.start_ms, end_ms: Math.min(t.end_ms, t.start_ms + 8_000) });
    }
    if (clips.length === 0 && longest[0]) clips.push({ start_ms: longest[0].start_ms, end_ms: Math.min(longest[0].end_ms, longest[0].start_ms + 8_000) });
    return { voice, speech_ms: ts.reduce((a, t) => a + t.end_ms - t.start_ms, 0), clips };
  });
}

function listened(r: MockRecording, named: Array<[number, SpeakerChoiceView]> = []): MockRecording {
  r.turns = turnsFor(r);
  r.voices = voicesFor(r.turns);
  for (const [v, c] of named) r.decisions.set(v, { choice: c, via: false });
  r.summary = withState(r);
  return r;
}

/** The summary with its state and whether she is one of the voices. */
function withState(r: MockRecording): RecordingSummary {
  const state = stateOf(r);
  const choices = [...r.decisions.values()].map((d) => d.choice);
  const notHer = state === "Named" && choices.length > 0 && !choices.some((c) => c === "Me" || c === "NotSure");
  return { ...r.summary, state, not_her_voice: notHer };
}

function stateOf(r: MockRecording): RecordingState {
  if (r.summary.state === "TooLong" || r.summary.state === "Failed" || r.summary.state === "Listening") return r.summary.state;
  if (r.turns.length === 0) return "NotListened";
  if (r.voices.length <= 1) return "Listened";
  return r.voices.every((v) => r.decisions.has(v.voice)) ? "Named" : "NeedsNames";
}

function seedRecordings(): MockRecording[] {
  const soccer: MockRecording = {
    summary: summary({ id: "rec-soccer", title: "Soccer pickup", file: "Soccer pickup.m4a", origin: "File", utc: "2025-03-08T22:41:00Z", source: "FileHeader", minutes: 9 }),
    turns: [],
    voices: [],
    decisions: new Map(),
    sources: ["File added: Soccer pickup.m4a"],
    script: PICKUP,
  };
  const dentist: MockRecording = {
    summary: summary({
      id: "rec-dentist",
      title: "Phone call about the dentist",
      file: "Phone call about the dentist.mp3",
      origin: "File",
      utc: "2025-03-20T15:12:00Z",
      source: "FileDate",
      minutes: 14,
    }),
    turns: [],
    voices: [],
    decisions: new Map(),
    sources: ["File added: Phone call about the dentist.mp3"],
    script: DENTIST,
    suggestMe: true,
  };
  return [listened(soccer, [[1, "Me"], [2, { Person: { handle_key: ALEX, name: "Alex Example" } }]]), listened(dentist)];
}

/** Voice Memos in "My iPhone" (newest first), and the one listed without its sound. */
function backupMemos(): Array<{ key: string; rec: MockRecording }> {
  const mk = (key: string, title: string, utc: string, minutes: number, script: Line[]) => ({
    key,
    rec: {
      summary: summary({ id: `rec-${key.split("/").pop()?.replace(/\W+/g, "").slice(0, 12) ?? key}`, title, file: `${key.split("/").pop() ?? title}`, origin: "VoiceMemos", utc, source: "VoiceMemosDb" as TimeSourceView, minutes }),
      turns: [],
      voices: [],
      decisions: new Map(),
      sources: ["Voice Memos in the backup of My iPhone"],
      script,
    } as MockRecording,
  });
  return [
    mk("AppDomainGroup-group.com.apple.VoiceMemos.shared/Recordings/20250402 183015-9A1C.m4a", "Phone call on speaker", "2025-04-02T23:30:15Z", 18, SPEAKER),
    mk("AppDomainGroup-group.com.apple.VoiceMemos.shared/Recordings/20250314 170200-3F2B.m4a", "Kitchen talk", "2025-03-14T22:02:00Z", 42, KITCHEN),
    mk("AppDomainGroup-group.com.apple.VoiceMemos.shared/Recordings/20250211 081200-77D0.m4a", "Pickup talk", "2025-02-11T14:12:00Z", 6, PICKUP),
  ];
}

/** What "Add recording files" finds behind a path (a folder holds four files). */
function filesBehind(paths: string[]): string[] {
  return paths.flatMap((p) =>
    /\.[A-Za-z0-9]+$/.test(p)
      ? [p]
      : ["School gate 2025-04-14 08.05.12.m4a", "Recording_20250419_171500.wav", "Voicemail from Alex.mp3", "Soccer pickup.m4a"].map((n) => `${p}/${n}`),
  );
}

function fromFile(path: string, tz: string): MockRecording | "not-audio" {
  const name = path.split(/[\\/]/).pop() ?? path;
  const ext = name.toLowerCase().split(".").pop() ?? "";
  if (!["m4a", "mp3", "wav", "aac", "caf", "aiff", "aif", "flac", "opus", "ogg", "qta"].includes(ext)) return "not-audio";
  const title = name.replace(/\.[^.]+$/, "");
  if (name === "Soccer pickup.m4a") {
    // Same bytes as the recording already in the sample case.
    return { ...seedRecordings()[0], sources: [`File added: ${name}`] } as MockRecording;
  }
  const byName = /(\d{4})-?(\d{2})-?(\d{2})[ _](\d{2})[.\-:]?(\d{2})[.\-:]?(\d{2})/.exec(name);
  let utc: string | null = null;
  let source: TimeSourceView = "FileDate";
  if (byName) {
    // Read as case time; the mock's case zone is US Central (UTC-5 in spring).
    const [, y, mo, d, h, mi, s] = byName;
    utc = new Date(Date.UTC(Number(y), Number(mo) - 1, Number(d), Number(h) + (tz === "UTC" ? 0 : 5), Number(mi), Number(s))).toISOString().replace(/\.\d{3}Z$/, "Z");
    source = "FileName";
  } else {
    utc = "2026-11-30T19:04:00Z";
  }
  const minutes = ext === "wav" ? 3 : name.startsWith("Voicemail") ? 1.5 : 11;
  return {
    summary: summary({ id: `rec-${hex(name).slice(0, 10)}`, title, file: name, origin: "File", utc, source, minutes }),
    turns: [],
    voices: [],
    decisions: new Map(),
    sources: [`File added: ${name}`],
    script: name.startsWith("Voicemail") ? [{ voice: 1, text: "Hi, it's me. I'll be late for the exchange on Friday. Call me back." }] : PICKUP,
  };
}

/** A silent 8 kHz 8-bit WAV of `ms` (the mock's stand-in for real sound). */
export function silentWav(ms: number): ArrayBuffer {
  const rate = 8000;
  const n = Math.max(1, Math.round((ms / 1000) * rate));
  const buf = new ArrayBuffer(44 + n);
  const dv = new DataView(buf);
  const str = (o: number, s: string) => [...s].forEach((c, i) => dv.setUint8(o + i, c.charCodeAt(0)));
  str(0, "RIFF");
  dv.setUint32(4, 36 + n, true);
  str(8, "WAVE");
  str(12, "fmt ");
  dv.setUint32(16, 16, true);
  dv.setUint16(20, 1, true);
  dv.setUint16(22, 1, true);
  dv.setUint32(24, rate, true);
  dv.setUint32(28, rate, true);
  dv.setUint16(32, 1, true);
  dv.setUint16(34, 8, true);
  str(36, "data");
  dv.setUint32(40, n, true);
  new Uint8Array(buf, 44).fill(128);
  return buf;
}

function apiErr(code: ApiError["code"], message: string): ApiError {
  return { code, message };
}

/** The recordings handlers and the helpers the rest of the mock uses. */
export function createMockRecordings(opts: {
  params: URLSearchParams;
  emit: Emit;
  newJob: () => string;
  isCancelled: (job: string) => boolean;
  vault: () => RecordingsVault;
  /** "My iPhone" sessions hold Voice Memos. */
  sessionHasMemos: (session: string) => boolean | null;
  speechPresent: () => boolean;
  tz: () => string;
  busy: () => string | null;
  timeScale: number;
}) {
  const byCase = new Map<string, MockRecording[]>();
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms * opts.timeScale));
  const seedOff = opts.params.get("recordings") === "none";

  const list = (path?: string): MockRecording[] => {
    const p = path ?? opts.vault().path;
    let l = byCase.get(p);
    if (!l) {
      l = p.endsWith("Example custody case") && !seedOff ? seedRecordings() : [];
      byCase.set(p, l);
    }
    return l;
  };
  const find = (id: string): MockRecording => {
    const r = list().find((x) => x.summary.id === id);
    if (!r) throw apiErr("NotFound", "That recording is not in this case.");
    return r;
  };
  const changed = () => {
    opts.vault().sorted = null;
  };

  const peopleOff = opts.params.get("people") === "none";
  /** People she named by typing, per case. */
  const typedByCase = new Map<string, PersonChoice[]>();
  let typedSeq = 0;
  const typed = (): PersonChoice[] => {
    const p = opts.vault().path;
    let l = typedByCase.get(p);
    if (!l) {
      l = [];
      typedByCase.set(p, l);
    }
    return l;
  };
  /** Typed people first (by name), then the message people, most messages first. */
  const people = (): PersonChoice[] => {
    const v = opts.vault();
    const counts = new Map<string, number>();
    for (const m of v.data.messages) if (m.sender && !m.is_from_me) counts.set(m.sender, (counts.get(m.sender) ?? 0) + 1);
    const handles = peopleOff
      ? []
      : v.data.handles
          .filter((h) => h.display_name && !h.key.includes("@s.whatsapp.net"))
          .map((h) => ({ handle_key: h.key, name: h.display_name ?? h.raw, messages: counts.get(h.key) ?? 0, typed: false }))
          .sort((a, b) => b.messages - a.messages);
    return [...[...typed()].sort((a, b) => a.name.localeCompare(b.name)), ...handles].map((p) => ({ ...p, recordings: onRecordings(p.handle_key) }));
  };
  /** On how many recordings a voice is decided as this person. */
  const onRecordings = (key: string): number =>
    list().filter((r) => [...r.decisions.values()].some((d) => typeof d.choice === "object" && "Person" in d.choice && d.choice.Person.handle_key === key)).length;
  const viewOf = (c: SpeakerChoiceInput): SpeakerChoiceView => {
    if (c === "Me" || c === "NotSure") return c;
    if ("Person" in c) {
      const p = people().find((x) => x.handle_key === c.Person.handle_key);
      return { Person: { handle_key: c.Person.handle_key, name: p?.name ?? c.Person.handle_key } };
    }
    return { SomeoneElse: { name: c.SomeoneElse.name?.trim() || null } };
  };
  /** Earlier confirmations suggest names for voices that look alike (mock rule: by voice number). */
  const suggestion = (r: MockRecording, voice: number): SpeakerSuggestion | null => {
    if (r.decisions.has(voice)) return null;
    const others = list().filter((x) => x !== r);
    const confirmed = (pred: (c: SpeakerChoiceView) => boolean) => others.some((x) => [...x.decisions.values()].some((d) => pred(d.choice)));
    if (voice === 1 && (r.suggestMe || confirmed((c) => c === "Me"))) return { choice: "Me", words: "Looks like you. Right?" };
    // A person she named by typing, confirmed in another recording, is suggested for voice 2.
    for (const p of typed()) {
      if (voice === 2 && confirmed((c) => typeof c === "object" && "Person" in c && c.Person.handle_key === p.handle_key)) {
        return { choice: { Person: { handle_key: p.handle_key, name: p.name } }, words: `Looks like ${p.name}. Right?` };
      }
    }
    if (!peopleOff && voice === 2 && confirmed((c) => typeof c === "object" && "Person" in c && c.Person.handle_key === ALEX)) {
      return { choice: { Person: { handle_key: ALEX, name: "Alex Example" } }, words: "Looks like Alex Example. Right?" };
    }
    return null;
  };
  const label = (r: MockRecording, voice: number): string => {
    const d = r.decisions.get(voice);
    return d && d.choice !== "NotSure" ? choiceLabel(d.choice) : `Voice ${voice}`;
  };
  const card = (r: MockRecording): SpeakerCard => {
    r.summary = withState(r);
    const voices: VoiceView[] = [...r.voices]
      .sort((a, b) => b.speech_ms - a.speech_ms)
      .map((v) => ({
        voice: v.voice,
        label: label(r, v.voice),
        speech_ms: v.speech_ms,
        clips: v.clips,
        decision: r.decisions.get(v.voice)?.choice ?? null,
        suggestion: suggestion(r, v.voice),
      }));
    return {
      recording: r.summary,
      voices,
      people: people().slice(0, typed().length + 6),
      all_decided: voices.length > 0 && voices.every((v) => v.decision !== null),
      separated: r.voices.length > 1,
    };
  };
  const detail = (r: MockRecording): RecordingDetail => {
    const turns: TurnView[] = r.turns.map((t) => {
      const d = r.decisions.get(t.voice);
      const confirmed = !!d && d.choice !== "NotSure";
      return { ...t, label: confirmed ? label(r, t.voice) : `Voice ${t.voice} (not confirmed)`, confirmed };
    });
    return {
      summary: r.summary,
      sources: r.sources,
      transcript:
        r.turns.length > 0
          ? {
              text: r.turns.map((t) => t.text).join(" "),
              language: "en",
              segments: r.turns.map((t) => ({ start_ms: t.start_ms, end_ms: t.end_ms, text: t.text })),
              incomplete: false,
              notice: transcriptNotice(false),
            }
          : null,
      turns,
      exhibit_line: RECORDING_EXHIBIT_LINE,
      speakers: r.voices.length > 0 ? card(r) : null,
    };
  };

  /** Copies chosen Voice Memos as part of `import_start` (after the messages). */
  const importMemos = async (
    job: string,
    keys: string[],
    progress: (p: ImportProgress) => void,
  ): Promise<RecordingImportSummary> => {
    const memos = backupMemos().filter((m) => keys.includes(m.key));
    const have = new Set(list().map((r) => r.summary.sha256));
    let added = 0;
    for (let i = 0; i < memos.length; i += 1) {
      await sleep(350);
      progress({ job, stage: "CopyingRecordings", done: i + 1, total: memos.length, message: `Copying Voice Memos: ${i + 1} of ${memos.length}` });
      const m = memos[i];
      if (!m || have.has(m.rec.summary.sha256)) continue;
      list().push(m.rec);
      added += 1;
    }
    changed();
    return { added, already_present: memos.length - added, listed_not_in_backup: 1 };
  };

  const handlers = {
    async source_recordings({ session }: Commands["source_recordings"]["args"]) {
      await sleep(250);
      const memos = opts.sessionHasMemos(session);
      if (memos === null) throw apiErr("NotFound", "That source was closed. Please choose it again.");
      if (!memos) {
        return { found: [], listed_not_in_backup: 0, empty_note: "No Voice Memos recordings are in this phone backup." };
      }
      const have = new Set(list().map((r) => r.summary.sha256));
      const found: FoundRecording[] = backupMemos().map((m) => ({
        key: m.key,
        title: m.rec.summary.title,
        recorded_utc: m.rec.summary.recorded_utc,
        duration_ms: m.rec.summary.duration_ms,
        size_bytes: m.rec.summary.size_bytes,
        recently_deleted: false,
        already_in_case: have.has(m.rec.summary.sha256),
      }));
      return { found, listed_not_in_backup: 1, empty_note: null };
    },
    async recordings_add({ paths }: Commands["recordings_add"]["args"]) {
      opts.vault();
      if (paths.length === 0) throw apiErr("InvalidInput", "Choose at least one recording.");
      const words = opts.busy();
      if (words) throw apiErr("Busy", words);
      const job = opts.newJob();
      const files = filesBehind(paths);
      void (async () => {
        const added: RecordingSummary[] = [];
        const skipped: Array<{ path: string; reason: string }> = [];
        let already = 0;
        for (let i = 0; i < files.length; i += 1) {
          if (opts.isCancelled(job)) {
            opts.emit("recordings-add-done", { job, added: [], already_present: 0, skipped: [], needs_time_check: 0, error: apiErr("Cancelled", "Stopped. Recordings already copied were not saved.") });
            return;
          }
          const path = files[i] ?? "";
          const name = path.split(/[\\/]/).pop() ?? path;
          opts.emit("recordings-add-progress", { job, done: i, total: files.length, current: name });
          await sleep(600);
          const rec = fromFile(path, opts.tz());
          if (rec === "not-audio") {
            skipped.push({ path, reason: `${name} could not be read as a recording.` });
            continue;
          }
          if (list().some((r) => r.summary.sha256 === rec.summary.sha256)) {
            already += 1;
            continue;
          }
          list().push(rec);
          added.push(rec.summary);
        }
        opts.emit("recordings-add-progress", { job, done: files.length, total: files.length, current: null });
        changed();
        opts.emit("recordings-add-done", {
          job,
          added,
          already_present: already,
          skipped,
          needs_time_check: added.filter((a) => a.needs_time_check).length,
          error: null,
        });
      })();
      return { job };
    },
    async recordings_list() {
      return list().map((r) => (withState(r)));
    },
    async recording_get({ id }: Commands["recording_get"]["args"]) {
      await sleep(80);
      return detail(find(id));
    },
    async recording_set_time({ id, recorded_utc, confirm }: Commands["recording_set_time"]["args"]) {
      const r = find(id);
      if (recorded_utc !== null && Number.isNaN(Date.parse(recorded_utc))) throw apiErr("InvalidInput", "That time was not understood.");
      const s = r.summary;
      if (recorded_utc !== null) {
        r.summary = { ...s, recorded_utc, time_set_by_user: true, time_confirmed: false, needs_time_check: false };
      } else if (confirm) {
        r.summary = { ...s, recorded_utc: s.as_read_utc, time_set_by_user: false, time_confirmed: true, needs_time_check: false };
      } else {
        const needs = s.time_source === "FileDate" || s.time_source === "Unknown";
        r.summary = { ...s, recorded_utc: s.as_read_utc, time_set_by_user: false, time_confirmed: false, needs_time_check: needs };
      }
      changed();
      return r.summary;
    },
    async recording_playback({ id }: Commands["recording_playback"]["args"]) {
      const r = find(id);
      return { mode: "Windows" as const, mime: "audio/wav", duration_ms: r.summary.duration_ms, window_ms: 300_000 };
    },
    async recording_audio({ id, window }: Commands["recording_audio"]["args"]) {
      const r = find(id);
      const total = r.summary.duration_ms ?? 60_000;
      const start = window * 300_000;
      if (start >= total) throw apiErr("InvalidInput", "That part of the recording is past its end.");
      return silentWav(Math.min(300_000, total - start));
    },
    async recordings_listen({ ids }: Commands["recordings_listen"]["args"]) {
      opts.vault();
      const words = opts.busy();
      if (words) throw apiErr("Busy", words);
      if (!opts.speechPresent()) {
        throw apiErr("ModelMissing", "The speech files are not on this computer yet. Press Listen on the recording to get them first.");
      }
      const todo = ids ? list().filter((r) => ids.includes(r.summary.id)) : list().filter((r) => ["NotListened", "Failed"].includes(stateOf(r)));
      const job = opts.newJob();
      const failSecond = opts.params.get("listen") === "fail";
      void (async () => {
        let separated = 0;
        const failed: Array<{ recording_id: string; title: string; reason: string }> = [];
        const per = Math.max(600, Math.round(10_000 / Math.max(1, todo.length) / 2));
        for (let i = 0; i < todo.length; i += 1) {
          const r = todo[i];
          if (!r) continue;
          for (const phase of ["Listening", "Separating"] as const) {
            if (opts.isCancelled(job)) {
              opts.emit("recordings-listen-done", { job, listened: i, separated, awaiting_names: 0, failed, error: apiErr("Cancelled", "Stopped. Recordings already listened to are kept.") });
              return;
            }
            const leftMin = Math.max(1, Math.round(((todo.length - i) * per * 2) / 60_000));
            opts.emit("recordings-listen-progress", { job, index: i + 1, total: todo.length, title: r.summary.title, phase, minutes_left: [leftMin, leftMin + 1] });
            await sleep(per);
          }
          if (failSecond && i === 1) {
            failed.push({ recording_id: r.summary.id, title: r.summary.title, reason: "Part of the file could not be read." });
            r.summary = { ...r.summary, state: "Failed" };
            continue;
          }
          r.decisions.clear();
          r.summary = { ...r.summary, state: "NotListened" };
          listened(r);
          if (r.voices.length > 1) separated += 1;
        }
        changed();
        opts.emit("recordings-listen-done", {
          job,
          listened: todo.length - failed.length,
          separated,
          awaiting_names: list().filter((r) => stateOf(r) === "NeedsNames").length,
          failed,
          error: null,
        });
      })();
      return { job };
    },
    async speakers_pending() {
      return list()
        .filter((r) => stateOf(r) === "NeedsNames")
        .sort((a, b) => (b.summary.recorded_utc ?? "").localeCompare(a.summary.recorded_utc ?? ""))
        .map(card);
    },
    async speaker_card({ recording_id }: Commands["speaker_card"]["args"]) {
      return card(find(recording_id));
    },
    async speaker_decide({ recording_id, voice, choice, via_suggestion }: Commands["speaker_decide"]["args"]) {
      const r = find(recording_id);
      if (!r.voices.some((v) => v.voice === voice)) throw apiErr("NotFound", "That voice is not in this recording.");
      if (choice === null) r.decisions.delete(voice);
      else r.decisions.set(voice, { choice: viewOf(choice), via: via_suggestion });
      changed();
      return card(r);
    },
    async speaker_name_person({ recording_id, voice, name }: Commands["speaker_name_person"]["args"]) {
      await sleep(150);
      const r = find(recording_id);
      const problem = personNameProblem(name);
      if (problem) throw apiErr("InvalidInput", problem);
      const same = personNamed(people(), name);
      if (same) return { card: card(r), existing: same };
      if (!r.voices.some((v) => v.voice === voice)) throw apiErr("NotFound", "That voice is not in this recording any more. Open the recording again.");
      typedSeq += 1;
      const p: PersonChoice = { handle_key: `person-mock-${typedSeq}`, name: tidyPersonName(name), messages: 0, typed: true };
      typed().push(p);
      r.decisions.set(voice, { choice: { Person: { handle_key: p.handle_key, name: p.name } }, via: false });
      changed();
      return { card: card(r), existing: null };
    },
    async person_remove({ recording_id, handle_key }: Commands["person_remove"]["args"]) {
      await sleep(80);
      const r = find(recording_id);
      const l = typed();
      const i = l.findIndex((x) => x.handle_key === handle_key);
      if (i < 0) throw apiErr("InvalidInput", "This name comes from your messages, so it stays in your case.");
      if (onRecordings(handle_key) > 0) throw apiErr("InvalidInput", `${l[i]?.name ?? "They"} is named on a recording, so they stay in this case.`);
      l.splice(i, 1);
      changed();
      return card(r);
    },
    async person_rename({ handle_key, name }: Commands["person_rename"]["args"]) {
      await sleep(100);
      const p = typed().find((x) => x.handle_key === handle_key);
      if (!p) throw apiErr("InvalidInput", "This name comes from your messages, so it can't be changed here.");
      const problem = personNameProblem(name);
      if (problem) throw apiErr("InvalidInput", problem);
      const other = people().find((x) => x.handle_key !== handle_key && samePersonName(x.name, name));
      if (other) {
        const next = other.typed
          ? `To use ${other.name} for this voice, press Change and choose ${other.name} instead.`
          : `That ${other.name} is from your messages. To use them for this voice, press Change and choose ${other.name} instead.`;
        throw apiErr("InvalidInput", `${other.name} is already in this case. ${next}`);
      }
      p.name = tidyPersonName(name);
      for (const r of list()) {
        for (const d of r.decisions.values()) {
          if (typeof d.choice === "object" && "Person" in d.choice && d.choice.Person.handle_key === handle_key) {
            d.choice = { Person: { handle_key, name: p.name } };
          }
        }
      }
      changed();
      return { ...p };
    },
  };

  return {
    handlers,
    importMemos,
    /** Recordings of the open case, in the summary shape (timeline, overview). */
    summaries: (path?: string): RecordingSummary[] => list(path).map((r) => (withState(r))),
    /** Does a recording's title or transcript match the search? */
    matches: (id: string, query: string): { title: boolean; transcript: boolean } => {
      const r = list().find((x) => x.summary.id === id);
      if (!r) return { title: false, transcript: false };
      return {
        title: searchMatches(query, `${r.summary.title} ${r.summary.file_name}`, []),
        transcript: r.turns.length > 0 && searchMatches(query, r.turns.map((t) => t.text).join(" "), []),
      };
    },
    /**
     * Ask sources from recordings (RECORDINGS.md 5.1): the first turn of the other voice in
     * each listened recording, confirmed or not.
     */
    askSources: (): Array<Omit<AnswerSource, "label">> => {
      const out: Array<Omit<AnswerSource, "label">> = [];
      for (const r of list()) {
        const t = r.turns.find((x) => x.voice === 2);
        if (!t) continue;
        const d = r.decisions.get(t.voice);
        const confirmed = !!d && d.choice !== "NotSure";
        out.push({
          item_id: `${r.summary.id}@${t.start_ms}-${t.end_ms}`,
          kind: "recording",
          when_utc: r.summary.recorded_utc ? new Date(Date.parse(r.summary.recorded_utc) + t.start_ms).toISOString() : null,
          who: confirmed ? label(r, t.voice) : `Voice ${t.voice} (not confirmed)`,
          excerpt: t.text,
          recording_id: r.summary.id,
          offset_ms: t.start_ms,
          speaker_confirmed: confirmed,
          time_unchecked: r.summary.needs_time_check && !r.summary.time_confirmed && !r.summary.time_set_by_user,
        });
      }
      return out;
    },
    /** What tonight would listen to (OvernightCounts, RECORDINGS.md 5.2). */
    overnight: () => {
      const todo = list().filter((r) => stateOf(r) === "NotListened");
      const minutes = Math.ceil(todo.reduce((a, r) => a + (r.summary.duration_ms ?? 0), 0) / 60_000);
      return {
        recordings: list().length,
        recordings_to_listen: todo.length,
        recording_minutes: minutes,
        separate_minutes: opts.speechPresent() ? minutes : 0,
        recordings_relisten_named: 0,
      };
    },
    /** `MorningReview.recordings` (null when the case has none). */
    review: (): ReviewRecordings | null => {
      const all = list();
      if (all.length === 0) return null;
      const ref = (r: MockRecording) => ({ id: r.summary.id, title: r.summary.title, shown_utc: r.summary.recorded_utc, duration_ms: r.summary.duration_ms });
      return {
        listened: all.filter((r) => r.turns.length > 0).length,
        awaiting_names: all.filter((r) => stateOf(r) === "NeedsNames").map(ref),
        failed: all.filter((r) => stateOf(r) === "Failed").map(ref),
      };
    },
    counts: () => {
      const s = list().map(stateOf);
      return {
        recordings: s.length,
        recordings_listened: s.filter((x) => x === "Listened" || x === "NeedsNames" || x === "Named").length,
        recordings_awaiting_names: s.filter((x) => x === "NeedsNames").length,
      };
    },
  };
}
