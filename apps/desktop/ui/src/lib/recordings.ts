/**
 * Recorded conversations (docs/RECORDINGS.md): her words, and the small rules every screen
 * shares. Pure functions, tested in recordings.test.tsx. Her words only (GUIDED-FLOW 2):
 * "recording", "tell the voices apart", "fingerprint"; never the engine's words.
 */
import type {
  ListenFailure,
  PersonChoice,
  RecordingState,
  RecordingSummary,
  RecordingsAddDone,
  SpeakerChoiceInput,
  SpeakerChoiceView,
  TimeSourceView,
  VoiceView,
} from "../ipc-types.ts";
import { formatCount, formatTime, plural } from "./format.ts";

/** The consent note (section 1.1): one string for every place it shows. Small, never blocking. */
export const CONSENT_NOTE =
  "Some states require everyone in a conversation to agree to being recorded. Ask a lawyer or legal aid office before you use or share a recording.";

/** When every voice is named and none is her: one plain line, never blocking, no legal words. */
export const NOT_HER_VOICE_LINE = "You are not one of the voices in this recording. Ask a lawyer before you use or share it.";

/** Every voice decided and none is "Me" or "Not sure": she is not one of the voices. */
export function notHerVoice(voices: Array<{ decision: SpeakerChoiceView | null }>): boolean {
  return voices.length > 0 && voices.every((v) => v.decision !== null && v.decision !== "Me" && v.decision !== "NotSure");
}

/** Above every transcript and in the exhibit (section 1.5, 5.3). */
export const RECORDING_EXHIBIT_LINE = "Machine-made transcript and speaker labels: check them against the audio.";

/** What her labels are, once every voice has a choice (section 1.4). */
export const LABELS_DONE_LINE = "Done. Voice labels are machine-separated, confirmed by you.";

/** The audio files "Add recording files" accepts (section 1.1), without dots. */
export const RECORDING_EXTENSIONS = ["m4a", "mp3", "wav", "aac", "caf", "aiff", "aif", "flac", "opus", "ogg", "qta"] as const;

/** The step 1 label (section 1.1). */
export const STEP1_LABEL = "Bring in your messages and recordings";

/** `time_source_words` (section 1.5), the same words the PDF and the list of events use. */
export const TIME_SOURCE_WORDS: Record<TimeSourceView, string> = {
  VoiceMemos: "Time from Voice Memos",
  FileHeader: "Time from the recording file",
  FileTag: "Time from the file's details",
  FileName: "Time read from the file name",
  FileDate: "Time from the file's date on this computer",
  Unknown: "No recorded time",
};

