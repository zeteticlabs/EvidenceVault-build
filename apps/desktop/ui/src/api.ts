/**
 * The only way the UI talks to Rust. Inside Tauri every call goes through `invoke` and every
 * event through `listen`; in a normal browser (no `window.__TAURI_INTERNALS__`) the mock
 * backend in `src/mock/` answers instead, so the UI can be developed and screenshotted.
 */
import type {
  ApiError,
  AppState,
  AskRequest,
  AssistantStatus,
  ModelOption,
  CaseHome,
  CasePath,
  MorningReview,
  OvernightPlan,
  OvernightStatus,
  PatternCandidate,
  PatternDecision,
  PatternMetrics,
  PatternMetricsQuery,
  PowerStatus,
  PlaybackInfo,
  RecordingDetail,
  RecordingSummary,
  SourceRecordings,
  NamedPerson,
  PersonChoice,
  SpeakerCard,
  SpeakerChoiceInput,
  TranscribeStatus,
  TranscriptView,
  ChatExportInfo,
  CommandName,
  Commands,
  ContextMode,
  DateOrder,
  DestroyReport,
  DiscoveredSources,
  Document,
  EventName,
  Events,
  ExportPreview,
  ExportSpec,
  ImportSelection,
  JobStarted,
  MessageContext,
  Note,
  OpenCase,
  People,
  Settings,
  SourceSession,
  SourceSpec,
  TagInfo,
  ThreadSummary,
  TimelinePage,
  TimelineQuery,
  VerifyReport,
} from "./ipc-types.ts";

/** Stops listening to an event. */
export type Unlisten = () => void;

/** A native file drop over the window (Tauri only; paths are absolute). */
export type DropEvent =
  | { type: "over" }
  | { type: "leave" }
  | { type: "drop"; paths: string[] };

