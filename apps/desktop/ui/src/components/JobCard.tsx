/**
 * The one card every long job uses (docs/OVERNIGHT.md section 1.4, GUIDED-FLOW sections 3-6):
 * before it starts, while it runs or is paused, when it ends, and when it goes wrong. Never a
 * bare spinner. Bringing in messages, adding documents, the AI-file downloads, the speed check,
 * the overnight review and making an exhibit all show it.
 */
import { useId, useRef, type ReactNode } from "react";
import { formatDurationRange, formatTimeLeft } from "../lib/format.ts";
import { CheckIcon } from "./icons.tsx";
import { Details, MoreOptions } from "./Fold.tsx";

export type JobPhase = "before" | "running" | "paused" | "done" | "failed";

export interface JobStepView {
  id: string;
  /** "Listen to voice notes". */
  label: string;
  state: "done" | "now" | "later" | "skipped" | "failed";
  /** "41 voice notes" | "Skipped: no voice notes in your case". */
  note: string | null;
}

export interface JobNeed {
  id: string;
  /** "Plugged in to power". */
  label: string;
  /** ok = ticked by the app; unknown = a reminder only. */
  state: "ok" | "not_yet" | "unknown";
  /** "Plug in the charger" (shown when not_yet). */
  hint: string | null;
}

export interface JobAction {
  label: string;
  onPress: () => void;
  disabled?: boolean;
}

export interface JobCardProps {
  /** "Prepare my case overnight". */
  title: string;
  phase: JobPhase;
  /** before: one card answering the four questions (GUIDED-FLOW section 3). */
  before?: {
    willDo: string[];
    /** Her laptop, from DurationRange. */
    duration: { low_s: number; high_s: number } | null;
    /** "Based on a speed check of this computer" | "A first guess; ...". */
    durationNote: string | null;
    needs: JobNeed[];
    willNot: string[];
    /** The one primary button. */
    start: JobAction;
    /** Behind "More options". */
    more?: JobAction[];
    /** Anything else the card must show before it starts (a notice fold, a warning). */
    extra?: ReactNode;
    /** Says the length plainly when a range alone would hide it ("This takes about two nights on this computer"). */
    headline?: string | null;
    /** A numbered plan, shown first: "Tonight", "Tomorrow morning", "Tomorrow night". */
    plan?: { when: string; what: string }[];
    /** The few things that decide whether it works, repeated beside the button so they are never below the fold. */
    remember?: string[];
    /** Why it cannot start yet (the start button is then off), with one way to check again. */
    blocked?: { why: string; recheck: JobAction } | null;
  };
  /** running / paused. */
  running?: {
    /** "Listening to voice note 12 of 41". */
    activity: string;
    steps: JobStepView[];
    timeLeft: { low_s: number; high_s: number } | null;
    /** 0..1, never moves backwards (the card clamps it). */
    fraction: number | null;
    /** "You can leave this running and go to bed." (several lines: one paragraph each) */
    meanwhile: string | string[];
    /** What the bar measures when that is not just this step: "All of tonight". */
    fractionLabel?: string;
    /** "Your case file will lock itself when this finishes." */
    lockNote: string | null;
    /** "The laptop is on battery. Plug it in." (shown above the steps) */
    warning: string | null;
    /** Running only. */
    pause?: JobAction;
    /** Paused only (the primary button then). */
    resume?: JobAction;
    /** Short jobs without pause (import, export). */
    stop?: JobAction;
    more?: JobAction[];
  };
  done?: {
    /** "Read 9,812 messages", "Transcribed 39 voice notes". */
    changes: string[];
    /** "2 voice notes couldn't be read: listen to them". */
    needsYou: JobAction[];
    /** The one next step. */
    next: JobAction;
    /** A quiet second way on ("Make another exhibit"). */
    more?: JobAction[];
    /** Extra content under the changes (a file list). */
    extra?: ReactNode;
  };
  failed?: {
    /** "The AI helper file did not finish downloading." */
    what: string;
    /** Always "Your case file is safe. Nothing was changed." */
    safe: string;
    /** One button: "Try again". */
    fix: JobAction;
    /** Error code + message, inside a "Details" fold. */
    details: string | null;
    /** A quiet way back ("Back"). */
    back?: JobAction;
  };
  /** Heading level of the title (default 2). */
  level?: 1 | 2;
}

/** The fraction the bar shows: never smaller than what it showed before, always 0..1. */
export function clampFraction(previous: number | null, next: number | null): number | null {
  if (next === null || Number.isNaN(next)) return previous;
  const n = Math.min(1, Math.max(0, next));
  return previous === null ? n : Math.max(previous, n);
}

const STEP_WORDS: Record<JobStepView["state"], string> = {
  done: "Done",
  now: "Now",
  later: "Later",
  skipped: "Skipped",
  failed: "Didn't finish",
};