/** "42 min", "1 h 5 min", "45 s", or "Length not known yet". */
export function formatLength(ms: number | null): string {
  if (ms === null) return "Length not known yet";
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s} s`;
  const min = Math.round(s / 60);
  if (min < 60) return `${min} min`;
  const h = Math.floor(min / 60);
  const m = min % 60;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

/** A place inside a recording: "12:04", or "1:02:03" past an hour. */
export function formatOffset(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** "March 14, 2025, 6:02 PM" in the case zone (section 1.5 uses the long month). */
export function formatRecordedTime(utc: string, tz: string): string {
  return `${formatLongDate(utc, tz)}, ${formatTime(utc, tz)}`;
}

/**
 * The time-source line under a recording's time (section 1.5): where the time came from, and
 * ": check it" with the Edit link while it is not checked.
 */
export function timeSourceLine(r: RecordingSummary, tz: string): { text: string; check: boolean } {
  if (r.time_set_by_user) {
    const was = r.as_read_utc ? ` The file said ${formatRecordedTime(r.as_read_utc, tz)}.` : " The file had no time.";
    return { text: `Time set by you.${was}`, check: false };
  }
  const words = r.time_source_words || TIME_SOURCE_WORDS[r.time_source];
  if (r.time_confirmed) return { text: `${words}, confirmed by you.`, check: false };
  if (!r.needs_time_check) return { text: words, check: false };
  // Two sources disagree: name the other one (the backend keeps it in time_note).
  const other = r.time_note && r.time_note !== words ? `. ${r.time_note.replace(/\.$/, "")}` : "";
  return { text: `${words}${other}: check it`, check: true };
}

/** One line for where a recording stands (timeline item, lists). */
export function recordingStateWords(s: RecordingState): string {
  return {
    NotListened: "Not listened to yet",
    Listening: "Being listened to now",
    Listened: "Listened to",
    NeedsNames: "Who is speaking? needed",
    Named: "Listened to, voices named",
    Failed: "Could not be listened to",
    TooLong: "Too long to listen to",
  }[s];
}

/** "Voice Memos" or "Added from a file". */
export function originWords(r: Pick<RecordingSummary, "origin">): string {
  return r.origin === "VoiceMemos" ? "Voice Memos" : "Added from a file";
}

/** A turn's id: `<recording id>@<start_ms>-<end_ms>` (section 5.2, "Turn ids"). */
export function turnId(recordingId: string, startMs: number, endMs: number): string {
  return `${recordingId}@${startMs}-${endMs}`;
}

/** Splits a turn id; null for anything else (a message GUID, a document id). */
export function parseTurnId(id: string): { recordingId: string; startMs: number; endMs: number } | null {
  const m = /^(rec-[^@]+)@(\d+)-(\d+)$/.exec(id);
  if (!m) return null;
  return { recordingId: m[1] ?? "", startMs: Number(m[2]), endMs: Number(m[3]) };
}

/** "You", "Alex Example", "Someone else: Coach Taylor", "Someone else", "Not sure". */
export function choiceLabel(c: SpeakerChoiceView): string {
  if (c === "Me") return "You";
  if (c === "NotSure") return "Not sure";
  if ("Person" in c) return c.Person.name;
  return c.SomeoneElse.name ? `Someone else: ${c.SomeoneElse.name}` : "Someone else";
}

/** What `speaker_decide` takes for a shown choice. */
export function choiceInput(c: SpeakerChoiceView): SpeakerChoiceInput {
  if (c === "Me" || c === "NotSure") return c;
  if ("Person" in c) return { Person: { handle_key: c.Person.handle_key } };
  return { SomeoneElse: { name: c.SomeoneElse.name } };
}

/** True when two choices name the same person. */
export function sameChoice(a: SpeakerChoiceView | null, b: SpeakerChoiceInput | SpeakerChoiceView | null): boolean {
  if (a === null || b === null) return a === b;
  if (typeof a === "string" || typeof b === "string") return a === b;
  if ("Person" in a && "Person" in b) return a.Person.handle_key === b.Person.handle_key;
  if ("SomeoneElse" in a && "SomeoneElse" in b) return (a.SomeoneElse.name ?? "") === (b.SomeoneElse.name ?? "");
  return false;
}

// ---------------------------------------------------------------------------
// "A person in the case...": a person she names by typing (contract change 2026-12-03)
// ---------------------------------------------------------------------------

/** The longest name she can type (same as `vault_core::PERSON_NAME_MAX_CHARS`). */
export const PERSON_NAME_MAX = 80;
/** Message-handle people shown as their own buttons; the rest are in "A person in the case...". */
export const PEOPLE_SHOWN = 3;
/** Under the name field: what adding a person does. */
export const PERSON_ADD_NOTE = "They become a choice on every recording in this case.";

/** Zero-width non-joiner and joiner: they shape letters in some scripts (Persian), so they stay inside a word. */
const JOINERS = /^[\u200C\u200D]+|[\u200C\u200D]+$/gu;

/**
 * The name as it will be kept (as the vault does): spaces trimmed, runs of spaces made one,
 * invisible format characters dropped (a pasted contact name is often wrapped in direction
 * isolates, which would make a twin of a name already in the case).
 */
export function tidyPersonName(name: string): string {
  return name
    .split(/[\s\p{Cc}]+/u)
    .map((w) => w.replace(/(?![\u200C\u200D])\p{Cf}/gu, "").replace(JOINERS, ""))
    .filter((w) => w.length > 0)
    .join(" ");
}

/**
 * Words that label a person (the same lists as `case_assistant::labels`, kept equal by a test).
 * A label typed as a name would print as the speaker in exhibits and make Ask and Patterns drop
 * every line about that person.
 */
export const LABEL_WORDS = [
  "liar", "liars", "unfit", "crazy", "insane", "psycho", "psychotic", "toxic", "deadbeat", "deadbeats",
  "unstable", "controlling", "dangerous", "evil", "monster", "unhinged", "deranged", "irresponsible",
  "negligent", "hostile", "violent", "bully", "bullies", "bullied", "bullying",
];
export const LABEL_STEMS = [
  "abus", "harass", "neglect", "alienat", "gaslight", "narcissis", "manipulat", "psychopath", "sociopath", "stalker", "aggress",
];
export const LABEL_PHRASES = ["bad parent", "bad mother", "bad father", "bad mom", "bad dad"];
/** Her words when a typed name is a label. */
export const NAME_IS_A_LABEL = "Type their name, not a description of them. For example, Alex Example.";

/** True when a typed name is a label instead of a name ("Narcissist", "My abusive ex"). */
export function nameLabelsAPerson(name: string): boolean {
  const words = name
    .replace(/['‘’`]/gu, "")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .toLowerCase()
    .trim()
    .split(/\s+/u)
    .filter((w) => w.length > 0);
  if (words.some((w) => LABEL_WORDS.includes(w) || LABEL_STEMS.some((s) => w.startsWith(s)))) return true;
  const padded = ` ${words.join(" ")} `;
  return LABEL_PHRASES.some((p) => padded.includes(` ${p} `));
}

