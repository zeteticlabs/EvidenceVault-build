/**
 * Step 3, "Prepare my case overnight" (docs/OVERNIGHT.md section 2): the before card, the
 * running view with Pause, the paused or stopped view with Continue, the finished card and the
 * failed card. All of it is one JobCard; the job itself is followed at app level, so leaving
 * this screen never stops it.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, OvernightPlan, OvernightRunInfo, OvernightStage, PowerStatus } from "../ipc-types.ts";
import { formatWeekdayTime, plural } from "../lib/format.ts";
import { ErrorBox, PageHead, useFocusHeading } from "../components/ui.tsx";
import { Fold } from "../components/Fold.tsx";
import { JobCard, type JobNeed, type JobStepView } from "../components/JobCard.tsx";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import { refreshCaseHome, useCaseHome } from "../state/path.ts";
import { gb } from "./Ask.tsx";
import { relistenLine } from "../lib/recordings.ts";

/** Fixed words (docs/OVERNIGHT.md section 7). */
export const OVERNIGHT_WORDS = {
  title: "Prepare my case overnight",
  sentence: "The app reads through your whole case on this computer and writes you a review to read in the morning.",
  meanwhile: "You can leave this running and go to bed. Keep the laptop plugged in with the lid open.",
  /** While the AI helper files download (GUIDED-FLOW: what, how long, what next). */
  downloading: "Downloading the AI helper (about 10-45 minutes). Stay until this finishes if you can; after that you can go to bed.",
  dontClose: "Don't close this window. You can minimise it.",
  lockScreen:
    "The case stays open while it works. If anyone else can get to this laptop, press Windows key + L to lock the screen; the review keeps going.",
  /** The short notice on the before card (the Ask screen has the long one). */
  notice: "It is not a lawyer. It can be wrong; every line points to its source so you can check.",
  lockNote: "Your case file will lock itself when this finishes.",
  safe: "Your case file is safe. Nothing was changed.",
  next: "Read your morning review",
  willNot: [
    "Nothing leaves this computer. The only time the app goes online is to download the AI helper files, and only if they are missing.",
    "Nothing in your case is changed or deleted. The review is kept inside your case file, locked with your passphrase.",
  ],
  /** Rust `PAUSED_REASON`: she pressed Pause herself. */
  pausedByHer: "You paused it.",
} as const;

/** Minutes without a touch before the window dims itself while the review runs. */
const DIM_AFTER_MS = 5 * 60_000;

/** Nine hours: past this the before card says it may take two nights. */
const TWO_NIGHTS_S = 9 * 3600;

/** "What it will do", from the plan's counts (lines with nothing to do are left out). */
export function willDoLines(plan: OvernightPlan): string[] {
  const c = plan.counts;
  const out: string[] = [];
  if (plan.download_bytes > 0) out.push(`Download the AI helper files (${gb(plan.download_bytes)}, once)`);
  if (c.document_pages_to_read > 0) out.push(`Read text from ${plural(c.documents_to_read, "document picture")}`);
  if (c.voice_notes_to_transcribe > 0) out.push(`Listen to ${plural(c.voice_notes_to_transcribe, "voice note")} (${plural(c.voice_minutes, "minute")})`);
  // RECORDINGS.md 5.2: recordings in the same stage, with the voices told apart.
  if ((c.recordings_to_listen ?? 0) > 0)
    out.push(
      `Listen to ${plural(c.recordings_to_listen ?? 0, "recording")} (${plural(c.recording_minutes ?? 0, "minute")})${(c.separate_minutes ?? 0) > 0 ? " and tell the voices apart" : ""}`,
    );
  if (c.questions > 0) out.push(`Answer ${plural(c.questions, "question")} about your case, with sources`);
  if (c.batches > 0) out.push(`Read ${plural(c.messages, "message")} month by month (${plural(c.months, "month")}) and look for patterns`);
  out.push("Put together your morning review");
  return out;
}

/** The note under the time range. */
export function durationNote(plan: OvernightPlan): string {
  const parts = [
    plan.speed.source === "SpeedTest"
      ? "Based on a speed check of this computer."
      : "A first guess for a laptop like yours. It gets more exact once the AI helper files are on this computer.",
  ];
  if (plan.download_bytes > 0) parts.push("The download adds about 10-45 minutes, depending on your internet.");
  return parts.join(" ");
}

/** How many nights the top of the range needs (a night is about 9 hours: 10 PM to 7 AM). */
export function nightsFor(plan: OvernightPlan): number {
  return Math.max(1, Math.ceil(plan.estimate.high_s / TWO_NIGHTS_S));
}