/** One card, five phases. */
export function JobCard(props: JobCardProps) {
  const titleId = useId();
  const shown = useRef<number | null>(null);
  const r = props.running;
  if (props.phase === "running" || props.phase === "paused") {
    shown.current = clampFraction(shown.current, r?.fraction ?? null);
  } else if (props.phase === "before") {
    shown.current = null;
  }
  const H = props.level === 1 ? "h1" : "h2";
  return (
    <section className="jobcard" data-phase={props.phase} aria-labelledby={titleId}>
      <header className="jc-head">
        <H id={titleId} className="jc-title" tabIndex={-1} data-autofocus-heading={props.level === 1 ? true : undefined}>
          {props.title}
        </H>
        {props.phase !== "before" && <PhaseTag phase={props.phase} />}
      </header>
      <div className="jc-phase" key={props.phase}>
        {props.phase === "before" && props.before && <Before b={props.before} />}
        {(props.phase === "running" || props.phase === "paused") && r && (
          <Running r={r} paused={props.phase === "paused"} fraction={shown.current} />
        )}
        {props.phase === "done" && props.done && <Done d={props.done} />}
        {props.phase === "failed" && props.failed && <Failed f={props.failed} />}
      </div>
    </section>
  );
}

function PhaseTag({ phase }: { phase: JobPhase }) {
  const words = { before: "", running: "Working", paused: "Paused", done: "Finished", failed: "Stopped" }[phase];
  return (
    <span className={`jc-tag jc-tag-${phase}`}>
      {phase === "done" && <CheckIcon size={12} />}
      {phase === "running" && <span className="jc-pulse" aria-hidden="true" />}
      {words}
    </span>
  );
}

