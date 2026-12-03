/** Round 1 hardening: words and small rules the findings asked for (fictional data only). */
import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import type { AnswerSource, OvernightPlan, PatternCandidate, PowerStatus, TagInfo } from "./ipc-types.ts";
import { OVERNIGHT_WORDS, meanwhileLines, needsFrom } from "./screens/Overnight.tsx";
import { HEARD_NOT_TYPED, SAVE_COPY_UNLOCKED, chipWords, keptTag } from "./screens/MorningReview.tsx";
import { OWN_KEEP_TAG, PATTERN_CATEGORIES, PATTERN_TAGS } from "./lib/patterns.ts";
import { EXHIBIT_TAG, EXHIBIT_TAG_NAME, tagName } from "./lib/words.ts";
import { keptTags } from "./screens/MakeExhibit.tsx";
import { skippedFix } from "./screens/AddDocuments.tsx";
import { formatWeekdayDateTime } from "./lib/format.ts";
import { Steps } from "./components/ui.tsx";
import { JobCard } from "./components/JobCard.tsx";

const TZ = "America/Chicago";

describe("overnight card words", () => {
  it("asks her to stay during the download, then says she can go to bed, not to close it and how to lock the screen", () => {
    const dl = meanwhileLines(true);
    expect(dl[0]).toMatch(/about 10-45 minutes/);
    expect(dl).toContain(OVERNIGHT_WORDS.dontClose);
    const night = meanwhileLines(false);
    expect(night[0]).toMatch(/go to bed/);
    expect(night.join(" ")).toMatch(/Windows key \+ L/);
    expect(night).toContain("Don't close this window. You can minimise it.");
  });

  it("labels the bar as all of tonight", () => {
    const html = renderToStaticMarkup(
      <JobCard
        title="Reading through your case"
        phase="running"
        running={{
          activity: "Downloading the AI helper: 3.4 of 5.2 GB",
          steps: [],
          timeLeft: { low_s: 3600, high_s: 7200 },
          fraction: 0.02,
          fractionLabel: "All of tonight",
          meanwhile: meanwhileLines(true),
          lockNote: null,
          warning: null,
        }}
      />,
    );
    expect(html).toContain("All of tonight: 2%");
    expect(html).not.toContain("% done");
  });

  it("re-judges free space only when the AI files and the case are on the same drive", () => {
    const plan = {
      download_bytes: 5_200_000_000,
      needs: [{ id: "Disk", label: "Enough free space", state: "NotYet", hint: "Free up space on the drive this app is installed on (usually C:)" }],
    } as unknown as OvernightPlan;
    const base: PowerStatus = { on_ac_power: true, battery_percent: 100, free_disk_bytes: 90e9, keep_awake_supported: true };
    // Case on D: with lots of room, C: nearly full: the plan's "not yet" stands.
    expect(needsFrom(plan, { ...base, models_free_disk_bytes: 2e9 })[0]?.state).toBe("not_yet");
    // Same drive with room: ticked.
    expect(needsFrom(plan, { ...base, models_free_disk_bytes: 90e9 })[0]?.state).toBe("ok");
  });
});

describe("morning review tagging", () => {
  const cand = (from_me: boolean): PatternCandidate => ({
    id: "m1|Insults",
    category: "Insults",
    message_guid: "m1",
    quote: "You are always late",
    sent_utc: "2025-03-08T04:41:00Z",
    month: "2025-03",
    sender_name: from_me ? "You" : "Alex Example",
    from_me,
    chat_name: "Alex Example",
    state: "Kept",
    decided_utc: null,
  });

  it("uses one name per category and keeps her own messages for her lawyer", () => {
    for (const c of PATTERN_CATEGORIES) expect(c.tag).toBe(c.name);
    expect(PATTERN_TAGS).toContain(OWN_KEEP_TAG);
    expect(keptTag(cand(false))).toBe("Insults and name-calling");
    expect(keptTag(cand(true))).toBe("For my lawyer");
  });

  it("has one name for the exhibit tag", () => {
    expect(tagName(EXHIBIT_TAG)).toBe(EXHIBIT_TAG_NAME);
    expect(EXHIBIT_TAG_NAME).toBe("For my exhibit");
    expect(tagName("Missed Exchange")).toBe("Missed Exchange");
  });

  it("offers the messages kept in the review on Make an exhibit", () => {
    const tags: TagInfo[] = [
      { tag: "Threats", count: 3, preset: false },
      { tag: OWN_KEEP_TAG, count: 1, preset: false },
      { tag: "Missed Exchange", count: 4, preset: true },
      { tag: "Controlling demands", count: 0, preset: false },
    ];
    expect(keptTags(tags).map((t) => t.tag)).toEqual(["Threats", OWN_KEEP_TAG]);
  });

  it("puts the year on source chips and on voice notes", () => {
    const s: AnswerSource = { label: "S1", item_id: "m1", kind: "message", when_utc: "2025-10-10T15:00:00Z", who: "Alex Example", excerpt: "" };
    expect(chipWords(s, TZ)).toBe("[S1] Oct 10, 2025, Alex");
    expect(formatWeekdayDateTime("2025-03-09T04:41:00Z", TZ)).toBe("Sat, Mar 8, 2025, 10:41 PM");
  });

  it("says a copy is not locked and a transcript quote was heard, not typed", () => {
    expect(SAVE_COPY_UNLOCKED).toMatch(/not locked with your passphrase/);
    expect(HEARD_NOT_TYPED).toMatch(/as the app heard them/);
  });
});

describe("bringing things in", () => {
  it("tells her how to fix a zip file", () => {
    expect(skippedFix("C:\\Users\\Jordan\\Downloads\\Archive.zip")).toMatch(/Extract All/);
    expect(skippedFix("/Users/example/notes.txt")).toBeNull();
  });

  it("counts parts inside a step of her path", () => {
    const html = renderToStaticMarkup(<Steps steps={["Choose where", "Conversations", "Bringing in", "Done"]} current={0} word="Part" />);
    expect(html).toContain("Part 1 of 4");
  });
});
