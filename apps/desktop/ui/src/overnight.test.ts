import { describe, expect, it } from "vitest";
import { api, runJob, setBackend } from "./api.ts";
import { createMockBackend } from "./mock/backend.ts";
import { DEFAULT_SPEED, estimateBase, estimateRange, roundRange } from "./mock/overnight.ts";
import { formatDurationRange, formatTimeLeft } from "./lib/format.ts";
import { FIRST_SHOWN, applyDecision, shownCount } from "./screens/MorningReview.tsx";
import { lateNightSentence } from "./screens/PatternCounts.tsx";
import { willDoLines } from "./screens/Overnight.tsx";
import { homeSentence, needsContinue } from "./state/path.ts";
import { lockHint } from "./state/jobs.ts";
import type { OvernightCounts, OvernightDone, OvernightPlan, OvernightRunInfo, TimelineQuery } from "./ipc-types.ts";

const SAMPLE = "/Users/example/Evidence Vault/Example custody case";
const PASS = "example passphrase";
const q = (over: Partial<TimelineQuery> = {}): TimelineQuery => ({
  text: null, chat_guids: [], handle_keys: [], kinds: [], since: null, until: null, tag: null,
  cursor: null, direction: "Forward", limit: 1000, ...over,
});
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

const COUNTS: OvernightCounts = {
  messages: 3000, months: 14, batches: 40, voice_notes: 24, documents_to_read: 12, document_pages_to_read: 12,
  voice_notes_to_transcribe: 20, voice_minutes: 30, questions: 8,
};

describe("time ranges in words", () => {
  it("never gives a single best-case number", () => {
    expect(formatDurationRange(30, 50)).toBe("less than a minute");
    expect(formatDurationRange(600, 900)).toBe("about 10 to 15 minutes");
    expect(formatDurationRange(2700, 5400)).toBe("about 45 minutes to 1½ hours");
    expect(formatDurationRange(3.5 * 3600, 5 * 3600)).toBe("about 3½ to 5 hours");
    expect(formatTimeLeft(7200, 10800)).toBe("about 2 to 3 hours left");
  });

  it("rounds outward: the low end down and the high end up", () => {
    expect(formatDurationRange(3.6 * 3600, 4.9 * 3600)).toBe("about 3½ to 5 hours");
    expect(roundRange(4000, 5000)).toEqual({ low_s: 3600, high_s: 5400 });
    expect(roundRange(400, 700)).toEqual({ low_s: 300, high_s: 900 });
  });

  it("estimates the overnight run as base x 1.1 to x 1.5 on her laptop's default speed", () => {
    const base = estimateBase(COUNTS, DEFAULT_SPEED);
    const r = estimateRange(COUNTS, DEFAULT_SPEED);
    expect(r.low_s).toBeLessThanOrEqual(base * 1.1);
    expect(r.high_s).toBeGreaterThanOrEqual(base * 1.5);
    expect(r.high_s).toBeGreaterThan(r.low_s);
    // A case this size is an overnight job on an 4-core 15 W laptop CPU, not minutes.
    expect(base).toBeGreaterThan(3600);
    const none = { ...COUNTS, questions: 0, batches: 0, documents_to_read: 0, document_pages_to_read: 0, voice_notes_to_transcribe: 0, voice_minutes: 0 };
    expect(estimateBase(none, DEFAULT_SPEED)).toBe(0);
  });
});

describe("plain sentences", () => {
  it("names the late-night hours", () => {
    expect(lateNightSentence(23, 5)).toBe("Late night here means 11 PM to 5 AM.");
  });

  it("lists what the run will do, ending with the review", () => {
    const plan = { counts: COUNTS, download_bytes: 0 } as OvernightPlan;
    const lines = willDoLines(plan);
    expect(lines.at(-1)).toBe("Put together your morning review");
    expect(lines.some((l) => l.startsWith("Listen to 20 voice notes"))).toBe(true);
    expect(lines.some((l) => l.includes("Download"))).toBe(false);
    expect(willDoLines({ ...plan, download_bytes: 5_000_000_000 })[0]).toMatch(/^Download the AI helper files/);
  });

  it("says locking pauses the overnight review but stops other jobs", () => {
    expect(lockHint(["overnight"])).toBe("Locking now pauses the overnight review. Everything it finished is kept.");
    expect(lockHint(["export", "overnight"])).toMatch(/^Locking now stops: making an exhibit\. Nothing half-done is kept\. Locking now pauses/);
    expect(lockHint([])).toBe("");
  });

  it("asks her to continue only when a run stopped", () => {
    const run = { state: "Running" } as OvernightRunInfo;
    expect(needsContinue(null, false)).toBe(false);
    expect(needsContinue(run, true)).toBe(false);
    expect(needsContinue(run, false)).toBe(true);
    expect(needsContinue({ ...run, state: "Paused" }, false)).toBe(true);
    expect(needsContinue({ ...run, state: "Finished" }, false)).toBe(false);
  });
});

