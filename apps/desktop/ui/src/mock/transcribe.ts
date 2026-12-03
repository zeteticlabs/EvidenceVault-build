/**
 * Mock of voice-note transcription (docs/OVERNIGHT.md section 6.2, builder A's commands):
 * the Settings opt-in, the speech-file download, "transcribe now" and `transcript_get`.
 * URL `&speech=ready` starts with the speech files on this computer.
 */
import type { ApiError, Commands, Events, TranscribeStatus, TranscriptView } from "../ipc-types.ts";
import type { VoiceNote } from "./data.ts";

type Emit = <E extends keyof Events>(event: E, payload: Events[E]) => void;

/** `PARAKEET_V3_INT8` as the Rust catalog has it. */
export const SPEECH_MODEL = {
  id: "parakeet-v3-int8",
  name: "Parakeet v3 (25 European languages)",
  bytes: 670_576_784,
  engine: "sherpa-onnx 2.0.3",
  attribution:
    "Speech recognition: NVIDIA Parakeet TDT 0.6B v3 (nvidia/parakeet-tdt-0.6b-v3), licensed CC BY 4.0 (https://creativecommons.org/licenses/by/4.0/); converted to int8 ONNX by the sherpa-onnx project (k2-fsa). Run with sherpa-onnx (Apache-2.0).",
};

/** `transcribe::SPEAKER_MODELS` (RECORDINGS.md 4.1): the files that tell voices apart. */
export const SPEAKER_FILES = {
  bytes: 35_590_953,
  attribution:
    "Speaker separation: pyannote segmentation 3.0 (MIT, Copyright (c) 2022 CNRS) and 3D-Speaker CAM++ VoxCeleb (Apache-2.0, Alibaba 3D-Speaker), ONNX exports by the sherpa-onnx project (k2-fsa). Run with sherpa-onnx (Apache-2.0).",
};

/** `vault_core::TRANSCRIPT_NOTICE`. */
export const TRANSCRIPT_NOTICE = "Machine transcript made on this computer; it may contain errors and is not the original recording.";

/** `Transcript::notice()` for the mock's model. */
export function transcriptNotice(incomplete: boolean): string {
  return `Machine transcript made on this computer by ${SPEECH_MODEL.id} (${SPEECH_MODEL.engine}); it may contain errors and is not the original recording.${
    incomplete ? " Part of the recording could not be read, so some speech may be missing." : ""
  }`;
}

function apiErr(code: ApiError["code"], message: string): ApiError {
  return { code, message };
}

