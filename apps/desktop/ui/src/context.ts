/** Shared app context: the model, its dispatcher and handy derived values. */
import { createContext, useContext } from "react";
import type { Dispatch } from "react";
import type { OpenCase, Settings } from "./ipc-types.ts";
import type { AppAction, AppModel, CaseScreen } from "./state/app.ts";

/** What every screen can reach. */
export interface AppCtx {
  model: AppModel;
  dispatch: Dispatch<AppAction>;
  settings: Settings;
  openCase: OpenCase | null;
  /** Navigate inside the open case. */
  go: (screen: CaseScreen, focusItem?: string | null) => void;
  /** Saves settings (applies the look at once). */
  saveSettings: (s: Settings) => Promise<void>;
  /** Locks the case now. */
  lock: () => Promise<void>;
  isMock: boolean;
}

/** React context for `AppCtx`. */
export const AppContext = createContext<AppCtx | null>(null);

/** Reads the app context; throws if used outside the provider. */
export function useApp(): AppCtx {
  const c = useContext(AppContext);
  if (!c) throw new Error("useApp outside AppContext");
  return c;
}
