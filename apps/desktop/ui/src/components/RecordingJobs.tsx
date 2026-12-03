/**
 * The two recording jobs on the shared JobCard (docs/RECORDINGS.md section 1.2): copying
 * recording files into the case, and listening to recordings (telling the voices apart).
 * Before, during and after; errors in three lines (section 1.3).
 */
import { useEffect, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, RecordingSummary, TranscribeStatus } from "../ipc-types.ts";
import { formatCount, plural } from "../lib/format.ts";
import {
  CONSENT_NOTE,
  SPEAKER_FILES_MISSING,
  addDoneWords,
  listenActivity,
  listenBefore,
  listenFailed,
  namesNeededLine,
  notAudio,
} from "../lib/recordings.ts";
import { useTimeLeft } from "../lib/jobSteps.ts";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import { openRecording } from "../state/recordingNav.ts";
import type { CaseScreen } from "../state/app.ts";
import { plugInNeeds } from "../screens/AddDocuments.tsx";
import { JobCard, type JobStepView } from "./JobCard.tsx";
import { ErrorBox } from "./ui.tsx";

/** "Kitchen talk.m4a" from a path. */
function baseName(p: string): string {
  return p.split(/[\\/]/).pop() ?? p;
}

/** Copy recording files: the before card for what she picked, then the job (section 1.2). */
export function AddRecordingsJob(props: {
  /** Files or folders she picked (null once the job started or nothing is picked). */
  picked: string[] | null;
  onCancelPick: () => void;
  onAddMore: () => void;
  back: CaseScreen;
  /** "Listen to them now" (the listen card's before state for what was added). */
  onListen?: () => void;
}) {
  const { go } = useApp();
  const job = useJob("recordingsAdd");
  const [error, setError] = useState<ApiError | null>(null);
  const [onAc, setOnAc] = useState<boolean | null>(null);
  const progress = job?.progress ?? null;
  const fraction = progress && progress.total > 0 ? progress.done / progress.total : null;
  const timeLeft = useTimeLeft(!!job?.running, fraction);
  useEffect(() => {
    if (props.picked) void api.powerStatus().then((p) => setOnAc(p.on_ac_power), () => setOnAc(null));
  }, [props.picked]);

  const start = async (paths: string[]) => {
    setError(null);
    try {
      await trackJob("recordingsAdd", () => api.recordingsAdd(paths), { count: paths.length });
      props.onCancelPick();
    } catch (e) {
      setError(e as ApiError);
    }
  };

  if (!job && props.picked) {
    const files = props.picked.filter((p) => /\.[A-Za-z0-9]+$/.test(p));
    const folders = props.picked.length - files.length;
    const what =
      folders === 0
        ? `Copy ${plural(files.length, "recording")} into your case file`
        : files.length === 0
          ? `Copy the recordings in ${folders === 1 ? `the folder “${baseName(props.picked[0] ?? "")}”` : `${folders} folders`} into your case file`
          : `Copy ${plural(files.length, "recording")} and the recordings in ${plural(folders, "folder")} into your case file`;
    return (
      <div className="stack-sm">
        <JobCard
          title="Add recording files"
          phase="before"
          before={{
            willDo: [what, "Keep each one exactly as it is, with a fingerprint, and read when it was recorded"],
            duration: { low_s: 30, high_s: Math.max(90, files.length * 20) },
            durationNote: "Long recordings take a little longer to copy.",
            needs: plugInNeeds(onAc, "Keep this app open until it finishes"),
            willNot: ["Nothing is changed or deleted on this computer.", "Nothing leaves this computer."],
            start: { label: files.length > 0 && folders === 0 ? `Add ${plural(files.length, "recording")}` : "Add the recordings", onPress: () => void start(props.picked ?? []) },
            more: [{ label: "Choose different files", onPress: props.onCancelPick }],
          }}
        />
        <ErrorBox error={error} />
      </div>
    );
  }
  if (!job) return null;
  const done = job.done;
  const failed = done?.error && done.error.code !== "Cancelled" ? done.error : null;
  const words = done ? addDoneWords(done) : null;
  const firstChecked = done?.added.find((r) => r.needs_time_check);
  return (
    <JobCard
      title={job.running ? "Adding recording files" : failed ? "The recordings were not added" : "Your recordings are in"}
      phase={job.running ? "running" : failed ? "failed" : "done"}
      running={{
        activity: progress?.current
          ? `Copying recording ${formatCount(Math.min(progress.total, progress.done + 1))} of ${formatCount(progress.total)}: ${progress.current}`
          : "Looking at the files you chose…",
        steps: [],
        timeLeft,
        fraction,
        meanwhile: "You can go to other screens while this runs. Your files are only read, never changed.",
        lockNote: null,
        warning: null,
        stop: { label: "Stop", onPress: () => cancelJob("recordingsAdd"), disabled: !job.job },
      }}
      done={{
        changes: done?.error?.code === "Cancelled" ? ["Stopped. Nothing from this run was added."] : (words?.changes ?? []),
        needsYou: [
          ...(words?.timeCheck && firstChecked
            ? [
                {
                  label: words.timeCheck,
                  onPress: () => {
                    clearJob("recordingsAdd");
                    openRecording(go, props.back, firstChecked.id, null);
                  },
                },
              ]
            : []),
          ...(done?.skipped ?? []).map((s) => {
            const t = notAudio(baseName(s.path));
            return { label: `${t.what} ${t.safe} ${t.button}`, onPress: props.onAddMore };
          }),
        ],
        next: props.onListen
          ? { label: "Listen to them now", onPress: props.onListen }
          : { label: "See them in your timeline", onPress: () => {
              clearJob("recordingsAdd");
              go("timeline");
            } },
        more: [
          { label: "Add more recordings", onPress: () => {
            clearJob("recordingsAdd");
            props.onAddMore();
          } },
          { label: "See them in your timeline", onPress: () => {
            clearJob("recordingsAdd");
            go("timeline");
          } },
        ],
        extra: (
          <>
            <p className="meta">Not now? They will be listened to in the overnight review.</p>
            {(done?.added.length ?? 0) > 0 && <p className="consent-note">{CONSENT_NOTE}</p>}
          </>
        ),
      }}
      failed={{
        what: failed?.message ?? "The recordings could not be added.",
        safe: "Your files and your case are safe. Nothing was changed.",
        fix: { label: "Try again", onPress: () => {
          clearJob("recordingsAdd");
          props.onAddMore();
        } },
        details: failed ? `${failed.code}: ${failed.message}` : null,
        back: { label: "Close", onPress: () => clearJob("recordingsAdd") },
      }}
    />
  );
}

