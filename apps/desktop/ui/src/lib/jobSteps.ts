/**
 * Step lists for the JobCard from a job's fixed stages (bringing in messages, making an
 * exhibit): stages before the current one are done, the current one is "now", the rest later.
 */
import { useRef } from "react";
import type { JobStepView } from "../components/JobCard.tsx";

/** Steps for an ordered list of stages, with `current` the stage running now (null: not started). */
export function orderedSteps<S extends string>(
  order: readonly S[],
  current: S | null,
  label: (s: S) => string,
  finished = false,
): JobStepView[] {
  const at = current === null ? -1 : order.indexOf(current);
  return order.map((s, i) => ({
    id: s,
    label: label(s),
    state: finished || i < at ? "done" : i === at ? "now" : "later",
    note: null,
  }));
}

/** Overall fraction of a staged job: whole stages done plus the share of the current one. */
export function stagedFraction<S extends string>(order: readonly S[], current: S | null, done: number, total: number): number | null {
  if (current === null) return null;
  const at = order.indexOf(current);
  if (at < 0) return null;
  const part = total > 0 ? Math.min(1, done / total) : 0;
  return (at + part) / order.length;
}

/**
 * Time left from how long a job has run and how far it got: a range (x1 to x1.5), or null
 * while it is too early to tell (under 5% or under 3 seconds).
 */
export function timeLeftFrom(elapsed_s: number, fraction: number | null): { low_s: number; high_s: number } | null {
  if (fraction === null || fraction < 0.05 || elapsed_s < 3) return null;
  if (fraction >= 1) return { low_s: 0, high_s: 30 };
  const left = (elapsed_s * (1 - fraction)) / fraction;
  return { low_s: left, high_s: Math.max(left * 1.5, left + 30) };
}

/** `timeLeftFrom` for a running job: remembers when it started. */
export function useTimeLeft(running: boolean, fraction: number | null): { low_s: number; high_s: number } | null {
  const started = useRef<number | null>(null);
  if (running && started.current === null) started.current = Date.now();
  if (!running) started.current = null;
  return running && started.current !== null ? timeLeftFrom((Date.now() - started.current) / 1000, fraction) : null;
}
