import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { JobCard, clampFraction, type JobCardProps } from "./JobCard.tsx";

const noop = () => {};
const running: NonNullable<JobCardProps["running"]> = {
  activity: "Listening to voice note 12 of 41",
  steps: [
    { id: "a", label: "Read text from document pictures", state: "done", note: null },
    { id: "b", label: "Listen to voice notes", state: "now", note: "41 voice notes" },
    { id: "c", label: "Put together your morning review", state: "later", note: null },
  ],
  timeLeft: { low_s: 7200, high_s: 10800 },
  fraction: 0.4,
  meanwhile: "You can leave this running and go to bed.",
  lockNote: "Your case file will lock itself when this finishes.",
  warning: null,
  pause: { label: "Pause", onPress: noop },
  resume: { label: "Continue", onPress: noop },
};

describe("clampFraction", () => {
  it("never moves the bar backwards and stays within 0..1", () => {
    expect(clampFraction(null, 0.3)).toBe(0.3);
    expect(clampFraction(0.5, 0.3)).toBe(0.5);
    expect(clampFraction(0.5, 1.7)).toBe(1);
    expect(clampFraction(null, -2)).toBe(0);
    expect(clampFraction(0.4, null)).toBe(0.4);
    expect(clampFraction(0.4, Number.NaN)).toBe(0.4);
  });
});

describe("JobCard phases", () => {
  it("before: answers what, how long, what it needs, with one primary button", () => {
    const html = renderToStaticMarkup(
      <JobCard
        title="Prepare my case overnight"
        phase="before"
        before={{
          willDo: ["Put together your morning review"],
          duration: { low_s: 3.5 * 3600, high_s: 5 * 3600 },
          durationNote: "A first guess for a laptop like yours.",
          needs: [{ id: "power", label: "Plugged in to power", state: "not_yet", hint: "Plug in the charger" }],
          willNot: ["It will not send anything anywhere"],
          start: { label: "Start tonight", onPress: noop },
        }}
      />,
    );
    expect(html).toContain("What it will do");
    expect(html).toContain("About 3½ to 5 hours");
    expect(html).toContain("Plug in the charger");
    expect(html).toContain("Start tonight");
    expect(html.match(/btn-primary/g)?.length).toBe(1);
  });

  it("running shows the activity, time left and Pause; paused offers Continue", () => {
    const on = renderToStaticMarkup(<JobCard title="Prepare my case overnight" phase="running" running={running} />);
    expect(on).toContain("Listening to voice note 12 of 41");
    expect(on).toContain("About 2 to 3 hours left");
    expect(on).toContain("Pause");
    expect(on).toContain("Working");
    const off = renderToStaticMarkup(<JobCard title="Prepare my case overnight" phase="paused" running={running} />);
    expect(off).toContain("Paused");
    expect(off).toContain("Continue");
  });

  it("done lists what changed and one next step; failed says the case file is safe", () => {
    const done = renderToStaticMarkup(
      <JobCard
        title="Prepare my case overnight"
        phase="done"
        done={{ changes: ["Read 3,000 messages"], needsYou: [], next: { label: "Read my morning review", onPress: noop } }}
      />,
    );
    expect(done).toContain("Read 3,000 messages");
    expect(done).toContain("Read my morning review");
    expect(done).toContain("Finished");
    const failed = renderToStaticMarkup(
      <JobCard
        title="Download"
        phase="failed"
        failed={{ what: "The download did not finish.", safe: "Your case file is safe. Nothing was changed.", fix: { label: "Try again", onPress: noop }, details: "Io: disk full" }}
      />,
    );
    expect(failed).toContain("Your case file is safe");
    expect(failed).toContain("Try again");
  });
});
