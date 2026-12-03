/**
 * Records helper: starter questions, answer parsing and the in-memory chat list.
 * Chats are never saved: they live in this module until the case locks.
 */
import { useSyncExternalStore } from "react";
import { api, runJob, type Unlisten } from "../api.ts";
import type { ApiError, AskRequest, AssistantAnswer } from "../ipc-types.ts";

/** The 8 starter questions from docs/AI-ASSISTANT.md section 5. `id` goes to the backend as `starter`. */
export const STARTERS: ReadonlyArray<{ id: string; text: string }> = [
  { id: "late_exchanges", text: "Make a timeline of missed or late exchanges" },
  { id: "school_medical", text: "What does the record show about who handled school and medical?" },
  { id: "schedule_changes", text: "List every schedule change and who asked for it" },
  { id: "communication", text: "How do we communicate? Tone, reply times, who starts threads" },
  { id: "other_side", text: "What might the other side point to in my records?" },
  { id: "gaps_3_months", text: "What is missing or unclear in the last 3 months?" },
  { id: "attorney_questions", text: "Draft questions to bring to my lawyer" },
  { id: "children_wellbeing", text: "Show anything about the children's health, safety or wellbeing" },
];

/** The safety block (AI-ASSISTANT.md section 5), shown when an answer has `safety: true`. */
export const SAFETY_LINES: readonly string[] = [
  "If you or your children are in danger right now, call 911.",
  "National Domestic Violence Hotline: 1-800-799-7233, or text START to 88788 (24 hours).",
  "Childhelp National Child Abuse Hotline: 1-800-422-4453.",
  "If you are thinking about hurting yourself, call or text 988.",
  "A local domestic violence advocate can help with a safety plan and with protective orders.",
];

/** A piece of one answer line. */
export type Inline = { t: "text"; text: string } | { t: "bold"; text: string } | { t: "src"; label: string };

/** One block of an answer. */
export type Block = { t: "heading"; text: string } | { t: "bullet"; parts: Inline[] } | { t: "para"; parts: Inline[] };

const LABEL_GROUP = /\[(S\d+(?:\s*[,;]\s*S\d+)*)\]/g;

/** Splits a line into text, **bold** and `[S#]` source labels (`[S1, S2]` gives two). */
export function parseInline(line: string): Inline[] {
  const out: Inline[] = [];
  const pushText = (text: string) => {
    if (!text) return;
    const bits = text.split(/\*\*(.+?)\*\*/g);
    bits.forEach((b, i) => {
      if (!b) return;
      out.push(i % 2 === 1 ? { t: "bold", text: b } : { t: "text", text: b });
    });
  };
  let last = 0;
  for (const m of line.matchAll(LABEL_GROUP)) {
    const at = m.index ?? 0;
    pushText(line.slice(last, at));
    for (const l of (m[1] ?? "").split(/[,;]/)) out.push({ t: "src", label: l.trim() });
    last = at + m[0].length;
  }
  pushText(line.slice(last));
  return out;
}

const SAFETY_SET = new Set(SAFETY_LINES.map((l) => l.toLowerCase()));
const BASED_ON = /^based on \d+ items?( shown to me)?\.?$/i;

/** An evidence line the AI helper copied as it is ("[S8] | 2026-09-05 23:48 | message (WhatsApp) |
 * Alex Example -> You | words"), in plain words: "Alex Example, 2026-09-05 23:48: “words” [S8]". */
const ITEM_LINE = /^\[(S\d+)\]\s*\|\s*([^|]+?)\s*\|\s*[^|]*\|\s*([^|]+?)\s*\|\s*(.+)$/;
export function plainItemLine(line: string): string {
  const m = ITEM_LINE.exec(line);
  if (!m) return line;
  const who = (m[3] ?? "").split("->")[0]?.trim() ?? "";
  return `${who}, ${m[2]}: “${(m[4] ?? "").trim()}” [${m[1]}]`;
}