/** Why a typed name cannot be used, in her words (the vault's own words), or null. */
export function personNameProblem(name: string): string | null {
  const tidy = tidyPersonName(name);
  if (tidy === "") return "Type the person's name.";
  if ([...tidy].length > PERSON_NAME_MAX) return "That name is too long. Use 80 letters or fewer.";
  const lower = tidy.toLowerCase();
  if (["me", "you", "i", "myself", "me myself"].includes(lower)) return "For your own voice, choose Me.";
  const first = lower.split(" ")[0] ?? "";
  if (
    !/\p{L}/u.test(tidy) ||
    first === "voice" ||
    first === "voices" ||
    lower.startsWith("someone") ||
    lower.startsWith("not sure") ||
    lower === "unknown" ||
    /[[\]]/.test(tidy)
  ) {
    return "Type the person's name, for example Alex Example.";
  }
  if (nameLabelsAPerson(tidy)) return NAME_IS_A_LABEL;
  return null;
}

/** True when two names are the same person's name as she would read them (case and spaces ignored). */
export function samePersonName(a: string, b: string): boolean {
  const x = tidyPersonName(a).toLowerCase();
  return x !== "" && x === tidyPersonName(b).toLowerCase();
}

/** Someone already in the case with this name (never make a twin). */
export function personNamed(people: PersonChoice[], name: string): PersonChoice | null {
  return people.find((p) => samePersonName(p.name, name)) ?? null;
}

/**
 * Someone already in the case whose name shares a whole word with the typed name ("Alex" and
 * "Alex Example", "Alex Exmaple" and "Alex Example"), when no one has exactly that name: the
 * card asks "Is this Alex Example?" above Add, and Add stays.
 */
export function nearPerson(people: PersonChoice[], name: string): PersonChoice | null {
  if (personNamed(people, name)) return null;
  const words = (n: string) => tidyPersonName(n).toLowerCase().split(" ").filter((w) => [...w].length >= 2);
  const typed = new Set(words(name));
  if (typed.size === 0) return null;
  return people.find((p) => words(p.name).some((w) => typed.has(w))) ?? null;
}

