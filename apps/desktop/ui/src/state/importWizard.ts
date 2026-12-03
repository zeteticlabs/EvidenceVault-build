/** The "Bring in messages" wizard as a pure state machine. */
import type {
  ApiError,
  DiscoveredSources,
  ImportProgress,
  ImportSummary,
  SourceSession,
  SourceSpec,
  ThreadSummary,
} from "../ipc-types.ts";

/** Wizard steps in order. */
export type ImportStep = "source" | "password" | "threads" | "progress" | "done";

/** Wizard state. */
export interface ImportWizard {
  step: ImportStep;
  sources: DiscoveredSources | null;
  /** The source being opened or open. */
  spec: SourceSpec | null;
  /** Name shown for the chosen source. */
  specLabel: string;
  session: SourceSession | null;
  threads: ThreadSummary[];
  /** Chat GUIDs ticked. */
  chosen: string[];
  search: string;
  /** Local dates `YYYY-MM-DD` or "". */
  since: string;
  until: string;
  busy: boolean;
  error: ApiError | null;
  job: string | null;
  progress: ImportProgress | null;
  summary: ImportSummary | null;
}

/** Fresh wizard. */
export const initialImport: ImportWizard = {
  step: "source",
  sources: null,
  spec: null,
  specLabel: "",
  session: null,
  threads: [],
  chosen: [],
  search: "",
  since: "",
  until: "",
  busy: false,
  error: null,
  job: null,
  progress: null,
  summary: null,
};

/** Wizard actions. */
export type ImportAction =
  | { type: "sources"; sources: DiscoveredSources }
  | { type: "choose"; spec: SourceSpec; label: string }
  | { type: "need-password" }
  | { type: "opened"; session: SourceSession }
  | { type: "threads"; threads: ThreadSummary[] }
  | { type: "toggle"; chat: string }
  | { type: "toggle-all"; chats: string[]; on: boolean }
  | { type: "search"; text: string }
  | { type: "dates"; since: string; until: string }
  | { type: "busy" }
  | { type: "error"; error: ApiError }
  | { type: "started"; job: string }
  | { type: "progress"; progress: ImportProgress }
  | { type: "finished"; summary: ImportSummary }
  | { type: "failed"; error: ApiError }
  | { type: "back" }
  /** The job was handed to the app-level job store, which now shows it. */
  | { type: "back-to-idle" };

/** The wizard reducer. */
export function importReducer(s: ImportWizard, a: ImportAction): ImportWizard {
  switch (a.type) {
    case "sources":
      return { ...s, sources: a.sources, busy: false };
    case "choose":
      return { ...s, spec: a.spec, specLabel: a.label, busy: true, error: null };
    case "need-password":
      return { ...s, step: "password", busy: false, error: null };
    case "opened":
      return { ...s, session: a.session, step: "threads", busy: true, error: null };
    case "threads": {
      // Pre-tick nothing: the person chooses. Keep earlier choices that still exist.
      const ids = new Set(a.threads.map((t) => t.chat_guid));
      return { ...s, threads: a.threads, chosen: s.chosen.filter((c) => ids.has(c)), busy: false };
    }
    case "toggle":
      return {
        ...s,
        chosen: s.chosen.includes(a.chat) ? s.chosen.filter((c) => c !== a.chat) : [...s.chosen, a.chat],
      };
    case "toggle-all": {
      const set = new Set(s.chosen);
      for (const c of a.chats) {
        if (a.on) set.add(c);
        else set.delete(c);
      }
      return { ...s, chosen: [...set] };
    }
    case "search":
      return { ...s, search: a.text };
    case "dates":
      return { ...s, since: a.since, until: a.until };
    case "busy":
      return { ...s, busy: true, error: null };
    case "error":
      return { ...s, busy: false, error: a.error };
    case "started":
      return { ...s, step: "progress", job: a.job, busy: false, progress: null, error: null };
    case "progress":
      return a.progress.job === s.job ? { ...s, progress: a.progress } : s;
    case "finished":
      return { ...s, step: "done", summary: a.summary, busy: false };
    case "failed":
      // A failed or cancelled run returns to the picker so nothing chosen is lost.
      return { ...s, step: s.session ? "threads" : "source", busy: false, job: null, error: a.error };
    case "back-to-idle":
      return { ...s, busy: false, error: null };
    case "back":
      switch (s.step) {
        case "password":
          return { ...s, step: "source", spec: null, error: null };
        case "threads":
          return { ...initialImport, sources: s.sources };
        default:
          return s;
      }
  }
}

/** Threads matching the search box (name, number, email). */
export function filterThreads(threads: ThreadSummary[], search: string): ThreadSummary[] {
  const q = search.trim().toLowerCase();
  if (!q) return threads;
  const digits = q.replace(/\D/g, "");
  return threads.filter((t) => {
    const hay = [t.display_name ?? "", t.chat_identifier ?? "", ...t.participants.flatMap((p) => [p.display_name ?? "", p.raw])]
      .join(" ")
      .toLowerCase();
    if (hay.includes(q)) return true;
    return digits.length >= 3 && hay.replace(/\D/g, "").includes(digits);
  });
}
