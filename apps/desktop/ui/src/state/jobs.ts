/**
 * Long jobs (bringing in messages, adding documents, making an exhibit) followed at app level,
 * not inside the screen that started them. Moving to another screen (sidebar, ⌘1–6) keeps
 * following the job, and coming back shows its progress or its result. Locking forgets them
 * all (the backend stops every job when the case locks).
 */
import { useSyncExternalStore } from "react";
import { api, runJob } from "../api.ts";
import type {
  ApiError,
  DocsDone,
  DocsProgress,
  EventName,
  ExportDone,
  ExportProgress,
  ImportDone,
  ImportProgress,
  JobStarted,
  OvernightDone,
  OvernightProgress,
  RecordingsAddDone,
  RecordingsAddProgress,
  RecordingsListenDone,
  RecordingsListenProgress,
  SpeedTestDone,
  SpeedTestProgress,
  TranscribeDownloadDone,
  TranscribeDownloadProgress,
} from "../ipc-types.ts";

/** The kinds of job, one of each at a time. */
export type JobKind = "import" | "documents" | "export" | "overnight" | "speedTest" | "speechDownload" | "recordingsAdd" | "recordingsListen";

interface KindTypes {
  import: { progress: ImportProgress; done: ImportDone; info: { label: string; /** Voice Memos chosen (RECORDINGS.md 1.2). */ memos?: number } };
  documents: { progress: DocsProgress; done: DocsDone; info: { paths: string[] } };
  export: { progress: ExportProgress; done: ExportDone; info: { label: string } };
  overnight: { progress: OvernightProgress; done: OvernightDone; info: { fresh: boolean } };
  speedTest: { progress: SpeedTestProgress; done: SpeedTestDone; info: Record<string, never> };
  speechDownload: { progress: TranscribeDownloadProgress; done: TranscribeDownloadDone; info: { total_bytes: number } };
  recordingsAdd: { progress: RecordingsAddProgress; done: RecordingsAddDone; info: { count: number } };
  /** `lengths`: title → length, for "Listening to recording 3 of 6 (Kitchen talk, 42 min)". */
  recordingsListen: { progress: RecordingsListenProgress; done: RecordingsListenDone; info: { lengths: Record<string, number | null> } };
}

/** One job as the app follows it. */
export interface TrackedJob<K extends JobKind> {
  kind: K;
  /** The backend's job id (null only in the moment before it answers). */
  job: string | null;
  /** True until the done event arrives. */
  running: boolean;
  progress: KindTypes[K]["progress"] | null;
  done: KindTypes[K]["done"] | null;
  /** What the screen needs to show it again (source name, files chosen, exhibit letter). */
  info: KindTypes[K]["info"];
}

type Snapshot = { [K in JobKind]: TrackedJob<K> | null };

const EVENTS: { [K in JobKind]: { progress: EventName; done: EventName } } = {
  import: { progress: "import-progress", done: "import-done" },
  documents: { progress: "docs-progress", done: "docs-done" },
  export: { progress: "export-progress", done: "export-done" },
  overnight: { progress: "overnight-progress", done: "overnight-done" },
  speedTest: { progress: "speed-test-progress", done: "speed-test-done" },
  speechDownload: { progress: "transcribe-download-progress", done: "transcribe-download-done" },
  recordingsAdd: { progress: "recordings-add-progress", done: "recordings-add-done" },
  recordingsListen: { progress: "recordings-listen-progress", done: "recordings-listen-done" },
};

/** Words for a running job, for the sidebar and the lock hint. */
export const RUNNING_WORDS: { [K in JobKind]: string } = {
  import: "Bringing in messages",
  documents: "Adding documents",
  export: "Making an exhibit",
  overnight: "The overnight review",
  speedTest: "Checking this computer's speed",
  speechDownload: "Downloading the speech files",
  recordingsAdd: "Copying recordings",
  recordingsListen: "Listening to recordings",
};

/**
 * The sidebar line under "Lock now" while jobs run. Locking stops imports and exports (nothing
 * half-done is kept) but only pauses the overnight review (everything it finished is kept).
 */
export function lockHint(kinds: readonly JobKind[]): string {
  const stops = kinds.filter((k) => k !== "overnight").map((k) => RUNNING_WORDS[k].toLowerCase());
  const parts: string[] = [];
  if (stops.length > 0) parts.push(`Locking now stops: ${stops.join(", ")}. Nothing half-done is kept.`);
  if (kinds.includes("overnight")) parts.push("Locking now pauses the overnight review. Everything it finished is kept.");
  return parts.join(" ");
}

const EMPTY: Snapshot = {
  import: null,
  documents: null,
  export: null,
  overnight: null,
  speedTest: null,
  speechDownload: null,
  recordingsAdd: null,
  recordingsListen: null,
};
let snapshot: Snapshot = EMPTY;
let generation = 0;
const stops: Partial<Record<JobKind, () => void>> = {};
const subscribers = new Set<() => void>();