/**
 * A person's button: their name, with "(you typed)" or "(messages)" when a person she typed and
 * a person from her messages have the same name (never merged), so the two can be told apart.
 */
export function personButtonLabel(p: PersonChoice, people: PersonChoice[]): string {
  const twin = people.some((o) => o.handle_key !== p.handle_key && !!o.typed !== !!p.typed && samePersonName(o.name, p.name));
  if (!twin) return p.name;
  return `${p.name} ${p.typed ? "(you typed)" : "(messages)"}`;
}

/** Under "Fix the name": what a new name changes. */
export function fixNameNote(recordings: number): string {
  const n = Math.max(1, recordings);
  return `The new name shows on ${n === 1 ? "1 recording" : `all ${formatCount(n)} recordings`} with this person, and in exhibits you make from now on.`;
}

/**
 * The people shown as one-tap buttons: every person she named herself (few, and made for these
 * recordings), then the 3 the case holds the most messages with. The rest are listed inside
 * "A person in the case...".
 */
export function peopleOnCard(people: PersonChoice[]): { buttons: PersonChoice[]; more: PersonChoice[] } {
  const typed = people.filter((p) => p.typed);
  const handles = people.filter((p) => !p.typed);
  return { buttons: [...typed, ...handles.slice(0, PEOPLE_SHOWN)], more: handles.slice(PEOPLE_SHOWN) };
}

/** The add button: "Use Alex Example" for someone already in the case, else "Add <name>". */
export function addPersonLabel(people: PersonChoice[], name: string): string {
  const same = personNamed(people, name);
  if (same) return `Use ${same.name}`;
  const tidy = tidyPersonName(name);
  return tidy ? `Add ${tidy}` : "Add";
}

/** The voices shown before "Show N more voices": the 4 who speak most (section 1.4). */
export const VOICES_FIRST_SHOWN = 4;
export function voicesShown(voices: VoiceView[], all: boolean): { shown: VoiceView[]; hidden: number } {
  const bySpeech = [...voices].sort((a, b) => b.speech_ms - a.speech_ms || a.voice - b.voice);
  if (all || bySpeech.length <= VOICES_FIRST_SHOWN) return { shown: bySpeech, hidden: 0 };
  return { shown: bySpeech.slice(0, VOICES_FIRST_SHOWN), hidden: bySpeech.length - VOICES_FIRST_SHOWN };
}

/** A clip counts as heard once it played to its end or for at least 3 seconds (section 1.4). */
export const HEARD_MS = 3_000;
export function clipHeard(playedMs: number, clipMs: number): boolean {
  return playedMs >= Math.min(HEARD_MS, Math.max(0, clipMs - 50));
}

/**
 * The suggestion's Yes button (section 1.4): "Play to check" (plays the clip) until that
 * voice's clip has played in this card, then "Yes, that's you" / "Yes, that's Alex Example".
 */
export function suggestionYes(v: VoiceView, heard: ReadonlySet<number>): { label: string; confirms: boolean } {
  if (!v.suggestion) return { label: "", confirms: false };
  if (!heard.has(v.voice)) return { label: "Play to check", confirms: false };
  const who = v.suggestion.choice === "Me" ? "you" : choiceLabel(v.suggestion.choice);
  return { label: `Yes, that's ${who}`, confirms: true };
}

/** "Who is speaking in Kitchen talk (March 14, 2025, 42 min)?" */
export function speakerCardTitle(r: RecordingSummary, tz: string): string {
  const when = r.recorded_utc ? formatLongDate(r.recorded_utc, tz) : null;
  const parts = [when, r.duration_ms !== null ? formatLength(r.duration_ms) : null].filter(Boolean);
  return `Who is speaking in ${r.title}${parts.length ? ` (${parts.join(", ")})` : ""}?`;
}