describe("review folds", () => {
  it("shows five items before Show more", () => {
    expect(FIRST_SHOWN).toBe(5);
    expect(shownCount(3, false)).toBe(3);
    expect(shownCount(12, false)).toBe(5);
    expect(shownCount(12, true)).toBe(12);
  });
});

describe("the guided path and the overnight run (mock)", () => {
  it("skips documents, runs, pauses, continues, locks and opens the review", async () => {
    setBackend(createMockBackend({ timeScale: 0.01, params: "?screen=home" }));
    await api.acknowledgeDisclaimer();

    let home = await api.caseOverview();
    expect(home.path.next).toBe("Overnight");
    expect(homeSentence(home)).toMatch(/overnight/);
    const skipped = await api.pathSkipDocuments(true);
    // The sample already has documents, so the step stays Done; skipping never un-ticks it.
    expect(skipped.steps.find((s) => s.id === "Documents")?.state).toBe("Done");

    // First night: pause after the first progress event.
    const paused = await new Promise<OvernightDone>((resolve) => {
      let asked = false;
      void runJob(
        () => api.overnightStart(true),
        "overnight-progress",
        "overnight-done",
        () => {
          if (!asked) {
            asked = true;
            void api.overnightPause();
          }
        },
        resolve,
      );
    });
    expect(paused.outcome).toBe("Paused");
    expect(paused.locks_now).toBe(false);
    const status = await api.overnightStatus();
    expect(status.job).toBeNull();
    expect(needsContinue(status.run, false)).toBe(true);
    expect(homeSentence(await api.caseOverview())).toMatch(/^Your overnight review did not finish/);

    // Continue: it picks up where it stopped and finishes.
    const done = await new Promise<OvernightDone>((resolve) => {
      void runJob(() => api.overnightStart(false), "overnight-progress", "overnight-done", () => {}, resolve);
    });
    expect(done.outcome).toBe("Finished");
    expect(done.locks_now).toBe(true);
    expect(done.changes.length).toBeGreaterThan(0);

    // The case file locks itself after the done event.
    await wait(200);
    expect((await api.appState()).unlocked).toBeNull();

    await api.vaultOpen(SAMPLE, PASS);
    home = await api.caseOverview();
    expect(home.path.next).toBe("Review");
    const review = await api.reviewGet();
    expect(review).not.toBeNull();
    expect(review?.ai_notice).toBeTruthy();
  }, 30_000);

  it("Keep adds the pattern's tag, Undo takes it away, Not relevant leaves no tag", async () => {
    setBackend(createMockBackend({ timeScale: 0.01, params: "?screen=review" }));
    await api.acknowledgeDisclaimer();
    let review = await api.reviewGet();
    expect(review).not.toBeNull();
    if (!review) return;
    const pending = review.patterns.candidates.find((c) => c.state === "Pending");
    expect(pending).toBeDefined();
    if (!pending) return;
    const category = review.patterns.categories.find((c) => c.id === pending.category);
    expect(category).toBeDefined();
    const tagged = async () => (await api.timeline(q({ tag: category?.tag ?? "" }))).items.length;
    const before = await tagged();

    const kept = await api.reviewDecide(pending.id, "Keep");
    expect(kept.state).toBe("Kept");
    expect(await tagged()).toBe(before + 1);
    review = applyDecision(review, kept);
    expect(review.patterns.kept).toBeGreaterThanOrEqual(1);

    const undone = await api.reviewDecide(pending.id, "Undo");
    expect(undone.state).toBe("Pending");
    expect(await tagged()).toBe(before);

    const dropped = await api.reviewDecide(pending.id, "NotRelevant");
    expect(dropped.state).toBe("NotRelevant");
    expect(await tagged()).toBe(before);
    review = applyDecision(review, dropped);
    expect(review.patterns.not_relevant).toBeGreaterThanOrEqual(1);
  });
});