function set<K extends JobKind>(kind: K, job: TrackedJob<K> | null): void {
  snapshot = { ...snapshot, [kind]: job };
  for (const s of subscribers) s();
}

function patch<K extends JobKind>(kind: K, gen: number, change: Partial<TrackedJob<K>>): void {
  const current = snapshot[kind] as TrackedJob<K> | null;
  if (gen !== generation || !current) return;
  set(kind, { ...current, ...change });
}

/**
 * Starts a job and follows it until it finishes, whichever screen is showing. Resolves with
 * the job id once the backend accepted it; rejects with the backend's error otherwise (and
 * then nothing is tracked).
 */
export async function trackJob<K extends JobKind>(
  kind: K,
  start: () => Promise<JobStarted>,
  info: KindTypes[K]["info"],
): Promise<string> {
  const gen = generation;
  stops[kind]?.();
  delete stops[kind];
  set(kind, { kind, job: null, running: true, progress: null, done: null, info } as TrackedJob<K>);
  try {
    const { job, stop } = await runJob(
      start,
      EVENTS[kind].progress,
      EVENTS[kind].done,
      (p) => patch(kind, gen, { progress: p as unknown as KindTypes[K]["progress"] }),
      (d) => {
        patch(kind, gen, { running: false, done: d as unknown as KindTypes[K]["done"] });
        if (gen === generation) delete stops[kind];
      },
      (job) => patch(kind, gen, { job }),
    );
    if (gen === generation && snapshot[kind]?.running) stops[kind] = stop;
    else if (gen !== generation) stop();
    return job;
  } catch (e) {
    if (gen === generation) set(kind, null);
    throw e as ApiError;
  }
}

/** Forgets a finished job once the person has seen its result and moved on. */
export function clearJob(kind: JobKind): void {
  if (snapshot[kind]?.running) return;
  set(kind, null);
}

/** Forgets every job (the case locked: the backend has stopped them all). */
export function resetJobs(): void {
  generation += 1;
  for (const k of Object.keys(stops) as JobKind[]) {
    stops[k]?.();
    delete stops[k];
  }
  snapshot = EMPTY;
  for (const s of subscribers) s();
}

/**
 * Follows a job that is already running (the overnight review after the app was reopened, or a
 * download that started on another screen). Its next events update the store like `trackJob`.
 */
export async function adoptJob<K extends JobKind>(
  kind: K,
  job: string,
  info: KindTypes[K]["info"],
  progress: KindTypes[K]["progress"] | null = null,
): Promise<void> {
  const current = snapshot[kind];
  if (current?.running && current.job === job) return;
  const gen = generation;
  stops[kind]?.();
  delete stops[kind];
  set(kind, { kind, job, running: true, progress, done: null, info } as TrackedJob<K>);
  const offs: Array<() => void> = [];
  const stop = () => offs.splice(0).forEach((f) => f());
  offs.push(
    await api.on(EVENTS[kind].progress, (p) => {
      if ((p as { job: string }).job === job) patch(kind, gen, { progress: p as unknown as KindTypes[K]["progress"] });
    }),
  );
  offs.push(
    await api.on(EVENTS[kind].done, (d) => {
      if ((d as { job: string }).job !== job) return;
      stop();
      patch(kind, gen, { running: false, done: d as unknown as KindTypes[K]["done"] });
      if (gen === generation) delete stops[kind];
    }),
  );
  if (gen === generation) stops[kind] = stop;
  else stop();
}

/** Asks the backend to stop a running job. */
export function cancelJob(kind: JobKind): void {
  const j = snapshot[kind];
  if (j?.running && j.job) void api.jobCancel(j.job).catch(() => undefined);
}

/** The jobs right now (for tests and non-React callers). */
export function jobsSnapshot(): Snapshot {
  return snapshot;
}

/** Kinds of job still running. */
export function runningKinds(s: Snapshot = snapshot): JobKind[] {
  return (Object.keys(s) as JobKind[]).filter((k) => s[k]?.running);
}

function subscribe(cb: () => void): () => void {
  subscribers.add(cb);
  return () => subscribers.delete(cb);
}

/** Every job, re-rendering when any changes. */
export function useJobs(): Snapshot {
  return useSyncExternalStore(subscribe, jobsSnapshot, jobsSnapshot);
}

/** One kind of job, re-rendering when it changes. */
export function useJob<K extends JobKind>(kind: K): TrackedJob<K> | null {
  return useSyncExternalStore(
    subscribe,
    () => snapshot[kind] as TrackedJob<K> | null,
    () => snapshot[kind] as TrackedJob<K> | null,
  );
}