/** Listen now (`recordings_listen`, section 1.2). `recordings`: the ones it would listen to. */
export function ListenJob(props: {
  recordings: RecordingSummary[];
  /** Shown before it starts (false: only the running and finished states). */
  offer: boolean;
  onClose: () => void;
  back: CaseScreen;
  level?: 1 | 2;
}) {
  const { go } = useApp();
  const job = useJob("recordingsListen");
  const [st, setSt] = useState<TranscribeStatus | null>(null);
  const [onAc, setOnAc] = useState<boolean | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const progress = job?.progress ?? null;
  const fraction = progress ? (progress.index - 1 + (progress.phase === "Separating" ? 0.7 : 0.1)) / Math.max(1, progress.total) : null;
  const timeLeft = useTimeLeft(!!job?.running, fraction);
  useEffect(() => {
    if (!props.offer || job) return;
    api.transcribeStatus().then(setSt, () => setSt(null));
    void api.powerStatus().then((p) => setOnAc(p.on_ac_power), () => setOnAc(null));
  }, [props.offer, job]);

  const start = async () => {
    setError(null);
    const lengths = Object.fromEntries(props.recordings.map((r) => [r.title, r.duration_ms]));
    try {
      await trackJob("recordingsListen", () => api.recordingsListen(props.recordings.map((r) => r.id)), { lengths });
    } catch (e) {
      setError(e as ApiError);
    }
  };

  if (!job) {
    if (!props.offer || props.recordings.length === 0) return null;
    const b = listenBefore(props.recordings);
    const noSpeech = st !== null && !st.model_present;
    const noSpeakers = st !== null && st.model_present && st.speakers_present === false;
    return (
      <div className="stack-sm">
        <JobCard
          title={props.recordings.length === 1 ? `Listen to ${props.recordings[0]?.title ?? "this recording"}` : "Listen to your recordings"}
          phase="before"
          level={props.level ?? 2}
          before={{
            willDo: b.willDo,
            duration: b.duration,
            durationNote: "A first guess for a laptop like yours. The overnight review does the same if you leave it for tonight.",
            needs: plugInNeeds(onAc, "Keep this app open until it finishes"),
            willNot: ["Nothing leaves this computer.", "Your recordings are kept exactly as they are; the text is saved beside them."],
            start: { label: props.recordings.length === 1 ? "Listen to it now" : `Listen to ${plural(props.recordings.length, "recording")} now`, onPress: () => void start() },
            more: [{ label: "Leave them for tonight", onPress: props.onClose }],
            blocked: noSpeech
              ? { why: "The speech files are not on this computer yet. Get them in Settings, under Transcribe voice notes.", recheck: { label: "Go to Settings", onPress: () => go("settings") } }
              : null,
            extra: (
              <>
                {b.extra && <p className="msg msg-warn">{b.extra}</p>}
                {noSpeakers && (
                  <div className="msg msg-warn" role="note">
                    <strong>{SPEAKER_FILES_MISSING.what}</strong> {SPEAKER_FILES_MISSING.safe}{" "}
                    <button type="button" className="btn btn-link btn-sm" onClick={() => go("settings")}>
                      {SPEAKER_FILES_MISSING.button}
                    </button>
                  </div>
                )}
              </>
            ),
          }}
        />
        <ErrorBox error={error} />
      </div>
    );
  }

  const done = job.done;
  const failed = done?.error && done.error.code !== "Cancelled" ? done.error : null;
  const titles = Object.keys(job.info.lengths);
  const at = progress ? progress.index - 1 : -1;
  const steps: JobStepView[] = titles.slice(0, 8).map((t, i) => ({
    id: `${i}-${t}`,
    label: t,
    state: done || i < at ? "done" : i === at ? "now" : "later",
    note: i === at && progress ? (progress.phase === "Separating" ? "Telling the voices apart" : "Listening") : null,
  }));
  const goNames = async () => {
    clearJob("recordingsListen");
    const pending = await api.speakersPending().catch(() => []);
    const first = pending[0];
    if (first) openRecording(go, props.back, first.recording.id);
    else props.onClose();
  };
  return (
    <JobCard
      title={job.running ? "Listening to your recordings" : failed ? "Listening stopped" : "Your recordings are listened to"}
      phase={job.running ? "running" : failed ? "failed" : "done"}
      level={props.level ?? 2}
      running={{
        activity: progress
          ? listenActivity(progress, job.info.lengths[progress.title] ?? null)
          : "Getting the speech files ready…",
        steps,
        timeLeft: progress?.minutes_left ? { low_s: progress.minutes_left[0] * 60, high_s: progress.minutes_left[1] * 60 } : timeLeft,
        fraction,
        meanwhile: ["You can go to other screens while this runs. Keep the laptop plugged in.", "Nothing leaves this computer."],
        lockNote: null,
        warning: null,
        stop: { label: "Stop", onPress: () => cancelJob("recordingsListen"), disabled: !job.job },
      }}
      done={{
        changes:
          done?.error?.code === "Cancelled"
            ? [`Stopped. ${plural(done.listened, "recording")} listened to before it stopped ${done.listened === 1 ? "is" : "are"} kept.`]
            : [
                `${plural(done?.listened ?? 0, "recording")} listened to.`,
                ...((done?.separated ?? 0) > 0 ? [`Voices told apart in ${plural(done?.separated ?? 0, "recording")}.`] : []),
              ],
        needsYou: [
          ...((done?.awaiting_names ?? 0) > 0 ? [{ label: namesNeededLine(done?.awaiting_names ?? 0), onPress: () => void goNames() }] : []),
          ...(done?.failed ?? []).map((f) => {
            const t = listenFailed(f);
            return {
              label: `${t.what} ${t.safe} ${t.button}`,
              onPress: () => {
                clearJob("recordingsListen");
                openRecording(go, props.back, f.recording_id);
              },
            };
          }),
        ],
        next:
          (done?.awaiting_names ?? 0) > 0
            ? { label: "Who is speaking?", onPress: () => void goNames() }
            : {
                label: "See them in your timeline",
                onPress: () => {
                  clearJob("recordingsListen");
                  go("timeline");
                },
              },
        more: [{ label: "Close", onPress: () => {
          clearJob("recordingsListen");
          props.onClose();
        } }],
      }}
      failed={{
        what: failed?.message ?? "Listening stopped.",
        safe: "Your recordings are safe in your case. Recordings already listened to are kept.",
        fix: { label: "Try again", onPress: () => {
          clearJob("recordingsListen");
          void start();
        } },
        details: failed ? `${failed.code}: ${failed.message}` : null,
        back: { label: "Close", onPress: () => {
          clearJob("recordingsListen");
          props.onClose();
        } },
      }}
    />
  );
}