/** What a backend (Tauri or mock) must provide. */
export interface Backend {
  /** True for the in-browser mock. */
  readonly isMock: boolean;
  invoke<K extends CommandName>(cmd: K, args: Commands[K]["args"]): Promise<Commands[K]["result"]>;
  listen<E extends EventName>(event: E, cb: (payload: Events[E]) => void): Promise<Unlisten>;
  /** Native folder picker, opening at `defaultPath` when given; null when the person cancels. */
  pickFolder(title: string, defaultPath?: string): Promise<string | null>;
  /** Native file picker (several files, optionally only these extensions); empty when cancelled. */
  pickFiles(title: string, filter?: { name: string; extensions: string[] }): Promise<string[]>;
  /** Native file picker for one file of the given types (extensions without dots); null when cancelled. */
  pickFile(title: string, filterName: string, extensions: string[]): Promise<string | null>;
  /** Native drag-and-drop over the window. The mock never fires it. */
  onFileDrop(cb: (e: DropEvent) => void): Promise<Unlisten>;
  /** Sets the window title (discreet mode uses "Notes"). */
  setWindowTitle(title: string): Promise<void>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

/** True when running inside the Tauri webview. */
export function insideTauri(): boolean {
  return typeof window !== "undefined" && window.__TAURI_INTERNALS__ !== undefined;
}

/** Turns anything a command rejected with into an `ApiError`. */
export function toApiError(err: unknown): ApiError {
  if (isApiError(err)) return err;
  if (typeof err === "string") return { code: "Internal", message: err };
  if (err instanceof Error) return { code: "Internal", message: err.message };
  return { code: "Internal", message: "The app couldn't finish that step. Try again; if it keeps happening, restart the app. Your case is unchanged." };
}

/** True for a `{ code, message }` error object. */
export function isApiError(err: unknown): err is ApiError {
  return (
    typeof err === "object" &&
    err !== null &&
    typeof (err as { code?: unknown }).code === "string" &&
    typeof (err as { message?: unknown }).message === "string"
  );
}

async function tauriBackend(): Promise<Backend> {
  const core = await import("@tauri-apps/api/core");
  const event = await import("@tauri-apps/api/event");
  const dialog = await import("@tauri-apps/plugin-dialog");
  const webview = await import("@tauri-apps/api/webview");
  const win = await import("@tauri-apps/api/window");
  return {
    isMock: false,
    async invoke(cmd, args) {
      try {
        return await core.invoke(cmd, args as Record<string, unknown>);
      } catch (err) {
        throw toApiError(err);
      }
    },
    async listen(name, cb) {
      return event.listen(name, (e) => cb(e.payload as never));
    },
    async pickFolder(title, defaultPath) {
      const picked = await dialog.open({ directory: true, multiple: false, title, ...(defaultPath ? { defaultPath } : {}) });
      return typeof picked === "string" ? picked : null;
    },
    async pickFiles(title, filter) {
      const picked = await dialog.open({ directory: false, multiple: true, title, ...(filter ? { filters: [filter] } : {}) });
      if (picked === null) return [];
      return Array.isArray(picked) ? picked : [picked];
    },
    async pickFile(title, filterName, extensions) {
      const picked = await dialog.open({ directory: false, multiple: false, title, filters: [{ name: filterName, extensions }] });
      return typeof picked === "string" ? picked : null;
    },
    async onFileDrop(cb) {
      return webview.getCurrentWebview().onDragDropEvent((e) => {
        const p = e.payload;
        if (p.type === "drop") cb({ type: "drop", paths: p.paths });
        else if (p.type === "leave") cb({ type: "leave" });
        else cb({ type: "over" });
      });
    },
    async setWindowTitle(title) {
      document.title = title;
      await win.getCurrentWindow().setTitle(title);
    },
  };
}

let backendPromise: Promise<Backend> | null = null;

/** The active backend, created once. */
export function backend(): Promise<Backend> {
  if (!backendPromise) {
    backendPromise = insideTauri()
      ? tauriBackend()
      : import("./mock/backend.ts").then((m) => m.createMockBackend());
  }
  return backendPromise;
}

/** Replaces the backend (tests). */
export function setBackend(b: Backend): void {
  backendPromise = Promise.resolve(b);
}

async function call<K extends CommandName>(
  cmd: K,
  args: Commands[K]["args"],
): Promise<Commands[K]["result"]> {
  const b = await backend();
  try {
    return await b.invoke(cmd, args);
  } catch (err) {
    throw toApiError(err);
  }
}

const none = {} as Record<string, never>;

/** Typed wrappers for every command in the Phase 2 table. */
export const api = {
  appState: (): Promise<AppState> => call("app_state", none),
  acknowledgeDisclaimer: (): Promise<null> => call("acknowledge_disclaimer", none),
  settingsGet: (): Promise<Settings> => call("settings_get", none),
  settingsSet: (settings: Settings): Promise<Settings> => call("settings_set", { settings }),
  activity: (): Promise<null> => call("activity", none),
  vaultCreate: (dir: string, case_name: string, passphrase: string): Promise<OpenCase> =>
    call("vault_create", { dir, case_name, passphrase }),
  vaultOpen: (dir: string, passphrase: string): Promise<OpenCase> =>
    call("vault_open", { dir, passphrase }),
  vaultLock: (): Promise<null> => call("vault_lock", none),
  caseOverview: (): Promise<CaseHome> => call("case_overview", none),
  sourcesDiscover: (): Promise<DiscoveredSources> => call("sources_discover", none),
  sourceOpen: (spec: SourceSpec, password: string | null): Promise<SourceSession> =>
    call("source_open", { spec, password }),
  sourceThreads: (session: string): Promise<ThreadSummary[]> =>
    call("source_threads", { session }),
  sourceClose: (session: string): Promise<null> => call("source_close", { session }),
  importStart: (session: string, selection: ImportSelection): Promise<JobStarted> =>
    call("import_start", { session, selection }),
  chatExportPreview: (path: string): Promise<ChatExportInfo> => call("chat_export_preview", { path }),
  chatExportImport: (
    path: string,
    owner_name: string | null,
    time_zone: string | null,
    date_order: DateOrder | null,
  ): Promise<JobStarted> => call("chat_export_import", { path, owner_name, time_zone, date_order }),
  documentsImport: (paths: string[]): Promise<JobStarted> => call("documents_import", { paths }),
  jobCancel: (job: string): Promise<null> => call("job_cancel", { job }),
  timeline: (query: TimelineQuery): Promise<TimelinePage> => call("timeline", { query }),
  messageContext: (guid: string, mode: ContextMode): Promise<MessageContext> =>
    call("message_context", { guid, mode }),
  documentGet: (id: string): Promise<Document> => call("document_get", { id }),
  people: (): Promise<People> => call("people", none),
  tagsList: (): Promise<TagInfo[]> => call("tags_list", none),
  tagsFor: (guid: string): Promise<string[]> => call("tags_for", { guid }),
  tagAdd: (guid: string, tag: string): Promise<boolean> => call("tag_add", { guid, tag }),
  tagRemove: (guid: string, tag: string): Promise<boolean> => call("tag_remove", { guid, tag }),
  noteAdd: (guid: string, body: string): Promise<Note> => call("note_add", { guid, body }),
  notesFor: (guid: string): Promise<Note[]> => call("notes_for", { guid }),
  documentSetDate: (id: string, date: string): Promise<Document> =>
    call("document_set_date", { id, date }),
  exportPreview: (spec: ExportSpec): Promise<ExportPreview> => call("export_preview", { spec }),
  exportRun: (spec: ExportSpec): Promise<JobStarted> => call("export_run", { spec }),
  vaultVerify: (): Promise<VerifyReport> => call("vault_verify", none),
  caseWipe: (dir: string, passphrase: string): Promise<DestroyReport> =>
    call("case_wipe", { dir, passphrase }),
  revealInFolder: (path: string): Promise<null> => call("reveal_in_folder", { path }),
  assistantStatus: (): Promise<AssistantStatus> => call("assistant_status", none),
  assistantAcknowledgeNotice: (): Promise<null> => call("assistant_acknowledge_notice", none),
  assistantDownload: (model_id: string): Promise<JobStarted> => call("assistant_download", { model_id }),
  assistantImportModel: (path: string): Promise<ModelOption> => call("assistant_import_model", { path }),
  assistantRemoveModel: (model_id: string): Promise<null> => call("assistant_remove_model", { model_id }),
  assistantSetActive: (model_id: string): Promise<null> => call("assistant_set_active", { model_id }),
  assistantDisable: (): Promise<null> => call("assistant_disable", none),
  assistantAsk: (request: AskRequest): Promise<JobStarted> => call("assistant_ask", { request }),
  pathSkipDocuments: (skip: boolean): Promise<CasePath> => call("path_skip_documents", { skip }),
  overnightPlan: (): Promise<OvernightPlan> => call("overnight_plan", none),
  powerStatus: (): Promise<PowerStatus> => call("power_status", none),
  windowMinimize: (): Promise<null> => call("window_minimize", none),
  appCloseAnyway: (): Promise<null> => call("app_close_anyway", none),
  overnightStart: (fresh: boolean): Promise<JobStarted> => call("overnight_start", { fresh }),
  overnightPause: (): Promise<null> => call("overnight_pause", none),
  overnightStatus: (): Promise<OvernightStatus> => call("overnight_status", none),
  speedTestRun: (): Promise<JobStarted> => call("speed_test_run", none),
  reviewGet: (): Promise<MorningReview | null> => call("review_get", none),
  reviewDecide: (candidate_id: string, decision: PatternDecision): Promise<PatternCandidate> =>
    call("review_decide", { candidate_id, decision }),
  reviewSaveCopy: (dir: string): Promise<string> => call("review_save_copy", { dir }),
  patternsMetrics: (query: PatternMetricsQuery): Promise<PatternMetrics> => call("patterns_metrics", { query }),
  transcribeStatus: (): Promise<TranscribeStatus> => call("transcribe_status", none),
  transcribeEnable: (enabled: boolean): Promise<TranscribeStatus> => call("transcribe_enable", { enabled }),
  transcribeDownload: (): Promise<JobStarted> => call("transcribe_download", none),
  transcribeImportModel: (dir: string): Promise<TranscribeStatus> => call("transcribe_import_model", { dir }),
  transcribeRemoveModel: (): Promise<null> => call("transcribe_remove_model", none),
  transcribeRun: (): Promise<JobStarted> => call("transcribe_run", none),
  transcriptGet: (sha256: string): Promise<TranscriptView | null> => call("transcript_get", { sha256 }),
  // Recorded conversations (docs/RECORDINGS.md section 6.2)
  sourceRecordings: (session: string): Promise<SourceRecordings> => call("source_recordings", { session }),
  recordingsAdd: (paths: string[]): Promise<JobStarted> => call("recordings_add", { paths }),
  recordingsList: (): Promise<RecordingSummary[]> => call("recordings_list", none),
  recordingGet: (id: string): Promise<RecordingDetail> => call("recording_get", { id }),
  /** `null` clears her time; `confirm` (with null) says "This time is right". */
  recordingSetTime: (id: string, recorded_utc: string | null, confirm = false): Promise<RecordingSummary> =>
    call("recording_set_time", confirm ? { id, recorded_utc, confirm } : { id, recorded_utc }),
  recordingPlayback: (id: string, force_windows: boolean): Promise<PlaybackInfo> => call("recording_playback", { id, force_windows }),
  /** The recording's bytes (Original) or one 16 kHz WAV window (Windows). Never written to disk. */
  recordingAudio: (id: string, window: number): Promise<ArrayBuffer> => call("recording_audio", { id, window }),
  recordingsListen: (ids: string[] | null): Promise<JobStarted> => call("recordings_listen", { ids }),
  speakersPending: (): Promise<SpeakerCard[]> => call("speakers_pending", none),
  speakerCard: (recording_id: string): Promise<SpeakerCard> => call("speaker_card", { recording_id }),
  /** `choice: null` undoes her choice for that voice. */
  speakerDecide: (recording_id: string, voice: number, choice: SpeakerChoiceInput | null, via_suggestion: boolean): Promise<SpeakerCard> =>
    call("speaker_decide", { recording_id, voice, choice, via_suggestion }),
  /** "A person in the case...": a typed name for a voice (see `NamedPerson`). */
  speakerNamePerson: (recording_id: string, voice: number, name: string): Promise<NamedPerson> =>
    call("speaker_name_person", { recording_id, voice, name }),
  /** Fixes a typo in the name of a person she named herself. */
  personRename: (handle_key: string, name: string): Promise<PersonChoice> => call("person_rename", { handle_key, name }),
  /** Undo right after "Add <name>": the unused person leaves the case again (undo the voice first). */
  personRemove: (recording_id: string, handle_key: string): Promise<SpeakerCard> => call("person_remove", { recording_id, handle_key }),

  /** Subscribes to a backend event. */
  async on<E extends EventName>(event: E, cb: (payload: Events[E]) => void): Promise<Unlisten> {
    return (await backend()).listen(event, cb);
  },
  async pickFolder(title: string, defaultPath?: string): Promise<string | null> {
    return (await backend()).pickFolder(title, defaultPath);
  },
  async pickFiles(title: string, filter?: { name: string; extensions: string[] }): Promise<string[]> {
    return (await backend()).pickFiles(title, filter);
  },
  async pickFile(title: string, filterName: string, extensions: string[]): Promise<string | null> {
    return (await backend()).pickFile(title, filterName, extensions);
  },
  async onFileDrop(cb: (e: DropEvent) => void): Promise<Unlisten> {
    return (await backend()).onFileDrop(cb);
  },
  async setWindowTitle(title: string): Promise<void> {
    return (await backend()).setWindowTitle(title);
  },
  async isMock(): Promise<boolean> {
    return (await backend()).isMock;
  },
};

/**
 * Starts a job and follows its events. Listeners are attached before the job starts and
 * early events are buffered, so a fast job can never finish unseen.
 */
export async function runJob<P extends EventName, D extends EventName>(
  start: () => Promise<JobStarted>,
  progressEvent: P,
  doneEvent: D,
  onProgress: (p: Events[P]) => void,
  onDone: (d: Events[D]) => void,
  onStarted?: (job: string) => void,
): Promise<{ job: string; stop: Unlisten }> {
  let job: string | null = null;
  let finished = false;
  const early: Array<{ done: boolean; payload: { job: string } }> = [];
  const offs: Unlisten[] = [];
  const stop = () => offs.splice(0).forEach((f) => f());
  const handle = (done: boolean, payload: { job: string }) => {
    if (finished) return;
    if (job === null) {
      early.push({ done, payload });
      return;
    }
    if (payload.job !== job) return;
    if (done) {
      finished = true;
      stop();
      onDone(payload as Events[D]);
    } else {
      onProgress(payload as Events[P]);
    }
  };
  offs.push(await api.on(progressEvent, (p) => handle(false, p as { job: string })));
  offs.push(await api.on(doneEvent, (d) => handle(true, d as { job: string })));
  try {
    job = (await start()).job;
  } catch (err) {
    stop();
    throw toApiError(err);
  }
  onStarted?.(job);
  for (const e of early.splice(0)) handle(e.done, e.payload);
  return { job, stop };
}