const NIGHT_WORDS = ["", "one", "two", "three", "four", "five"];

/** The headline when one night is not enough: said plainly, not in small grey text. */
export function nightsHeadline(plan: OvernightPlan): string | null {
  const n = nightsFor(plan);
  if (n < 2) return null;
  return `This takes about ${NIGHT_WORDS[n] ?? String(n)} nights on this computer`;
}

/** The card's title: "Tonight's plan", or the plan for more than one night. */
export function planTitle(plan: OvernightPlan): string {
  const n = nightsFor(plan);
  return n < 2 ? "Tonight's plan" : `Your plan: about ${NIGHT_WORDS[n] ?? String(n)} nights`;
}

/** What to do tonight, in the morning and (for a big case) tomorrow night (docs/OVERNIGHT.md section 2.5). */
export function nightPlan(plan: OvernightPlan): { when: string; what: string }[] {
  const startLine = `Plug in the laptop, keep the lid open and press Start.${
    plan.download_bytes > 0 ? " Stay until the download finishes (about 10-45 minutes), then you can go to bed." : " Then you can go to bed."
  }`;
  if (nightsFor(plan) < 2) {
    return [
      { when: "Tonight", what: startLine },
      { when: "In the morning", what: "Read your morning review. Your case file will be locked; open it with your passphrase." },
    ];
  }
  const steps = [
    { when: "Tonight", what: startLine },
    {
      when: "Tomorrow morning",
      what: "If you need the laptop, press Pause and use it. Everything it finished is kept. It reads your newest months first, so you can already read what it has so far.",
    },
    { when: "Tomorrow night", what: "Plug in again, keep the lid open and press Continue. It carries on where it stopped." },
  ];
  if (nightsFor(plan) > 2) steps.push({ when: "After that", what: "Press Continue each night until it says Finished." });
  return steps;
}

/** The things that decide whether the night works, said beside the start button. */
export function rememberLines(plan: OvernightPlan): string[] {
  const out = ["plugged in", "lid open", "don't shut down or restart"];
  if (plan.download_bytes > 0) out.push("stay online for the download");
  return out;
}

/** Start is off when the AI helper files must be downloaded and there is no room for them. */
export function blockedWhy(plan: OvernightPlan, needs: JobNeed[]): string | null {
  if (plan.download_bytes <= 0) return null;
  const disk = needs.find((n) => n.id === "Disk");
  if (disk?.state !== "not_yet") return null;
  return `There isn't enough free space for the AI helper files (${gb(plan.download_bytes)}), so the night would stop part way. ${
    disk.hint ? `${disk.hint.replace(/\.?$/, ".")} ` : ""
  }Then press Check again.`;
}

/** The stage list as JobCard steps; `pausedAt` marks the stage a stopped run will continue. */
export function stageSteps(stages: OvernightStage[], pausedAt: number | null = null): JobStepView[] {
  return stages.map((s) => {
    let state: JobStepView["state"] =
      s.state === "Done" ? "done" : s.state === "Now" ? "now" : s.state === "Skipped" ? "skipped" : s.state === "Failed" ? "failed" : "later";
    if (pausedAt !== null && s.number === pausedAt && state === "later") state = "now";
    const note = s.state === "Skipped" && s.note ? `Skipped: ${lowerFirst(s.note)}` : s.note;
    return { id: s.id, label: `${s.number}. ${s.label}`, state, note };
  });
}

function lowerFirst(s: string): string {
  return /^[A-Z][a-z]/.test(s) && !/^AI\b/.test(s) ? s.charAt(0).toLowerCase() + s.slice(1) : s;
}

/** The lines under the running card: what to do meanwhile. */
export function meanwhileLines(downloading: boolean): string[] {
  return downloading
    ? [OVERNIGHT_WORDS.downloading, OVERNIGHT_WORDS.dontClose]
    : [OVERNIGHT_WORDS.meanwhile, OVERNIGHT_WORDS.dontClose, OVERNIGHT_WORDS.lockScreen];
}

