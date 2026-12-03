import { useCallback, useEffect, useMemo, useReducer, useRef, useState } from "react";
import { api } from "./api.ts";
import { AppContext, useApp, type AppCtx } from "./context.ts";
import type { Settings } from "./ipc-types.ts";
import { appReducer, initialAppModel, type CaseScreen } from "./state/app.ts";
import { applyLook } from "./theme/apply.ts";
import { DEFAULT_LOOK } from "./theme/tokens.ts";
import { isMacPlatform, systemTimeZone } from "./lib/format.ts";
import { FirstLaunch } from "./screens/FirstLaunch.tsx";
import { OpenCaseScreen } from "./screens/OpenCase.tsx";
import { CaseHomeScreen } from "./screens/CaseHome.tsx";
import { BringInMessages } from "./screens/BringInMessages.tsx";
import { AddDocuments } from "./screens/AddDocuments.tsx";
import { TimelineScreen } from "./screens/Timeline.tsx";
import { MakeExhibit } from "./screens/MakeExhibit.tsx";
import { SettingsScreen } from "./screens/Settings.tsx";
import { AskScreen } from "./screens/Ask.tsx";
import { OvernightScreen } from "./screens/Overnight.tsx";
import { MorningReviewScreen } from "./screens/MorningReview.tsx";
import { RecordingScreen } from "./screens/Recording.tsx";
import { clearChat } from "./state/assistant.ts";
import { forgetReviewPlace } from "./state/reviewPlace.ts";
import { CheckIcon, LockIcon } from "./components/icons.tsx";
import { Dialog } from "./components/ui.tsx";
import { adoptJob, lockHint, resetJobs, runningKinds, useJobs, type JobKind } from "./state/jobs.ts";
import { CASE_SCREENS } from "./state/app.ts";
import { PATH_STEPS, PATH_TOOLS, clearCaseHome, refreshCaseHome, stepForScreen, useCaseHome } from "./state/path.ts";

/**
 * Keyboard: Cmd/Ctrl + 1-5 open the five steps, 6-8 the tools, 0 Case home
 * (docs/OVERNIGHT.md section 1.1).
 */
const NAV: Array<{ screen: CaseScreen; label: string; key: string }> = [
  { screen: "home", label: "Case home", key: "0" },
  ...PATH_STEPS.map((s) => ({ screen: s.screen, label: s.label, key: String(s.number) })),
  ...PATH_TOOLS.map((t, i) => ({ screen: t.screen, label: t.label, key: String(6 + i) })),
];

const DEFAULT_SETTINGS: Settings = {
  auto_lock_minutes: 5,
  discreet_mode: false,
  look: DEFAULT_LOOK,
  default_timezone: systemTimeZone(),
  context_messages: 10,
  late_night_start_hour: 23,
  late_night_end_hour: 5,
};

const SCREENS = new Set<CaseScreen>(CASE_SCREENS);

