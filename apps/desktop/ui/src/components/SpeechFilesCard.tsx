/**
 * "Get the speech files" right where she needs them (the Listen card on a recording's page,
 * step 1): the same download as Settings (one resumable, verified download fetches whatever is
 * missing, the speech files and the files that tell voices apart). Before, during and after on
 * the shared JobCard; when it finishes she is back on the card she came from.
 */
import { useEffect, useState } from "react";
import { api } from "../api.ts";
import type { ApiError, TranscribeStatus } from "../ipc-types.ts";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import { useTimeLeft } from "../lib/jobSteps.ts";
import { gb } from "../screens/Ask.tsx";
import { mb } from "../screens/TranscribeSettings.tsx";
import { JobCard } from "./JobCard.tsx";
import { ErrorBox } from "./ui.tsx";

/** Bytes still to download: the speech files when missing, plus the speaker files when missing. */
export function speechBytesNeeded(st: TranscribeStatus): number {
  return (st.model_present ? 0 : st.download_bytes) + (st.speakers_present === false ? (st.speakers_download_bytes ?? 0) : 0);
}

/** What the download is, in words: "the speech files (671 MB) and the files that tell voices apart (36 MB)". */
export function speechDownloadWords(st: TranscribeStatus): string {
  const parts: string[] = [];
  if (!st.model_present) parts.push(`the speech files (${gb(st.download_bytes)})`);
  if (st.speakers_present === false) parts.push(`the files that tell voices apart (${mb(st.speakers_download_bytes ?? 0)})`);
  return parts.join(" and ") || "the speech files";
}

export function SpeechFilesCard(props: {
  st: TranscribeStatus;
  /** What she can do once they are here: "Then listen to Phone call about the dentist". */
  then: string;
  /** Called once the files are here (the caller shows its own card again). */
  onReady: () => void;
  onNotNow: () => void;
  level?: 1 | 2;
}) {
  const { st } = props;
  const job = useJob("speechDownload");
  const [error, setError] = useState<ApiError | null>(null);
  const running = job?.running ?? false;
  const fraction = job?.progress ? job.progress.done_bytes / Math.max(1, job.progress.total_bytes) : null;
  const left = useTimeLeft(running, fraction);
  const ok = !!job?.done && !running && !job.done.error;

  // Finished: back to the card she came from.
  useEffect(() => {
    if (ok) {
      clearJob("speechDownload");
      props.onReady();
    }
  }, [ok, props]);

  const start = async () => {
    setError(null);
    try {
      await trackJob("speechDownload", () => api.transcribeDownload(), { total_bytes: speechBytesNeeded(st) });
    } catch (e) {
      setError(e as ApiError);
    }
  };

  if (job && (running || job.done)) {
    return (
      <JobCard
        title="Getting the speech files"
        phase={running ? "running" : job.done?.error ? "failed" : "done"}
        level={props.level ?? 2}
        running={{
          activity: job.progress ? `Downloading: ${gb(job.progress.done_bytes)} of ${gb(job.progress.total_bytes)}` : "Starting the download…",
          steps: [],
          timeLeft: left,
          fraction,
          meanwhile: "You can use the app while it downloads. If it stops, it carries on from where it stopped. Next, it listens to your recording.",
          lockNote: null,
          warning: null,
          stop: { label: "Stop", onPress: () => cancelJob("speechDownload") },
        }}
        done={{
          changes: ["The speech files are on this computer"],
          needsYou: [],
          next: { label: props.then, onPress: () => clearJob("speechDownload") },
        }}
        failed={{
          what: job.done?.error?.message ?? "The download stopped.",
          safe: "Your case file is safe. Nothing was changed.",
          fix: { label: "Try again", onPress: () => void start() },
          details: job.done?.error ? `${job.done.error.code}: ${job.done.error.message}` : null,
          back: { label: "Not now", onPress: () => {
            clearJob("speechDownload");
            props.onNotNow();
          } },
        }}
      />
    );
  }
  return (
    <div className="stack-sm">
      <JobCard
        title="First, get the speech files"
        phase="before"
        level={props.level ?? 2}
        before={{
          willDo: [`Download ${speechDownloadWords(st)}, once`, props.then],
          duration: { low_s: 120, high_s: 900 },
          durationNote: "Depends on your internet. Listening comes after, on this card.",
          needs: [{ id: "net", label: "An internet connection, this once", state: "unknown", hint: null }],
          willNot: [
            "Nothing from your case is sent. The download site only sees your computer's internet address.",
            "Your recordings are kept exactly as they are.",
          ],
          start: { label: "Download the speech files", onPress: () => void start() },
          more: [{ label: "Leave it for tonight", onPress: props.onNotNow }],
        }}
      />
      <ErrorBox error={error} />
    </div>
  );
}