export function needsFrom(plan: OvernightPlan, power: PowerStatus | null): JobNeed[] {
  return plan.needs.map((n) => {
    let state: JobNeed["state"] = n.state === "Ok" ? "ok" : n.state === "NotYet" ? "not_yet" : "unknown";
    let hint = n.hint;
    if (power && n.id === "Power" && power.on_ac_power !== null) {
      state = power.on_ac_power ? "ok" : "not_yet";
      hint = power.on_ac_power ? null : `The laptop is on battery (${power.battery_percent ?? "?"}%). Plug in the charger.`;
    }
    // Free space is re-read every 30 seconds, but only re-judged here when the AI helper files
    // and the case folder are on the same drive; otherwise the plan's own answer stands.
    const modelsFree = power?.models_free_disk_bytes ?? power?.free_disk_bytes ?? null;
    if (power && n.id === "Disk" && power.free_disk_bytes !== null && modelsFree === power.free_disk_bytes) {
      state = power.free_disk_bytes >= plan.download_bytes + 2e9 ? "ok" : "not_yet";
      if (state === "ok") hint = null;
    }
    return { id: n.id, label: n.label, state, hint };
  });
}

export function OvernightScreen() {
  const { go, settings } = useApp();
  const job = useJob("overnight");
  const speedJob = useJob("speedTest");
  const home = useCaseHome();
  const [plan, setPlan] = useState<OvernightPlan | null>(null);
  const [power, setPower] = useState<PowerStatus | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const [again, setAgain] = useState(false);
  const [dimmed, setDimmed] = useState(false);
  const tz = settings.default_timezone;

  const reload = useCallback(async () => {
    try {
      setPlan(await api.overnightPlan());
    } catch (e) {
      setError(e as ApiError);
    }
  }, []);

  const running = job?.running ?? false;
  const speedRunning = speedJob?.running ?? false;
  useEffect(() => {
    if (!running && !speedRunning) void reload();
  }, [reload, running, speedRunning]);

  // The before card re-reads the power status every 30 seconds (plugged in, free space).
  useEffect(() => {
    if (running) return;
    const read = () => void api.powerStatus().then(setPower, () => undefined);
    read();
    const t = setInterval(read, 30_000);
    return () => clearInterval(t);
  }, [running]);

  const start = async (fresh: boolean) => {
    if (!plan) return;
    setBusy(true);
    setError(null);
    try {
      if (plan.notice_needed) await api.assistantAcknowledgeNotice();
      await trackJob("overnight", () => api.overnightStart(fresh), { fresh });
      setAgain(false);
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(false);
    }
  };

  // While it runs, the window dims itself after 5 minutes without a touch (the laptop has to
  // stay awake with its screen on; a dark window is kinder at night). Any key or click wakes it.
  useEffect(() => {
    if (!running) {
      setDimmed(false);
      return;
    }
    let t = setTimeout(() => setDimmed(true), DIM_AFTER_MS);
    const touched = () => {
      clearTimeout(t);
      t = setTimeout(() => setDimmed(true), DIM_AFTER_MS);
    };
    const events = ["pointermove", "pointerdown", "keydown", "wheel"] as const;
    for (const e of events) window.addEventListener(e, touched, { passive: true });
    return () => {
      clearTimeout(t);
      for (const e of events) window.removeEventListener(e, touched);
    };
  }, [running]);

  const pause = async () => {
    try {
      await api.overnightPause();
    } catch {
      cancelJob("overnight");
    }
  };

  const checkSpeed = async () => {
    setError(null);
    try {
      await trackJob("speedTest", () => api.speedTestRun(), {});
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const done = job && !job.running ? job.done : null;
  const unfinished: OvernightRunInfo | null = plan?.unfinished ?? null;
  const pausedByHer = unfinished?.stop_reason === OVERNIGHT_WORDS.pausedByHer;
  const downloading = running && job?.progress?.stage === "Prepare" && /^Downloading/.test(job.progress.activity);
  const overnightStep = home?.path.steps.find((s) => s.id === "Overnight");
  const phase: "loading" | "before" | "running" | "paused" | "done" | "finished-earlier" | "failed" = running
    ? "running"
    : done?.outcome === "Finished"
      ? "done"
      : done?.outcome === "Failed"
        ? "failed"
        : !plan
          ? "loading"
          : unfinished && unfinished.state === "Failed"
            ? "failed"
            : unfinished
              ? "paused"
              : plan.last_finished && overnightStep?.state === "Done" && !again
                ? "finished-earlier"
                : "before";
  useFocusHeading(phase === "loading" ? "overnight-loading" : "overnight");

  // When the run starts, the page goes back to the top so the activity line, the bar and the
  // time left are what she sees (at 1366x768 the button sat at the bottom of a long card).
  const lastPhase = useRef(phase);
  useEffect(() => {
    if (phase === "running" && lastPhase.current !== "running") {
      document.getElementById("main")?.scrollTo({ top: 0 });
    }
    lastPhase.current = phase;
  }, [phase]);

  const needs = plan ? needsFrom(plan, power) : [];
  const blocked = plan ? blockedWhy(plan, needs) : null;
  const recheck = () => {
    void reload();
    void api.powerStatus().then(setPower, () => undefined);
  };

  const lede =
    phase === "running"
      ? "The app is reading through your case. You don't need to watch it."
      : phase === "paused"
        ? pausedByHer
          ? "You paused it. Everything it finished is kept."
          : "It stopped before it finished. Everything it finished is kept."
        : phase === "done" || phase === "finished-earlier"
          ? "Your morning review is ready to read."
          : OVERNIGHT_WORDS.sentence;

  return (
    <div className="page page-job">
      <PageHead title={OVERNIGHT_WORDS.title} lede={lede} />
      <ErrorBox error={error} />
      {phase === "loading" && (
        <p className="meta" aria-busy="true">
          Working out what tonight involves…
        </p>
      )}

      {speedJob && (speedJob.running || speedJob.done?.error) && (
        <JobCard
          title="Checking this computer's speed"
          phase={speedJob.running ? "running" : "failed"}
          running={{
            activity: speedJob.progress?.activity ?? "Loading the AI helper",
            steps: [],
            timeLeft: { low_s: 60, high_s: 180 },
            fraction: speedJob.progress ? speedJob.progress.done / Math.max(1, speedJob.progress.total) : 0,
            meanwhile: "This takes about 2 minutes. It reads a practice page so the time estimate fits this computer.",
            lockNote: null,
            warning: null,
            stop: { label: "Stop", onPress: () => cancelJob("speedTest") },
          }}
          failed={{
            what: speedJob.done?.error?.message ?? "The speed check stopped.",
            safe: OVERNIGHT_WORDS.safe,
            fix: { label: "Try again", onPress: () => void checkSpeed() },
            details: speedJob.done?.error ? `${speedJob.done.error.code}: ${speedJob.done.error.message}` : null,
            back: { label: "Close", onPress: () => clearJob("speedTest") },
          }}
        />
      )}

      {phase === "before" && plan && (
        <>
          {plan.last_finished && overnightStep?.detail && /new messages/i.test(overnightStep.detail) && (
            <p className="msg msg-info">New messages came in since your last review. This time it only reads the months that changed.</p>
          )}
          {!plan.assistant_available && (
            <div className="msg msg-warn" role="note">
              {plan.unavailable_reason ?? "The AI helper can't run on this computer."} The app will still read text from document pictures and
              listen to voice notes.
            </div>
          )}
          <JobCard
            title={planTitle(plan)}
            phase="before"
            before={{
              plan: nightPlan(plan),
              headline: nightsHeadline(plan),
              remember: rememberLines(plan),
              blocked: blocked ? { why: blocked, recheck: { label: "Check again", onPress: recheck } } : null,
              willDo: willDoLines(plan),
              duration: plan.estimate,
              durationNote: durationNote(plan),
              needs,
              willNot: [...OVERNIGHT_WORDS.willNot],
              start: {
                label: busy ? "Starting…" : plan.notice_needed ? "I understand, start tonight" : "Start tonight",
                onPress: () => void start(false),
                disabled: busy || speedRunning,
              },
              more: [
                ...(plan.downloads.every((d) => d.present) && plan.assistant_available
                  ? [{ label: "Check this computer's speed again", onPress: () => void checkSpeed(), disabled: speedRunning }]
                  : []),
              ],
              extra: (
                <>
                  <StageList stages={plan.stages} />
                  {relistenLine(plan.counts.recordings_relisten_named ?? 0) && <p className="msg msg-warn">{relistenLine(plan.counts.recordings_relisten_named ?? 0)}</p>}
                  {plan.notice_needed && (
                    <Fold title="About the AI helper: it is not a lawyer" level={3} className="jc-notice">
                      <div className="stack-sm">
                        <p>{OVERNIGHT_WORDS.notice}</p>
                        <p>
                          {plan.download_bytes > 0
                            ? `It runs on this computer. Its files (${gb(plan.download_bytes)}) are downloaded once; nothing from your case is sent.`
                            : "It runs on this computer. Nothing from your case is sent anywhere."}
                        </p>
                      </div>
                    </Fold>
                  )}
                </>
              ),
            }}
          />
        </>
      )}

      {phase === "running" && (
        <JobCard
          title="Reading through your case"
          phase="running"
          running={{
            activity: job?.progress?.activity ?? "Getting started…",
            steps: job?.progress ? stageSteps(job.progress.stages) : plan ? stageSteps(plan.stages) : [],
            timeLeft: job?.progress?.time_left ?? plan?.estimate ?? null,
            fraction: job?.progress?.fraction ?? null,
            meanwhile: meanwhileLines(downloading),
            fractionLabel: "All of tonight",
            lockNote: job?.progress?.lock_note ?? OVERNIGHT_WORDS.lockNote,
            warning: job?.progress?.warning ?? null,
            pause: { label: "Pause", onPress: () => void pause() },
            more: [{ label: "Dim the screen for the night", onPress: () => setDimmed(true) }],
          }}
        />
      )}
      {phase === "running" && dimmed && (
        <NightScreen
          activity={job?.progress?.activity ?? "Working…"}
          onWake={() => {
            setDimmed(false);
          }}
        />
      )}

      {phase === "paused" && plan && unfinished && (
        <JobCard
          title={pausedByHer ? "You paused it" : `Stopped at step ${unfinished.stage_number} of 6`}
          phase="paused"
          running={{
            activity: `${pausedByHer ? "" : `${unfinished.stop_reason ?? ""} `}It carries on from step ${unfinished.stage_number} of 6 (${unfinished.stage_label}).`.trim(),
            steps: stageSteps(plan.stages, unfinished.stage_number),
            timeLeft: plan.estimate,
            fraction: job?.progress?.fraction ?? null,
            fractionLabel: "All of tonight",
            meanwhile: "Press Continue tonight, or now if the laptop can stay on.",
            lockNote: null,
            warning: null,
            resume: { label: busy ? "Starting…" : "Continue", onPress: () => void start(false), disabled: busy },
            more: [
              ...(unfinished.stage_number >= 5 ? [{ label: "Read what it has so far", onPress: () => go("review") }] : []),
              { label: "Start over", onPress: () => void start(true) },
            ],
          }}
        />
      )}

      {phase === "done" && done && (
        <JobCard
          title="Finished"
          phase="done"
          done={{
            changes: done.changes,
            needsYou: [],
            next: { label: OVERNIGHT_WORDS.next, onPress: () => go("review") },
            extra: done.locks_now ? <p className="meta">{OVERNIGHT_WORDS.lockNote}</p> : undefined,
          }}
        />
      )}

      {phase === "finished-earlier" && plan?.last_finished && (
        <JobCard
          title="Finished"
          phase="done"
          done={{
            changes: [`Finished ${formatWeekdayTime(plan.last_finished.finished_utc ?? plan.last_finished.updated_utc, tz)}`],
            needsYou: [],
            next: { label: OVERNIGHT_WORDS.next, onPress: () => go("review") },
            more: [{ label: "Run it again tonight", onPress: () => setAgain(true) }],
          }}
        />
      )}

      {phase === "failed" && (
        <JobCard
          title="The overnight review stopped"
          phase="failed"
          failed={{
            what: done?.error?.message ?? unfinished?.stop_reason ?? "It stopped before it finished.",
            safe: `${OVERNIGHT_WORDS.safe} The steps it finished are kept.`,
            fix: { label: busy ? "Starting…" : "Try again", onPress: () => void start(false), disabled: busy },
            details: done?.error ? `${done.error.code}: ${done.error.message}` : null,
            back: {
              label: "Back to Case home",
              onPress: () => {
                clearJob("overnight");
                void refreshCaseHome();
                go("home");
              },
            },
          }}
        />
      )}
    </div>
  );
}

/** The six steps as she will see them tonight (before it starts). */
function StageList({ stages }: { stages: OvernightStage[] }) {
  return (
    <Fold title="The six steps" level={3} className="jc-stages-fold">
      <ol className="jc-steps jc-steps-plan">
        {stageSteps(stages).map((s) => (
          <li key={s.id} className={`jc-step jc-step-${s.state}`}>
            <span className="jc-step-mark" aria-hidden="true">
              {s.state === "skipped" ? "–" : null}
            </span>
            <span className="jc-step-body">
              <span className="jc-step-label">{s.label}</span>
              {s.note && <span className="jc-step-note">{s.note}</span>}
            </span>
          </li>
        ))}
      </ol>
    </Fold>
  );
}

/** The dark screen for the night: what it is doing, and how to get the window back. */
function NightScreen({ activity, onWake }: { activity: string; onWake: () => void }) {
  const ref = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    ref.current?.focus();
    const wake = () => onWake();
    window.addEventListener("keydown", wake);
    return () => window.removeEventListener("keydown", wake);
  }, [onWake]);
  return (
    <button ref={ref} type="button" className="night-screen" onClick={onWake} aria-label="Show the screen again">
      <span className="night-line">Still working: {activity}</span>
      <span className="night-hint">Your case file will lock itself when this finishes. Press any key or click to show the screen.</span>
    </button>
  );
}
