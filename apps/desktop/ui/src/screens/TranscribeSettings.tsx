/**
 * Settings: "Listen to voice notes and recordings" (docs/OVERNIGHT.md section 9, builder C). Off until she
 * chooses it. Turning it on downloads the speech files once (a JobCard before, during and
 * after), then voice notes can be listened to now or tonight in the overnight review. The
 * speech files' attribution is shown here.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { api, runJob, type Unlisten } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, TranscribeDone, TranscribeProgress, TranscribeStatus } from "../ipc-types.ts";
import { plural } from "../lib/format.ts";
import { useTimeLeft } from "../lib/jobSteps.ts";
import { Dialog, ErrorBox } from "../components/ui.tsx";
import { Details } from "../components/Fold.tsx";
import { JobCard } from "../components/JobCard.tsx";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import { gb } from "./Ask.tsx";

/** Decimal megabytes, as download sites show them: 35590953 → "36 MB". */
export function mb(bytes: number): string {
  return `${Math.round(bytes / 1e6)} MB`;
}

/** "3 of 5 voice notes" / "all 2 recordings": how much of one kind is turned into text. */
function doneOf(done: number, total: number, noun: string): string {
  return done >= total ? `all ${plural(total, noun)}` : `${done} of ${plural(total, noun)}`;
}

/** One line for where things stand (voice notes and recordings). */
export function transcribeSummary(st: TranscribeStatus): string {
  if (!st.model_present) return "Off. Voice notes and recordings stay as sound until you turn this on.";
  if (!st.enabled) return "Off. The speech files stay on this computer until you remove them.";
  const recTotal = st.recordings_total ?? 0;
  const parts: string[] = [];
  if (st.voice_notes_total > 0) parts.push(doneOf(st.voice_notes_transcribed, st.voice_notes_total, "voice note"));
  if (recTotal > 0) parts.push(doneOf(st.recordings_listened ?? 0, recTotal, "recording"));
  if (parts.length === 0) return "On. This case has no voice notes or recordings yet.";
  return `On. Turned into text in this case: ${parts.join(", ")}.`;
}

