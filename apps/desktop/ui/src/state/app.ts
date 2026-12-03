/** App-level state: which screen is showing, the open case, settings. Pure reducer. */
import type { AppState, LockReason, OpenCase, Settings } from "../ipc-types.ts";

/** Screens inside an open case (docs/OVERNIGHT.md section 1.1). */
export type CaseScreen =
  | "home"
  | "import"
  | "documents"
  | "overnight"
  | "review"
  | "exhibit"
  | "timeline"
  | "ask"
  | "settings"
  /** One recording's page (not a step or a tool: opened from the others). */
  | "recording";

/** Every case screen (the mock's `?screen=` accepts these). */
export const CASE_SCREENS: readonly CaseScreen[] = ["home", "import", "documents", "overnight", "review", "exhibit", "timeline", "ask", "settings", "recording"];

/** What the Open screen says after the case locked, by reason. */
export function lockNotice(reason: LockReason): string {
  if (reason === "Idle") return "Your case locked itself because the computer was idle. Enter your passphrase to continue.";
  if (reason === "OvernightDone") {
    return "Your overnight review is ready. Your case file locked itself to keep it private. Enter your passphrase to read it.";
  }
  return "Your case is locked.";
}

/** Where the app is. */
export type Phase = "loading" | "first-launch" | "open-case" | "case" | "error";

/** Everything App needs to decide what to draw. */
export interface AppModel {
  phase: Phase;
  screen: CaseScreen;
  app: AppState | null;
  /** Shown once on the Open screen after a lock, in words. */
  notice: string | null;
  error: string | null;
  /** Timeline item to select when the timeline opens (from "See your timeline" etc.). */
  focusItem: string | null;
}

/** Everything that can happen to the app model. */
export type AppAction =
  | { type: "loaded"; app: AppState; screen?: CaseScreen | null }
  | { type: "load-failed"; message: string }
  | { type: "acknowledged" }
  | { type: "unlocked"; case: OpenCase }
  | { type: "locked"; reason: LockReason }
  | { type: "wiped"; path: string }
  | { type: "navigate"; screen: CaseScreen; focusItem?: string | null }
  | { type: "settings"; settings: Settings }
  | { type: "dismiss-notice" };

/** Starting model before `app_state` answers. */
export const initialAppModel: AppModel = {
  phase: "loading",
  screen: "home",
  app: null,
  notice: null,
  error: null,
  focusItem: null,
};

function phaseFor(app: AppState): Phase {
  if (app.first_run) return "first-launch";
  return app.unlocked ? "case" : "open-case";
}

/** The app reducer. */
export function appReducer(m: AppModel, a: AppAction): AppModel {
  switch (a.type) {
    case "loaded":
      return { ...m, app: a.app, phase: phaseFor(a.app), screen: a.screen ?? "home", error: null };
    case "load-failed":
      return { ...m, phase: "error", error: a.message };
    case "acknowledged":
      if (!m.app) return m;
      return { ...m, app: { ...m.app, first_run: false }, phase: m.app.unlocked ? "case" : "open-case" };
    case "unlocked": {
      if (!m.app) return m;
      const recent = [
        { path: a.case.path, case_name: a.case.case_name, last_opened_utc: new Date().toISOString() },
        ...m.app.recent_vaults.filter((r) => r.path !== a.case.path),
      ];
      return {
        ...m,
        app: { ...m.app, unlocked: a.case, recent_vaults: recent },
        phase: "case",
        screen: "home",
        notice: null,
        focusItem: null,
      };
    }
    case "locked":
      if (!m.app) return m;
      return {
        ...m,
        app: { ...m.app, unlocked: null },
        phase: "open-case",
        screen: "home",
        focusItem: null,
        notice: lockNotice(a.reason),
      };
    case "wiped":
      if (!m.app) return m;
      return {
        ...m,
        app: {
          ...m.app,
          unlocked: null,
          recent_vaults: m.app.recent_vaults.filter((r) => r.path !== a.path),
        },
        phase: "open-case",
        screen: "home",
        notice: "The case was permanently deleted from this computer.",
      };
    case "navigate":
      return { ...m, screen: a.screen, focusItem: a.focusItem ?? null };
    case "settings":
      if (!m.app) return m;
      return { ...m, app: { ...m.app, settings: a.settings } };
    case "dismiss-notice":
      return { ...m, notice: null };
  }
}