/** Parses checked answer text into blocks. Drops the safety block (shown in its own box) and the "Based on N items" line (shown below). */
export function parseAnswer(text: string): Block[] {
  const blocks: Block[] = [];
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line) continue;
    const bare = line.replace(/^["“”]+|["“”]+$/g, "").trim().toLowerCase();
    if (SAFETY_SET.has(bare) || BASED_ON.test(line)) continue;
    const h = /^(?:#{1,4}\s+(.+)|\*\*([^*]+)\*\*:?)$/.exec(line);
    if (h) {
      blocks.push({ t: "heading", text: (h[1] ?? h[2] ?? "").trim() });
      continue;
    }
    const b = /^(?:[-*•]|\d+[.)])\s+(.*)$/.exec(line);
    if (b) blocks.push({ t: "bullet", parts: parseInline(plainItemLine(b[1] ?? "")) });
    else blocks.push({ t: "para", parts: parseInline(plainItemLine(line)) });
  }
  return blocks;
}

// ---------------------------------------------------------------------------
// In-memory chat list
// ---------------------------------------------------------------------------

/** One question and its answer. */
export interface Turn {
  id: number;
  question: string;
  /** Plain words for the scope, e.g. "Alex Example · from 2026-01-01"; empty for everything. */
  scope: string;
  status: "writing" | "done" | "stopped" | "failed";
  /** About how many words the model has written so far. The raw text is never kept or
   * shown: only the checked answer is drawn, once it arrives. */
  words: number;
  answer: AssistantAnswer | null;
  error: ApiError | null;
  job: string | null;
}

let turns: Turn[] = [];
let nextId = 1;
let generation = 0;
const subs = new Set<() => void>();
const live = new Map<number, Unlisten>();

function publish(next: Turn[]) {
  turns = next;
  subs.forEach((f) => f());
}

function update(id: number, patch: Partial<Turn>) {
  publish(turns.map((t) => (t.id === id ? { ...t, ...patch } : t)));
}

/** Current turns, oldest first. */
export function chatTurns(): Turn[] {
  return turns;
}

/** React hook over the chat list. */
export function useChat(): Turn[] {
  return useSyncExternalStore(
    (f) => {
      subs.add(f);
      return () => subs.delete(f);
    },
    () => turns,
    () => turns,
  );
}

/** True while an answer is being written. */
export function isWriting(list: Turn[] = turns): boolean {
  return list.some((t) => t.status === "writing");
}

/** New words started in a streamed piece (a piece that starts mid-word adds none). */
function wordsIn(text: string, first: boolean): number {
  const starts = (text.match(/\s+\S/g) ?? []).length;
  return starts + (first && /^\S/.test(text) ? 1 : 0);
}

/** Asks a question; the turn updates as tokens arrive and when the checked answer lands. */
export async function ask(request: AskRequest, scope: string): Promise<void> {
  const id = nextId++;
  const gen = generation;
  publish([...turns, { id, question: request.question, scope, status: "writing", words: 0, answer: null, error: null, job: null }]);
  try {
    const { stop } = await runJob(
      () => api.assistantAsk(request),
      "assistant-token",
      "assistant-done",
      (p) => {
        const t = turns.find((x) => x.id === id);
        if (t && gen === generation) update(id, { words: t.words + wordsIn(p.text, t.words === 0) });
      },
      (d) => {
        live.delete(id);
        if (gen !== generation) return;
        if (d.answer) update(id, { status: "done", answer: d.answer, words: 0 });
        else if (d.error?.code === "Cancelled") update(id, { status: "stopped" });
        else update(id, { status: "failed", error: d.error ?? { code: "Internal", message: "The helper stopped without an answer. Try again." } });
      },
      (job) => {
        if (gen === generation) update(id, { job });
      },
    );
    if (gen !== generation) stop();
    else if (turns.find((t) => t.id === id)?.status === "writing") live.set(id, stop);
  } catch (e) {
    if (gen === generation) update(id, { status: "failed", error: e as ApiError });
  }
}

/** Stops the answer being written. */
export function stopWriting(): void {
  for (const t of turns) {
    if (t.status === "writing" && t.job) void api.jobCancel(t.job).catch(() => undefined);
  }
}

/** Forgets every chat (case locked, or "Clear"). Late events from old jobs are ignored. */
export function clearChat(): void {
  stopWriting();
  generation += 1;
  live.forEach((f) => f());
  live.clear();
  publish([]);
}