/** The whole app: decides between first launch, open-a-case, and the case screens. */
export function App() {
  const [model, dispatch] = useReducer(appReducer, initialAppModel);
  const [isMock, setIsMock] = useState(false);
  const settings = model.app?.settings ?? DEFAULT_SETTINGS;
  const openCase = model.app?.unlocked ?? null;

  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const mock = await api.isMock();
        const app = await api.appState();
        if (!alive) return;
        setIsMock(mock);
        const wanted = mock ? new URLSearchParams(location.search).get("screen") : null;
        dispatch({ type: "loaded", app, screen: wanted && SCREENS.has(wanted as CaseScreen) ? (wanted as CaseScreen) : null });
        // Mock only: `&focus=` opens that item (e.g. `?screen=recording&focus=rec-soccer@64000`).
        const focus = mock ? new URLSearchParams(location.search).get("focus") : null;
        if (focus && wanted && SCREENS.has(wanted as CaseScreen) && app.unlocked) dispatch({ type: "navigate", screen: wanted as CaseScreen, focusItem: focus });
      } catch (e) {
        dispatch({ type: "load-failed", message: (e as { message?: string }).message ?? "The app could not start." });
      }
    })();
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => applyLook(settings.look), [settings.look]);

  useEffect(() => {
    void api.setWindowTitle(settings.discreet_mode ? "Notes" : "Evidence Vault").catch(() => undefined);
  }, [settings.discreet_mode]);

  useEffect(() => {
    let off: (() => void) | null = null;
    void api.on("locked", (e) => {
      resetJobs();
      clearChat();
      clearCaseHome();
      forgetReviewPlace();
      dispatch({ type: "locked", reason: e.reason });
    }).then((f) => {
      off = f;
    });
    return () => off?.();
  }, []);

  // Activity pings for auto-lock, at most one every 30 seconds.
  const lastPing = useRef(0);
  useEffect(() => {
    if (!openCase) return;
    const ping = () => {
      const now = Date.now();
      if (now - lastPing.current < 30_000) return;
      lastPing.current = now;
      void api.activity().catch(() => undefined);
    };
    const evs = ["keydown", "mousedown", "mousemove", "wheel", "touchstart"] as const;
    evs.forEach((e) => window.addEventListener(e, ping, { passive: true }));
    return () => evs.forEach((e) => window.removeEventListener(e, ping));
  }, [openCase]);

  const go = useCallback((screen: CaseScreen, focusItem: string | null = null) => {
    dispatch({ type: "navigate", screen, focusItem });
  }, []);

  const saveSettings = useCallback(async (s: Settings) => {
    dispatch({ type: "settings", settings: s });
    const saved = await api.settingsSet(s);
    dispatch({ type: "settings", settings: saved });
  }, []);

  // Hide the case first, then tell the backend: the lock screen must appear at once, even
  // while a long check or export still holds the case for a moment.
  const lock = useCallback(async () => {
    resetJobs();
    clearChat();
    clearCaseHome();
    forgetReviewPlace();
    dispatch({ type: "locked", reason: "User" });
    try {
      await api.vaultLock();
    } catch {
      // The case is already hidden; the backend locks itself on its next idle check.
    }
  }, []);

  // Cmd/Ctrl + 0-8 move between screens; Cmd/Ctrl + Shift + L locks.
  useEffect(() => {
    if (model.phase !== "case") return;
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey) return;
      const n = NAV.find((x) => x.key === e.key);
      if (n && !e.shiftKey) {
        e.preventDefault();
        go(n.screen);
      } else if (e.shiftKey && e.key.toLowerCase() === "l") {
        e.preventDefault();
        void lock();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [model.phase, go, lock]);

  const ctx: AppCtx = useMemo(
    () => ({ model, dispatch, settings, openCase, go, saveSettings, lock, isMock }),
    [model, settings, openCase, go, saveSettings, lock, isMock],
  );

  return (
    <AppContext.Provider value={ctx}>
      {renderPhase(ctx)}
      <CloseGuard />
    </AppContext.Provider>
  );
}

function renderPhase(ctx: AppCtx) {
  const { model } = ctx;
  switch (model.phase) {
    case "loading":
      return (
        <div className="center-page" aria-busy="true">
          <p className="meta">Opening…</p>
        </div>
      );
    case "error":
      return (
        <div className="center-page">
          <div className="center-col">
            <h1>The app could not start</h1>
            <p className="lede">{model.error}</p>
            <div>
              <button className="btn btn-primary" onClick={() => location.reload()}>
                Try again
              </button>
            </div>
          </div>
        </div>
      );
    case "first-launch":
      return <FirstLaunch />;
    case "open-case":
      return <OpenCaseScreen />;
    case "case":
      return <Shell />;
  }
}

/** The sidebar entry each kind of job belongs to. */
const JOB_SCREEN: Record<JobKind, CaseScreen> = {
  import: "import",
  documents: "documents",
  export: "exhibit",
  overnight: "overnight",
  speedTest: "overnight",
  speechDownload: "settings",
  recordingsAdd: "import",
  recordingsListen: "import",
};