export function TranscribeSection() {
  const { go } = useApp();
  const [st, setSt] = useState<TranscribeStatus | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [asking, setAsking] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [listen, setListen] = useState<{ progress: TranscribeProgress | null; done: TranscribeDone | null; job: string | null } | null>(null);
  const stopListen = useRef<Unlisten | null>(null);
  const download = useJob("speechDownload");
  const downloading = download?.running ?? false;
  const dlFraction = download?.progress ? download.progress.done_bytes / Math.max(1, download.progress.total_bytes) : null;
  const dlLeft = useTimeLeft(downloading, dlFraction);
  const listening = listen !== null && listen.done === null;
  const listenFraction = listen?.progress ? listen.progress.done / Math.max(1, listen.progress.total) : null;
  const listenLeft = useTimeLeft(listening, listenFraction);

  const reload = useCallback(() => {
    api.transcribeStatus().then(setSt, (e: ApiError) => setError(e));
  }, []);
  useEffect(reload, [reload, downloading]);
  useEffect(() => () => stopListen.current?.(), []);

  const run = async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(e as ApiError);
    }
    reload();
  };

  const startDownload = async () => {
    setAsking(false);
    setError(null);
    try {
      await trackJob("speechDownload", () => api.transcribeDownload(), { total_bytes: st?.download_bytes ?? 0 });
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const importFiles = async () => {
    const dir = await api.pickFolder("Choose the folder with the speech files");
    if (!dir) return;
    setAsking(false);
    await run(() => api.transcribeImportModel(dir));
  };

  const listenNow = async () => {
    setError(null);
    setListen({ progress: null, done: null, job: null });
    try {
      const { stop } = await runJob(
        () => api.transcribeRun(),
        "transcribe-progress",
        "transcribe-done",
        (p) => setListen((l) => (l ? { ...l, progress: p } : l)),
        (d) => {
          setListen((l) => (l ? { ...l, done: d } : l));
          reload();
        },
        (job) => setListen((l) => (l ? { ...l, job } : l)),
      );
      stopListen.current = stop;
    } catch (e) {
      setListen(null);
      setError(e as ApiError);
    }
  };

  const left = st ? st.voice_notes_total - st.voice_notes_transcribed : 0;
  const recLeft = st ? (st.recordings_total ?? 0) - (st.recordings_listened ?? 0) : 0;

  return (
    <section className="section stack-sm" aria-labelledby="transcribe-h">
      <h2 id="transcribe-h">Listen to voice notes and recordings</h2>
      <p className="meta">
        Turns voice notes and recordings into text on this computer, so you can search them, read them in the timeline and add them to an
        exhibit, and tells the voices apart in recordings. Each transcript is marked as made by a machine.
      </p>
      {st === null ? (
        <p className="meta">{error ? error.message : "Checking…"}</p>
      ) : (
        <>
          {!downloading && !asking && <p>{transcribeSummary(st)}</p>}

          {!st.model_present && !downloading && !asking && (
            <div>
              <button className="btn" onClick={() => setAsking(true)}>
                Turn on…
              </button>
            </div>
          )}

          {asking && (
            <JobCard
              title="Get the speech files"
              phase="before"
              level={2}
              before={{
                willDo: [
                  `Download the speech files (${gb(st.download_bytes)}, once)${st.speakers_download_bytes ? `, with the files that tell voices apart (${mb(st.speakers_download_bytes)})` : ""}`,
                  st.voice_notes_total > 0 || (st.recordings_total ?? 0) > 0
                    ? "Then the voice notes and recordings in this case can be listened to now, or tonight"
                    : "Then voice notes and recordings you bring in later can be turned into text",
                ],
                duration: { low_s: 120, high_s: 900 },
                durationNote: "Depends on your internet. You can use the app while it downloads.",
                needs: [{ id: "net", label: "An internet connection, this once", state: "unknown", hint: null }],
                willNot: [
                  "Nothing from your case is sent. The download site only sees your computer's internet address.",
                  "Your recordings are kept exactly as they are; the text is saved beside them.",
                ],
                start: { label: "Download the speech files", onPress: () => void startDownload() },
                more: [
                  { label: "Use speech files I already have…", onPress: () => void importFiles() },
                  { label: "Not now", onPress: () => setAsking(false) },
                ],
              }}
            />
          )}

          {download && (downloading || download.done) && (
            <JobCard
              title="Downloading the speech files"
              phase={downloading ? "running" : download.done?.ok ? "done" : "failed"}
              level={2}
              running={{
                activity: download.progress
                  ? `Downloading the speech files: ${gb(download.progress.done_bytes)} of ${gb(download.progress.total_bytes)}`
                  : "Starting the download…",
                steps: [],
                timeLeft: dlLeft,
                fraction: dlFraction,
                meanwhile: "You can use the app while it downloads. If it stops, it carries on from where it stopped.",
                lockNote: null,
                warning: null,
                stop: { label: "Stop", onPress: () => cancelJob("speechDownload") },
              }}
              done={{
                changes: [
                  "The speech files are on this computer",
                  "Listening to voice notes and recordings is on",
                  ...(recLeft > 0 ? [`To listen to your recordings, open one from your timeline or step 1 and press Listen`] : []),
                ],
                needsYou: [],
                next: left > 0
                  ? {
                      label: `Listen to ${plural(left, "voice note")} now`,
                      onPress: () => {
                        clearJob("speechDownload");
                        void listenNow();
                      },
                    }
                  : { label: "Done", onPress: () => clearJob("speechDownload") },
                more: left > 0 ? [{ label: "Leave them for tonight", onPress: () => clearJob("speechDownload") }] : undefined,
              }}
              failed={{
                what: download.done?.error?.message ?? "The download stopped.",
                safe: "Your case file is safe. Nothing was changed.",
                fix: { label: "Try again", onPress: () => void startDownload() },
                details: download.done?.error ? `${download.done.error.code}: ${download.done.error.message}` : null,
                back: { label: "Close", onPress: () => clearJob("speechDownload") },
              }}
            />
          )}

          {listen && (
            <JobCard
              title="Listening to voice notes"
              phase={listen.done ? (listen.done.error && listen.done.error.code !== "Cancelled" ? "failed" : "done") : "running"}
              level={2}
              running={{
                activity: listen.progress?.activity ?? "Getting the speech files ready…",
                steps: [],
                timeLeft: listenLeft,
                fraction: listenFraction,
                meanwhile: "You can go to other screens while this runs.",
                lockNote: null,
                warning: null,
                stop: { label: "Stop", onPress: () => listen.job && void api.jobCancel(listen.job) },
              }}
              done={{
                changes: [
                  listen.done?.transcribed
                    ? `Listened to ${plural(listen.done.transcribed, "voice note")}; the text is under each one in the timeline`
                    : "No voice notes were left to listen to",
                ],
                needsYou: (listen.done?.failed ?? []).map((f) => ({
                  label: `A voice note from ${f.sender_name} couldn't be listened to: listen to it in the timeline`,
                  onPress: () => go("timeline", f.message_guid),
                })),
                next: { label: "Done", onPress: () => setListen(null) },
              }}
              failed={{
                what: listen.done?.error?.message ?? "It stopped.",
                safe: "Your case file is safe. Nothing was changed.",
                fix: { label: "Try again", onPress: () => void listenNow() },
                details: listen.done?.error ? `${listen.done.error.code}: ${listen.done.error.message}` : null,
                back: { label: "Close", onPress: () => setListen(null) },
              }}
            />
          )}

          {st.model_present && !downloading && !listen && (
            <div className="row">
              {st.enabled && left > 0 && (
                <button className="btn" onClick={() => void listenNow()}>
                  Listen to {plural(left, "voice note")} now
                </button>
              )}
              <button className="btn btn-quiet" onClick={() => void run(() => api.transcribeEnable(!st.enabled))}>
                {st.enabled ? "Turn off" : "Turn on"}
              </button>
              <button className="btn btn-quiet" onClick={() => setRemoving(true)}>
                Remove the speech files
              </button>
            </div>
          )}

          <Details summary="Where the speech files come from">
            <p className="meta">
              {st.model_name}, {gb(st.download_bytes)}. {st.attribution}
            </p>
            {st.speakers_attribution && (
              <p className="meta">
                The files that tell voices apart in recordings{st.speakers_download_bytes ? `, ${mb(st.speakers_download_bytes)}` : ""}
                {st.speakers_present === false ? " (not on this computer yet)" : ""}. {st.speakers_attribution}
              </p>
            )}
          </Details>
        </>
      )}
      <ErrorBox error={error} />
      {removing && (
        <Dialog title="Remove the speech files?" onClose={() => setRemoving(false)}>
          <div className="stack">
            <p>
              This deletes the speech files ({gb(st?.download_bytes ?? 0)}) from this computer. Transcripts already made stay in your case. You
              can download the files again later.
            </p>
            <div className="row row-end">
              <button className="btn" onClick={() => setRemoving(false)}>
                Keep them
              </button>
              <button
                className="btn btn-danger"
                onClick={() => {
                  setRemoving(false);
                  void run(() => api.transcribeRemoveModel());
                }}
              >
                Remove
              </button>
            </div>
          </div>
        </Dialog>
      )}
    </section>
  );
}