/** The transcription handlers, plus the state the overnight mock shares. */
export function createMockTranscribe(opts: {
  params: URLSearchParams;
  emit: Emit;
  newJob: () => string;
  isCancelled: (job: string) => boolean;
  /** The open case's voice notes (empty when none is open). */
  voice: () => VoiceNote[];
  /** Transcripts saved in the open case, by attachment fingerprint. */
  transcripts: () => Map<string, VoiceNote> | null;
  /** Busy words when a heavier job runs (the overnight review). */
  busy: () => string | null;
  timeScale: number;
  /** Recording counts of the open case. */
  recordings?: () => { recordings: number; recordings_listened: number };
}) {
  let present = opts.params.get("speech") === "ready";
  let enabled = present;
  let download: TranscribeStatus["download"] = null;
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms * opts.timeScale));

  const status = (): TranscribeStatus => {
    const all = opts.voice();
    const done = opts.transcripts();
    return {
      enabled,
      model_present: present,
      model_name: SPEECH_MODEL.name,
      download_bytes: SPEECH_MODEL.bytes,
      attribution: SPEECH_MODEL.attribution,
      download,
      voice_notes_total: all.length,
      voice_notes_transcribed: done ? all.filter((v) => done.has(v.sha256)).length : 0,
      // The speaker files come with the speech files in the mock (same opt-in, RECORDINGS.md 4.1).
      speakers_present: present,
      speakers_download_bytes: SPEAKER_FILES.bytes,
      speakers_attribution: SPEAKER_FILES.attribution,
      recordings_total: opts.recordings?.().recordings ?? 0,
      recordings_listened: opts.recordings?.().recordings_listened ?? 0,
    };
  };

  const handlers = {
    async transcribe_status(): Promise<TranscribeStatus> {
      return status();
    },
    async transcribe_enable({ enabled: on }: Commands["transcribe_enable"]["args"]): Promise<TranscribeStatus> {
      enabled = on;
      return status();
    },
    async transcribe_download() {
      if (download) throw apiErr("Busy", "The speech files are still downloading.");
      const job = opts.newJob();
      const total = SPEECH_MODEL.bytes;
      download = { job, model_id: SPEECH_MODEL.id, done_bytes: 0, total_bytes: total };
      void (async () => {
        const steps = 40;
        for (let s = 1; s <= steps; s += 1) {
          await sleep(150);
          if (opts.isCancelled(job)) {
            download = null;
            opts.emit("transcribe-download-done", { job, ok: false, error: apiErr("Cancelled", "Download stopped. Press Download to carry on where it stopped.") });
            return;
          }
          const done = Math.round((total * s) / steps);
          download = { job, model_id: SPEECH_MODEL.id, done_bytes: done, total_bytes: total };
          opts.emit("transcribe-download-progress", { job, done_bytes: done, total_bytes: total });
        }
        download = null;
        present = true;
        enabled = true;
        opts.emit("transcribe-download-done", { job, ok: true, error: null });
      })();
      return { job };
    },
    async transcribe_import_model({ dir }: Commands["transcribe_import_model"]["args"]): Promise<TranscribeStatus> {
      await sleep(900);
      if (!/parakeet|speech/i.test(dir)) {
        throw apiErr("InvalidInput", "That folder doesn't hold the four speech files the app needs. Nothing was copied.");
      }
      present = true;
      enabled = true;
      return status();
    },
    async transcribe_remove_model(): Promise<null> {
      present = false;
      enabled = false;
      return null;
    },
    async transcribe_run() {
      const busy = opts.busy();
      if (busy) throw apiErr("Busy", busy);
      if (!present) throw apiErr("NotFound", "The speech files are not on this computer yet.");
      const saved = opts.transcripts();
      if (!saved) throw apiErr("NoCaseOpen", "No case is open. Open or start a case first.");
      const todo = opts.voice().filter((v) => !saved.has(v.sha256) && !v.unreadable);
      const failedNotes = opts.voice().filter((v) => v.unreadable && !saved.has(v.sha256));
      const job = opts.newJob();
      void (async () => {
        for (let i = 0; i < todo.length; i += 1) {
          if (opts.isCancelled(job)) {
            opts.emit("transcribe-done", { job, transcribed: i, failed: [], error: apiErr("Cancelled", "Stopped. Voice notes already listened to are kept.") });
            return;
          }
          opts.emit("transcribe-progress", { job, done: i, total: todo.length, activity: `Listening to voice note ${i + 1} of ${todo.length}` });
          await sleep(160);
          const v = todo[i];
          if (v) saved.set(v.sha256, v);
        }
        opts.emit("transcribe-done", {
          job,
          transcribed: todo.length,
          failed: failedNotes.map((v) => ({ message_guid: v.message_guid, sender_name: "Alex Example", sent_utc: "2025-01-01T00:00:00Z", reason: "The recording could not be read." })),
          error: null,
        });
      })();
      return { job };
    },
    async transcript_get({ sha256 }: Commands["transcript_get"]["args"]): Promise<TranscriptView | null> {
      const v = opts.transcripts()?.get(sha256);
      if (!v) return null;
      return {
        text: v.transcript,
        language: "en",
        segments: [{ start_ms: 0, end_ms: v.duration_ms, text: v.transcript }],
        incomplete: false,
        notice: transcriptNotice(false),
      };
    },
  };
  const state = {
    present: () => present,
    install: () => {
      present = true;
      enabled = true;
    },
  };
  return Object.assign(handlers, { state });
}