function Before({ b }: { b: NonNullable<JobCardProps["before"]> }) {
  const notReady = b.needs.filter((n) => n.state === "not_yet");
  const range = b.duration ? capitalise(formatDurationRange(b.duration.low_s, b.duration.high_s)) : "A few minutes";
  return (
    <div className="stack">
      {b.plan && b.plan.length > 0 && (
        <div className="jc-block jc-plan-block">
          <h3 className="jc-q">The plan</h3>
          <ol className="jc-plan">
            {b.plan.map((p) => (
              <li key={p.when}>
                <strong>{p.when}:</strong> {p.what}
              </li>
            ))}
          </ol>
        </div>
      )}
      <div className="jc-grid">
        <div className="jc-block">
          <h3 className="jc-q">What it will do</h3>
          <ul className="jc-list">
            {b.willDo.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </div>
        <div className="jc-block">
          <h3 className="jc-q">How long on this computer</h3>
          {b.headline ? (
            <>
              <p className="jc-duration">{b.headline}</p>
              <p className="jc-range">{range} of work</p>
            </>
          ) : (
            <p className="jc-duration">{range}</p>
          )}
          {b.durationNote && <p className="meta">{b.durationNote}</p>}
        </div>
        <div className="jc-block">
          <h3 className="jc-q">What it needs</h3>
          <ul className="jc-needs">
            {b.needs.map((n) => (
              <li key={n.id} className={`jc-need jc-need-${n.state}`}>
                <span className="jc-box" aria-hidden="true">
                  {n.state === "ok" ? <CheckIcon size={12} /> : null}
                </span>
                <span>
                  <span className="sr-only">{n.state === "ok" ? "Ready: " : n.state === "not_yet" ? "Not yet: " : "Remember: "}</span>
                  {n.label}
                  {n.state === "not_yet" && n.hint && <span className="jc-hint">{n.hint}</span>}
                  {n.state === "unknown" && n.hint && <span className="jc-hint jc-hint-quiet">{n.hint}</span>}
                </span>
              </li>
            ))}
          </ul>
        </div>
        <div className="jc-block">
          <h3 className="jc-q">What it will not do</h3>
          <ul className="jc-list">
            {b.willNot.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </div>
      </div>
      {b.extra}
      <div className="jc-actions">
        {b.remember && b.remember.length > 0 && (
          <p className="jc-remember">
            <strong>Remember:</strong> {b.remember.join(" · ")}
          </p>
        )}
        {b.blocked && (
          <p className="jc-blocked" role="alert">
            {b.blocked.why}
          </p>
        )}
        <button className="btn btn-primary btn-lg" onClick={b.start.onPress} disabled={b.start.disabled || !!b.blocked}>
          {b.start.label}
        </button>
        {b.blocked && (
          <button className="btn" onClick={b.blocked.recheck.onPress} disabled={b.blocked.recheck.disabled}>
            {b.blocked.recheck.label}
          </button>
        )}
        {b.more && b.more.length > 0 && <MoreOptions actions={b.more} />}
        {!b.blocked && notReady.length > 0 && (
          <span className="meta">
            You can start now. {notReady.length === 1 ? "One thing isn't ready yet" : "Some things aren't ready yet"}: see above.
          </span>
        )}
      </div>
    </div>
  );
}

function Running({ r, paused, fraction }: { r: NonNullable<JobCardProps["running"]>; paused: boolean; fraction: number | null }) {
  const pct = fraction === null ? null : Math.round(fraction * 100);
  return (
    <div className="stack">
      <p className="jc-activity" role="status" aria-live="polite">
        {r.activity}
      </p>
      {r.warning && (
        <div className="msg msg-warn" role="alert">
          {r.warning}
        </div>
      )}
      <div className="stack-sm">
        <div
          className={`progress jc-progress${pct === null && !paused ? " progress-indeterminate" : ""}`}
          role="progressbar"
          aria-label={r.fractionLabel ?? "Progress"}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={pct ?? undefined}
          data-paused={paused || undefined}
        >
          <span style={pct === null ? undefined : { width: `${pct}%` }} />
        </div>
        <p className="meta jc-left">
          {paused ? "Paused. " : ""}
          {r.timeLeft ? capitalise(formatTimeLeft(r.timeLeft.low_s, r.timeLeft.high_s)) : paused ? "" : "Working out how long this takes…"}
          {r.timeLeft && pct !== null && pct > 0 ? (r.fractionLabel ? ` · ${r.fractionLabel}: ${pct}%` : ` · ${pct}% done`) : ""}
        </p>
      </div>
      {r.steps.length > 0 && (
        <ol className="jc-steps" aria-label="Steps">
          {r.steps.map((s) => (
            <li key={s.id} className={`jc-step jc-step-${s.state}`} aria-current={s.state === "now" ? "step" : undefined}>
              <span className="jc-step-mark" aria-hidden="true">
                {s.state === "done" ? <CheckIcon size={12} /> : s.state === "skipped" ? "–" : s.state === "failed" ? "!" : null}
              </span>
              <span className="jc-step-body">
                <span className="sr-only">{STEP_WORDS[s.state]}: </span>
                <span className="jc-step-label">{s.label}</span>
                {s.note && <span className="jc-step-note">{s.note}</span>}
              </span>
            </li>
          ))}
        </ol>
      )}
      <div className="jc-meanwhile">
        {(Array.isArray(r.meanwhile) ? r.meanwhile : [r.meanwhile]).map((line) => (
          <p key={line}>{line}</p>
        ))}
        {r.lockNote && <p className="meta">{r.lockNote}</p>}
      </div>
      <div className="jc-actions">
        {paused && r.resume && (
          <button className="btn btn-primary btn-lg" onClick={r.resume.onPress} disabled={r.resume.disabled}>
            {r.resume.label}
          </button>
        )}
        {!paused && r.pause && (
          <button className="btn btn-lg" onClick={r.pause.onPress} disabled={r.pause.disabled}>
            {r.pause.label}
          </button>
        )}
        {!paused && r.stop && (
          <button className="btn" onClick={r.stop.onPress} disabled={r.stop.disabled}>
            {r.stop.label}
          </button>
        )}
        {r.more && r.more.length > 0 && <MoreOptions actions={r.more} />}
      </div>
    </div>
  );
}

function Done({ d }: { d: NonNullable<JobCardProps["done"]> }) {
  return (
    <div className="stack">
      {d.changes.length > 0 && (
        <ul className="jc-changes">
          {d.changes.map((c) => (
            <li key={c}>
              <span className="jc-check" aria-hidden="true">
                <CheckIcon size={12} />
              </span>
              {c}
            </li>
          ))}
        </ul>
      )}
      {d.extra}
      {d.needsYou.length > 0 && (
        <div className="jc-needs-you stack-sm">
          <h3 className="jc-q">Needs you</h3>
          {d.needsYou.map((n) => (
            <button key={n.label} className="btn btn-link jc-needs-you-item" onClick={n.onPress} disabled={n.disabled}>
              {n.label}
            </button>
          ))}
        </div>
      )}
      <div className="jc-actions">
        <button className="btn btn-primary btn-lg" onClick={d.next.onPress} disabled={d.next.disabled}>
          {d.next.label}
        </button>
        {d.more && d.more.length > 0 && <MoreOptions actions={d.more} />}
      </div>
    </div>
  );
}

function Failed({ f }: { f: NonNullable<JobCardProps["failed"]> }) {
  return (
    <div className="stack">
      <div className="msg msg-error" role="alert">
        <strong>{f.what}</strong> {f.safe}
      </div>
      <div className="jc-actions">
        <button className="btn btn-primary btn-lg" onClick={f.fix.onPress} disabled={f.fix.disabled}>
          {f.fix.label}
        </button>
        {f.back && (
          <button className="btn btn-quiet" onClick={f.back.onPress}>
            {f.back.label}
          </button>
        )}
      </div>
      {f.details && (
        <Details>
          <p className="mono">{f.details}</p>
        </Details>
      )}
    </div>
  );
}

function capitalise(s: string): string {
  return s.charAt(0).toUpperCase() + s.slice(1);
}
