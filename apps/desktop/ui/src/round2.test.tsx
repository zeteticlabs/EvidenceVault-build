/** Round 2 findings: the rules each fix depends on (fictional data only). */
import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { OvernightPlan, TagInfo } from "./ipc-types.ts";
import { blockedWhy, durationNote, nightPlan, nightsHeadline, planTitle, rememberLines } from "./screens/Overnight.tsx";
import { TAG_NAMES_WARNING, addKeptTags } from "./screens/MakeExhibit.tsx";
import { NO_BACKUP_WORDS } from "./screens/BringInMessages.tsx";
import { lockShortcutWords } from "./screens/FirstLaunch.tsx";
import { EXHIBIT_TAG } from "./lib/words.ts";
import { OWN_KEEP_TAG } from "./lib/patterns.ts";
import { JobCard, type JobNeed } from "./components/JobCard.tsx";

const HOUR = 3600;

function plan(low_h: number, high_h: number, download_bytes = 0): OvernightPlan {
  return {
    estimate: { low_s: low_h * HOUR, high_s: high_h * HOUR },
    download_bytes,
    speed: { source: "Defaults" },
    needs: [],
  } as unknown as OvernightPlan;
}

describe("make an exhibit: kept messages", () => {
  const tags: TagInfo[] = [
    { tag: EXHIBIT_TAG, count: 13 },
    { tag: "Checking up and tracking", count: 1 },
    { tag: OWN_KEEP_TAG, count: 2 },
  ] as TagInfo[];

  it("adds the kept tags and never unticks what she chose", () => {
    const next = addKeptTags([EXHIBIT_TAG], tags);
    expect(next.chosen).toContain(EXHIBIT_TAG);
    expect(next.chosen).toContain("Checking up and tracking");
    expect(next.chosen).toContain(OWN_KEEP_TAG);
    expect(next.added).toBe(3);
    // Pressing it again changes nothing and adds nothing.
    const again = addKeptTags(next.chosen, tags);
    expect(again.chosen).toEqual(next.chosen);
    expect(again.added).toBe(0);
  });

  it("asks her to check with her lawyer before tag names are printed", () => {
    expect(TAG_NAMES_WARNING).toMatch(/Off unless you choose it/);
    expect(TAG_NAMES_WARNING).toMatch(/lawyer/);
  });
});

describe("overnight before card: one night or two", () => {
  it("says two nights in the headline and gives a plan for the morning and the second night", () => {
    const p = plan(11, 16);
    expect(nightsHeadline(p)).toBe("This takes about two nights on this computer");
    expect(planTitle(p)).toBe("Your plan: about two nights");
    const steps = nightPlan(p);
    expect(steps.map((s) => s.when)).toEqual(["Tonight", "Tomorrow morning", "Tomorrow night"]);
    expect(steps[1]?.what).toMatch(/press Pause/);
    expect(steps[2]?.what).toMatch(/press Continue/);
    // The two-night words are no longer hidden in the small note.
    expect(durationNote(p)).not.toMatch(/two nights/);
  });

  it("keeps one night simple", () => {
    const p = plan(3.5, 5.5);
    expect(nightsHeadline(p)).toBeNull();
    expect(planTitle(p)).toBe("Tonight's plan");
    expect(nightPlan(p).map((s) => s.when)).toEqual(["Tonight", "In the morning"]);
  });

  it("asks her to stay online only when something must be downloaded", () => {
    expect(rememberLines(plan(3, 5))).not.toContain("stay online for the download");
    expect(rememberLines(plan(3, 5, 5.8e9))).toContain("stay online for the download");
    expect(nightPlan(plan(3, 5, 5.8e9))[0]?.what).toMatch(/Stay until the download finishes/);
  });

  it("will not start a download that cannot fit", () => {
    const low: JobNeed[] = [{ id: "Disk", label: "Enough free space", state: "not_yet", hint: "Free up space: about 8 GB is needed" }];
    const ok: JobNeed[] = [{ id: "Disk", label: "Enough free space", state: "ok", hint: null }];
    expect(blockedWhy(plan(3, 5, 5.8e9), low)).toMatch(/isn't enough free space.*Check again/);
    expect(blockedWhy(plan(3, 5, 5.8e9), ok)).toBeNull();
    // Nothing to download: the disk check alone does not stop it.
    expect(blockedWhy(plan(3, 5, 0), low)).toBeNull();
  });

  it("shows the plan, the reminders beside the button, and a start button that is off when blocked", () => {
    const html = renderToStaticMarkup(
      <JobCard
        title="Your plan: about two nights"
        phase="before"
        before={{
          plan: nightPlan(plan(11, 16)),
          headline: nightsHeadline(plan(11, 16)),
          remember: rememberLines(plan(11, 16, 5.8e9)),
          blocked: { why: "There isn't enough free space.", recheck: { label: "Check again", onPress: () => undefined } },
          willDo: ["Put together your morning review"],
          duration: { low_s: 11 * HOUR, high_s: 16 * HOUR },
          durationNote: null,
          needs: [],
          willNot: [],
          start: { label: "Start tonight", onPress: () => undefined },
        }}
      />,
    );
    expect(html).toContain("Tomorrow night:");
    expect(html).toContain("This takes about two nights on this computer");
    expect(html).toMatch(/Remember:.*lid open/);
    expect(html).toMatch(/<button[^>]*disabled=""[^>]*>Start tonight<\/button>/);
    expect(html).toContain("Check again");
    expect(html).not.toContain("You can start now");
  });
});

describe("words said once", () => {
  it("tells her the backup list looks again by itself", () => {
    expect(NO_BACKUP_WORDS).toMatch(/looks again by itself/);
  });

  it("names the lock shortcut on first run", () => {
    expect(lockShortcutWords(false)).toMatch(/Ctrl \+ Shift \+ L/);
    expect(lockShortcutWords(true)).toMatch(/⌘ Shift L/);
  });
});