function Shell() {
  const { model, go, lock, settings, openCase } = useApp();
  const discreet = settings.discreet_mode;
  const jobs = useJobs();
  const running = runningKinds(jobs);
  const isMac = isMacPlatform();
  const home = useCaseHome();
  const here = stepForScreen(model.screen);
  const runningCount = running.length;

  // The path follows what changed: every screen change and every job that ends.
  useEffect(() => {
    void refreshCaseHome();
  }, [model.screen, runningCount]);

  // A review still running in the backend (the window was reopened): follow it again.
  useEffect(() => {
    void api
      .overnightStatus()
      .then((st) => {
        if (st.job) void adoptJob("overnight", st.job, { fresh: false }, st.progress);
      })
      .catch(() => undefined);
  }, []);

  const busyOn = (screen: CaseScreen) =>
    running.some((k) => JOB_SCREEN[k] === screen) && (
      <span className="nav-busy">
        <span className="sr-only">, still working</span>
        <span aria-hidden="true">Working…</span>
      </span>
    );
  const shortcut = (label: string, key: string) => (isMac ? `${label} (⌘${key})` : `${label} (Ctrl+${key})`);

  return (
    <div className="shell">
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      <nav className="sidebar" aria-label="Case">
        <div className="sidebar-case">
          <div className="sidebar-label">{discreet ? "Notes" : "Case"}</div>
          <div className="sidebar-case-name">{discreet ? "Notebook" : openCase?.case_name}</div>
        </div>
        <button
          className="nav-item nav-home"
          aria-current={model.screen === "home" ? "page" : undefined}
          onClick={() => go("home")}
          aria-keyshortcuts="Meta+0 Control+0"
          title={shortcut("Case home", "0")}
        >
          Case home
        </button>
        <h2 className="nav-heading" id="path-heading">
          Your steps
        </h2>
        <ol className="nav nav-path" aria-labelledby="path-heading">
          {PATH_STEPS.map((s) => {
            const st = home?.path.steps.find((x) => x.id === s.id);
            const finished = st?.state === "Done" || st?.state === "Skipped";
            const isNext = home?.path.next === s.id;
            const isHere = here === s.id;
            return (
              <li key={s.id}>
                <button
                  className="nav-item nav-step"
                  data-state={finished ? "done" : isNext ? "next" : "todo"}
                  aria-current={isHere ? "step" : undefined}
                  onClick={() => go(s.screen)}
                  aria-keyshortcuts={`Meta+${s.number} Control+${s.number}`}
                  title={shortcut(s.label, String(s.number))}
                >
                  <span className="nav-mark" aria-hidden="true">
                    {finished ? <CheckIcon /> : s.number}
                  </span>
                  <span className="nav-text">
                    <span className="nav-label">{s.label}</span>
                    {isHere ? (
                      <span className="nav-note nav-here">You are here</span>
                    ) : isNext ? (
                      <span className="nav-note">Next</span>
                    ) : null}
                    {busyOn(s.screen)}
                    <span className="sr-only">
                      {finished ? (st?.state === "Skipped" ? ", skipped" : ", done") : isNext ? ", next step" : ""}
                    </span>
                  </span>
                </button>
              </li>
            );
          })}
        </ol>
        <ul className="nav nav-tools" aria-label="Tools">
          {PATH_TOOLS.map((t, i) => (
            <li key={t.screen}>
              <button
                className="nav-item"
                aria-current={model.screen === t.screen ? "page" : undefined}
                onClick={() => go(t.screen)}
                aria-keyshortcuts={`Meta+${6 + i} Control+${6 + i}`}
                title={shortcut(t.label, String(6 + i))}
              >
                {t.label}
                {busyOn(t.screen)}
              </button>
            </li>
          ))}
        </ul>
        <div className="sidebar-foot">
          <p className="sidebar-status">
            <LockIcon />
            <span>
              Only on this computer
              <br />
              {settings.auto_lock_minutes > 0 ? `Locks after ${settings.auto_lock_minutes} min idle` : "Auto-lock is off"}
            </span>
          </p>
          <button
            className="nav-item"
            onClick={() => void lock()}
            aria-keyshortcuts="Meta+Shift+L Control+Shift+L"
            title={isMac ? "Lock now (⌘⇧L)" : "Lock now (Ctrl+Shift+L)"}
          >
            Lock now
          </button>
          {running.length > 0 && (
            <p className="meta" role="status">
              {lockHint(running)}
            </p>
          )}
        </div>
      </nav>
      <main id="main" className="main" tabIndex={-1}>
        {model.screen === "home" && <CaseHomeScreen />}
        {model.screen === "import" && <BringInMessages />}
        {model.screen === "documents" && <AddDocuments />}
        {model.screen === "timeline" && <TimelineScreen />}
        {model.screen === "ask" && <AskScreen />}
        {model.screen === "overnight" && <OvernightScreen />}
        {model.screen === "review" && <MorningReviewScreen />}
        {model.screen === "exhibit" && <MakeExhibit />}
        {model.screen === "settings" && <SettingsScreen />}
        {model.screen === "recording" && <RecordingScreen key={model.focusItem ?? ""} />}
      </main>
    </div>
  );
}

/**
 * The close guard (docs/GUIDED-FLOW.md): pressing X or Alt+F4 while a long job runs asks first.
 * "Keep it running" (the one primary button) puts the window on the taskbar; "Close anyway"
 * quits, and the job picks up again next time.
 */
function CloseGuard() {
  const [message, setMessage] = useState<string | null>(null);
  useEffect(() => {
    let off: (() => void) | null = null;
    let alive = true;
    void api
      .on("close-requested", (e) => setMessage(e.message))
      .then((f) => {
        if (alive) off = f;
        else f();
      });
    return () => {
      alive = false;
      off?.();
    };
  }, []);
  if (!message) return null;
  const keep = () => {
    setMessage(null);
    void api.windowMinimize().catch(() => undefined);
  };
  return (
    <Dialog title="The app is still working" onClose={() => setMessage(null)}>
      <p>{message}</p>
      <div className="row">
        <button className="btn btn-primary" onClick={keep}>
          Keep it running
        </button>
        <button className="btn" onClick={() => void api.appCloseAnyway().catch(() => undefined)}>
          Close anyway
        </button>
      </div>
    </Dialog>
  );
}