/** "March 14, 2025" in the case zone. */
export function formatLongDate(utc: string, tz: string): string {
  return new Intl.DateTimeFormat("en-US", { timeZone: tz, month: "long", day: "numeric", year: "numeric" }).format(new Date(utc));
}

/** "The computer heard 2 voices. Play each one and tell us who it is." */
export function speakerCardLede(voices: number): string {
  if (voices <= 1) return "The computer heard one voice. Play it and tell us who it is.";
  return `The computer heard ${voices} voices. Play each one and tell us who it is.`;
}

/** "Who is speaking? 3 recordings need you" (Case home, the listen card, the review). */
export function namesNeededLine(n: number): string {
  return `Who is speaking? ${n === 1 ? "1 recording needs you" : `${formatCount(n)} recordings need you`}`;
}

/**
 * Seconds of work per minute of sound, the same measured speeds as the overnight estimate
 * (crates/case-review/src/estimate.rs DEFAULT_SPEED: listening 11.25 s + telling voices apart
 * 9.915 s per audio minute), plus loading the speech files once.
 */
export const LISTEN_S_PER_MINUTE = 11.25 + 9.915;
export const LISTEN_LOAD_S = 3.45;

/** The before card of "Listen to them now" (section 1.2). */
export function listenBefore(recs: RecordingSummary[]): { willDo: string[]; extra: string | null; duration: { low_s: number; high_s: number } } {
  const ms = recs.reduce((a, r) => a + (r.duration_ms ?? 0), 0);
  const minutes = Math.max(1, Math.ceil(ms / 60_000));
  const named = recs.filter((r) => r.state === "Named" || r.state === "NeedsNames").length;
  // The overnight estimate's range, never a best case: [base x 1.1, base x 1.5].
  const base = LISTEN_LOAD_S + minutes * LISTEN_S_PER_MINUTE;
  return {
    willDo: [
      `Listen to ${plural(recs.length, "recording")} (${soundWords(ms)} of sound) and tell the voices apart`,
      "Write down what was said, marked as made by the computer",
    ],
    extra: relistenLine(named),
    duration: { low_s: Math.max(60, Math.round(base * 1.1)), high_s: Math.max(120, Math.round(base * 1.5)) },
  };
}

/** The line that warns her choices of who is speaking are cleared by listening again (section 1.2). */
export function relistenLine(named: number): string | null {
  if (named <= 0) return null;
  return `Listening again to ${plural(named, "recording")} clears your choices of who is speaking in ${named === 1 ? "it" : "them"}. You will be asked again.`;
}

/** "2 hours 10 minutes" of sound. */
export function soundWords(ms: number): string {
  const min = Math.round(ms / 60_000);
  if (min < 60) return plural(Math.max(1, min), "minute");
  const h = Math.floor(min / 60);
  const m = min % 60;
  return m === 0 ? plural(h, "hour") : `${plural(h, "hour")} ${plural(m, "minute")}`;
}

/** The after state of "Add recording files" (section 1.2). */
export function addDoneWords(d: RecordingsAddDone): { changes: string[]; timeCheck: string | null } {
  const added = d.added.length;
  const already = d.already_present > 0 ? ` (${d.already_present} ${d.already_present === 1 ? "was" : "were"} already in your case)` : "";
  const changes = [
    added > 0 ? `${plural(added, "recording")} added${already}.` : `Nothing new was added${already}.`,
  ];
  if (d.skipped.length > 0) changes.push(`${plural(d.skipped.length, "file")} could not be read as ${d.skipped.length === 1 ? "a recording" : "recordings"}: listed below.`);
  const n = d.needs_time_check;
  const timeCheck =
    n > 0 ? `${plural(n, "recording")} had no saved time, so we used the file's date on this computer: check the time` : null;
  return { changes, timeCheck };
}

