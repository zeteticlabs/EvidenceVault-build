/**
 * The guided path (docs/OVERNIGHT.md section 1): the five numbered steps, which screen each
 * opens, and the latest `CaseHome` the sidebar and Case home draw from. The backend decides
 * which steps are done; the UI decides "You are here" from the open screen.
 */
import { useSyncExternalStore } from "react";
import { api } from "../api.ts";
import type { CaseHome, CasePath, OvernightRunInfo, PathStep, PathStepId } from "../ipc-types.ts";
import type { CaseScreen } from "./app.ts";
import { STEP1_LABEL } from "../lib/recordings.ts";

/** The steps in order, with her words and the screen each opens. */
export const PATH_STEPS: ReadonlyArray<{ id: PathStepId; number: number; label: string; screen: CaseScreen }> = [
  { id: "Messages", number: 1, label: STEP1_LABEL, screen: "import" },
  { id: "Documents", number: 2, label: "Add your documents (optional)", screen: "documents" },
  { id: "Overnight", number: 3, label: "Prepare my case overnight", screen: "overnight" },
  { id: "Review", number: 4, label: "Read your morning review", screen: "review" },
  { id: "Exhibit", number: 5, label: "Make an exhibit", screen: "exhibit" },
];

/** The tools below the path. */
export const PATH_TOOLS: ReadonlyArray<{ label: string; screen: CaseScreen }> = [
  { label: "Timeline", screen: "timeline" },
  { label: "Ask your records", screen: "ask" },
  { label: "Settings", screen: "settings" },
];

/** The step a screen belongs to (null for Case home and the tools). */
export function stepForScreen(screen: CaseScreen): PathStepId | null {
  return PATH_STEPS.find((s) => s.screen === screen)?.id ?? null;
}

/** The screen a step opens. */
export function screenForStep(id: PathStepId): CaseScreen {
  return PATH_STEPS.find((s) => s.id === id)?.screen ?? "home";
}

/** A step's label in her words. */
export function stepLabel(id: PathStepId): string {
  return PATH_STEPS.find((s) => s.id === id)?.label ?? id;
}

/** The label without "(optional)", for buttons ("Next: Add your documents"). */
export function stepAction(id: PathStepId): string {
  return stepLabel(id).replace(/ \(optional\)$/, "");
}

/** True when a step shows a check (done or skipped). */
export function stepFinished(s: PathStep | undefined): boolean {
  return s?.state === "Done" || s?.state === "Skipped";
}

/**
 * True when the overnight run needs her to press Continue: paused or stopped, or "Running"
 * with no live job (the app or the computer stopped). `liveJob` is the job the app follows.
 */
export function needsContinue(run: OvernightRunInfo | null, liveJob: boolean): boolean {
  if (!run) return false;
  if (run.state === "Paused" || run.state === "Stopped" || run.state === "Failed") return true;
  return run.state === "Running" && !liveJob;
}

/** One sentence on Case home saying where she is (GUIDED-FLOW section 1). */
export function homeSentence(home: CaseHome): string {
  const path = home.path;
  const step = (id: PathStepId) => path.steps.find((s) => s.id === id);
  const overnight = step("Overnight");
  if (home.overview.message_count === 0 && path.next === "Messages") {
    return home.overview.document_count > 0
      ? "Your case has documents but no messages yet. Start by bringing in the messages and recordings from your iPhone."
      : "Your case is ready. Start by bringing in the messages and recordings from your iPhone.";
  }
  switch (path.next) {
    case "Messages":
      return "Start by bringing in the messages and recordings from your iPhone.";
    case "Documents":
      return "You have brought in your messages. Next, add any letters, emails or screenshots you have, or skip this step.";
    case "Overnight":
      if (home.overnight?.state === "Running") {
        return "Your overnight review is running. You can leave it and come back in the morning.";
      }
      if (home.overnight && ["Paused", "Stopped", "Failed"].includes(home.overnight.state)) {
        return "Your overnight review did not finish. Press Continue tonight to carry on from where it stopped.";
      }
      if (overnight?.detail && /new messages/i.test(overnight.detail)) {
        return "New messages came in since your last review. Let the app read through your case again tonight.";
      }
      return "You have brought in your messages. Next, let the app read through them overnight.";
    case "Review":
      return "Your overnight review is ready. Read it when you have a quiet moment.";
    case "Exhibit":
      return "You have read your morning review. When you are ready, make an exhibit for your lawyer.";
    case null:
      return "Every step is done. You can make another exhibit or look through your timeline at any time.";
  }
}

/** The path when nothing is known yet (before `case_overview` answers). */
export const EMPTY_PATH: CasePath = {
  steps: PATH_STEPS.map((s) => ({ id: s.id, number: s.number, state: "Todo", detail: null })),
  next: "Messages",
};

let home: CaseHome | null = null;
let loading: Promise<void> | null = null;
const subscribers = new Set<() => void>();

function publish(next: CaseHome | null): void {
  home = next;
  for (const s of subscribers) s();
}

/** Reads `case_overview` again (after navigation, a finished job or a decision). */
export function refreshCaseHome(): Promise<void> {
  if (loading) return loading;
  loading = api
    .caseOverview()
    .then(publish, () => undefined)
    .finally(() => {
      loading = null;
    });
  return loading;
}

/** Forgets the case (it locked). */
export function clearCaseHome(): void {
  publish(null);
}

/** Puts a fresh `CaseHome` in the store (Case home loads it itself). */
export function setCaseHome(h: CaseHome): void {
  publish(h);
}

/** The latest case home, or null before it loads. */
export function caseHomeSnapshot(): CaseHome | null {
  return home;
}

function subscribe(cb: () => void): () => void {
  subscribers.add(cb);
  return () => subscribers.delete(cb);
}

/** The latest case home, re-rendering when it changes. */
export function useCaseHome(): CaseHome | null {
  return useSyncExternalStore(subscribe, caseHomeSnapshot, caseHomeSnapshot);
}
