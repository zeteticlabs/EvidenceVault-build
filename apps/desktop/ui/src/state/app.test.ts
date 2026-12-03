import { describe, expect, it } from "vitest";
import type { AppState } from "../ipc-types.ts";
import { appReducer, initialAppModel } from "./app.ts";
import { filterThreads, importReducer, initialImport } from "./importWizard.ts";
import { SAMPLE_HANDLES } from "../mock/data.ts";

const app: AppState = {
  first_run: true,
  recent_vaults: [{ path: "/a", case_name: "A", last_opened_utc: "2026-01-01T00:00:00Z" }],
  settings: { auto_lock_minutes: 5, discreet_mode: false, look: "docket", default_timezone: "UTC", context_messages: 10, late_night_start_hour: 23, late_night_end_hour: 5 },
  unlocked: null,
};

describe("app reducer", () => {
  it("walks first launch → open case → case → locked", () => {
    let m = appReducer(initialAppModel, { type: "loaded", app });
    expect(m.phase).toBe("first-launch");
    m = appReducer(m, { type: "acknowledged" });
    expect(m.phase).toBe("open-case");
    m = appReducer(m, { type: "unlocked", case: { path: "/b", case_name: "B" } });
    expect(m.phase).toBe("case");
    expect(m.app?.recent_vaults[0]?.path).toBe("/b");
    m = appReducer(m, { type: "navigate", screen: "timeline", focusItem: "g1" });
    expect(m.screen).toBe("timeline");
    m = appReducer(m, { type: "locked", reason: "Idle" });
    expect(m.phase).toBe("open-case");
    expect(m.notice).toMatch(/idle/);
    expect(m.app?.unlocked).toBeNull();
  });

  it("drops a wiped case from recents", () => {
    let m = appReducer(initialAppModel, { type: "loaded", app: { ...app, first_run: false, unlocked: { path: "/a", case_name: "A" } } });
    m = appReducer(m, { type: "wiped", path: "/a" });
    expect(m.app?.recent_vaults).toEqual([]);
    expect(m.phase).toBe("open-case");
  });
});

describe("import wizard reducer", () => {
  it("goes source → password → threads → progress → done, and back on failure", () => {
    let s = importReducer(initialImport, { type: "choose", spec: { Backup: { path: "/b" } }, label: "My iPhone" });
    s = importReducer(s, { type: "need-password" });
    expect(s.step).toBe("password");
    s = importReducer(s, { type: "opened", session: { session: "s1", label: "My iPhone", kind: "MacMessagesDb", device: null, has_messages: true, whatsapp: [] } });
    expect(s.step).toBe("threads");
    s = importReducer(s, { type: "toggle", chat: "c1" });
    s = importReducer(s, { type: "toggle", chat: "c2" });
    s = importReducer(s, { type: "toggle", chat: "c1" });
    expect(s.chosen).toEqual(["c2"]);
    s = importReducer(s, { type: "started", job: "j1" });
    expect(s.step).toBe("progress");
    const other = importReducer(s, { type: "progress", progress: { job: "j2", stage: "Saving", done: 1, total: 2, message: null } });
    expect(other.progress).toBeNull();
    const failed = importReducer(s, { type: "failed", error: { code: "Cancelled", message: "Stopped." } });
    expect(failed.step).toBe("threads");
    expect(failed.chosen).toEqual(["c2"]);
  });

  it("searches threads by name, number digits or email", () => {
    const threads = SAMPLE_HANDLES.map((h, i) => ({
      chat_guid: `c${i}`, chat_identifier: h.raw, display_name: null, is_group: false, service: "Sms" as const,
      participants: [h], message_count: 10 - i, first_utc: null, last_utc: null,
    }));
    expect(filterThreads(threads, "alex").map((t) => t.chat_guid)).toEqual(["c0"]);
    expect(filterThreads(threads, "555-0108").map((t) => t.chat_guid)).toEqual(["c1"]);
    expect(filterThreads(threads, "example.com").map((t) => t.chat_guid)).toEqual(["c2"]);
    expect(filterThreads(threads, "")).toHaveLength(threads.length);
  });
});