/** "Listening to recording 3 of 6 (Kitchen talk, 42 min)" / "Telling the voices apart in recording 3 of 6". */
export function listenActivity(p: { index: number; total: number; title: string; phase: "Listening" | "Separating" }, durationMs: number | null): string {
  if (p.phase === "Separating") return `Telling the voices apart in recording ${p.index} of ${p.total}`;
  const len = durationMs !== null ? `, ${formatLength(durationMs)}` : "";
  return `Listening to recording ${p.index} of ${p.total} (${p.title}${len})`;
}

/** Three lines for each thing that can go wrong (section 1.3): what, safe, one button. */
export interface ThreeLines {
  what: string;
  safe: string;
  button: string;
}

export const NO_VOICE_MEMOS: ThreeLines = {
  what: "No Voice Memos recordings are in this phone backup.",
  safe: "Recordings kept in iCloud are not in the phone backup. Your case is safe.",
  button: "Add recording files",
};

/** How to get Voice Memos off the iPhone (the fold under NO_VOICE_MEMOS). */
export const VOICE_MEMOS_HOW_TO = [
  "On your iPhone, open Voice Memos and tap the recording.",
  "Tap the three dots, then Share, then Save to Files.",
  "Copy it to this computer, or email it to yourself and save the attachment.",
  "Then choose Add recording files here.",
];

/**
 * Recordings the phone lists whose sound is not in the backup. `rest` ends the second line:
 * "Everything else is listed above." in the picker, "Everything else came in." once copied,
 * nothing when no other recording was found.
 */
export function listedNotInBackup(n: number, rest: string | null = null): ThreeLines {
  return {
    what: `${plural(n, "recording is", "recordings are")} listed on the phone, but ${n === 1 ? "its" : "their"} sound is not in this backup.`,
    safe: `${n === 1 ? "It is" : "They are"} probably kept only in iCloud.${rest ? ` ${rest}` : ""}`,
    button: "Add recording files",
  };
}

/** The Voice Memos list in a backup could not be read (not the same as none on the phone). */
export const VOICE_MEMOS_UNREADABLE: ThreeLines & { next: string } = {
  what: "The Voice Memos list in this backup could not be read.",
  safe: "Nothing in your case was changed.",
  next: "Try opening the backup again, or add the recording files yourself.",
  button: "Add recording files",
};

export function notAudio(name: string): ThreeLines {
  return { what: `${name} could not be read as a recording.`, safe: "Your other recordings and your case are safe.", button: "Choose another file" };
}

export function listenFailed(f: Pick<ListenFailure, "title">): ThreeLines {
  return {
    what: `${f.title} could not be listened to.`,
    safe: "The recording itself is safe in your case and you can still play it.",
    button: "Try again",
  };
}

export const SPEAKER_FILES_MISSING: ThreeLines = {
  what: "The files that tell voices apart are not on this computer yet (36 MB).",
  safe: "Transcripts still work; voices are not separated until they are here.",
  button: "Get them",
};

export const TOO_LONG: ThreeLines = {
  what: "This recording is longer than 3 hours, so it cannot be listened to.",
  safe: "It is safe in your case; you can play it and put it in an exhibit.",
  button: "Play it",
};

/** Recordings the exhibit offers first: those inside the chosen dates (all when no dates). */
export function recordingsInDates(recs: RecordingSummary[], since: string | null, until: string | null): string[] {
  return recs
    .filter((r) => {
      if (!since && !until) return true;
      if (!r.recorded_utc) return false;
      return (!since || r.recorded_utc >= since) && (!until || r.recorded_utc <= until);
    })
    .map((r) => r.id);
}

/** A file size the way the exhibit option shows it ("about 48 MB"). */
export function audioSizeWords(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  if (mb < 1) return "under 1 MB";
  if (mb < 1024) return `about ${Math.round(mb)} MB`;
  return `about ${(mb / 1024).toFixed(1)} GB`;
}

/** A pattern or source item that comes from a recording: its title and place. */
export function turnPlace(title: string, startMs: number): string {
  return `${title}, ${formatOffset(startMs)}`;
}
