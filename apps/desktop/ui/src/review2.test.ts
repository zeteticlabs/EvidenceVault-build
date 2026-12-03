/** Regression tests for the second review round (fictional data only). */
import { beforeAll, describe, expect, it } from "vitest";
import { api, setBackend } from "./api.ts";
import { createMockBackend, searchMatches } from "./mock/backend.ts";
import { focusScreenStart } from "./components/ui.tsx";
import { clearJob, jobsSnapshot, resetJobs, runningKinds, trackJob } from "./state/jobs.ts";
import { deviceModelName, importStageLabel } from "./lib/words.ts";
import { ownershipDetails } from "./screens/BringInMessages.tsx";
import { startingChoice } from "./screens/MakeExhibit.tsx";
import { readingHeading } from "./screens/AddDocuments.tsx";
import type { DocsProgress } from "./ipc-types.ts";

const SAMPLE = "/Users/example/Evidence Vault/Example custody case";

beforeAll(async () => {
  setBackend(createMockBackend());
  await api.acknowledgeDisclaimer();
  await api.vaultOpen(SAMPLE, "example passphrase");
});

const until = async (check: () => boolean, ms = 20_000) => {
  const end = Date.now() + ms;
  while (!check()) {
    if (Date.now() > end) throw new Error("timed out");
    await new Promise((r) => setTimeout(r, 20));
  }
};

describe("jobs survive leaving the screen", () => {
  it("keeps following a job with no screen listening, and keeps its result", async () => {
    resetJobs();
    const job = await trackJob("documents", () => api.documentsImport(["/Users/example/Desktop/School letters"]), {
      paths: ["/Users/example/Desktop/School letters"],
    });
    expect(job).toMatch(/./);
    expect(runningKinds()).toEqual(["documents"]);
    // No component is mounted here at all: the store alone follows the events.
    await until(() => jobsSnapshot().documents?.running === false);
    const tracked = jobsSnapshot().documents;
    expect(tracked?.done?.documents.length).toBe(4);
    expect(tracked?.progress?.total).toBe(4);
    clearJob("documents");
    expect(jobsSnapshot().documents).toBeNull();
  }, 30_000);

  it("forgets every job when the case locks, and ignores their late events", async () => {
    resetJobs();
    await trackJob("documents", () => api.documentsImport(["/Users/example/Desktop/a.pdf"]), { paths: ["a.pdf"] });
    resetJobs();
    expect(jobsSnapshot().documents).toBeNull();
    await new Promise((r) => setTimeout(r, 1200));
    expect(jobsSnapshot().documents).toBeNull();
  });

  it("does not track a job the backend refused", async () => {
    resetJobs();
    await expect(trackJob("documents", () => api.documentsImport([]), { paths: [] })).rejects.toMatchObject({ code: "InvalidInput" });
    expect(jobsSnapshot().documents).toBeNull();
  });
});

describe("search follows the vault's word rules", () => {
  it("matches the start of a word, not the middle", () => {
    expect(searchMatches("pick", "Pickup is at 5:30", [])).toBe(true);
    expect(searchMatches("Ale", "from Alex Example", [])).toBe(true);
    expect(searchMatches("ckup", "Pickup is at 5:30", [])).toBe(false);
    expect(searchMatches('"missed pick"', "the missed pickup", [])).toBe(false);
    expect(searchMatches('"missed pickup"', "the missed pickup", [])).toBe(true);
    expect(searchMatches("pickup OR swap", "can we swap", [])).toBe(true);
    expect(searchMatches("pickup late", "pickup is fine", [])).toBe(false);
  });

  it("finds part of a phone number in the people of a message", () => {
    expect(searchMatches("555-0123", "see you", ["+15555550123"])).toBe(true);
    expect(searchMatches("0123", "see you", ["+15555550123"])).toBe(true);
    expect(searchMatches("01", "see you", ["+15555550123"])).toBe(false);
  });
});

describe("typing goes into the form, not the heading", () => {
  const fakeRoot = (hasField: boolean) => {
    const focused: string[] = [];
    const el = (name: string) => ({ focus: () => focused.push(name) }) as unknown as HTMLElement;
    const root = {
      querySelector: (sel: string) => (sel === "[data-autofocus]" ? (hasField ? el("field") : null) : el("heading")),
    } as unknown as ParentNode;
    return { root, focused };
  };

  it("focuses the autofocus field when the screen has one", () => {
    const { root, focused } = fakeRoot(true);
    focusScreenStart(root);
    expect(focused).toEqual(["field"]);
  });

  it("focuses the heading otherwise", () => {
    const { root, focused } = fakeRoot(false);
    focusScreenStart(root);
    expect(focused).toEqual(["heading"]);
  });
});

describe("plain words", () => {
  it("names iPhone models instead of product codes", () => {
    expect(deviceModelName("iPhone16,2")).toBe("iPhone 15 Pro Max");
    expect(deviceModelName("iPhone99,9")).toBeNull();
    expect(deviceModelName(null)).toBeNull();
    expect(importStageLabel("Checking")).toBe("Confirming it was saved");
  });

  it("shows what identifies the phone before it is opened", () => {
    const words = ownershipDetails({
      device_name: "My iPhone",
      product_type: "iPhone16,2",
      ios_version: "18.1",
      build_version: null,
      serial_number: null,
      udid: "00008110-001A2B3C4D5E801E",
      phone_number: "+1 555 0100",
      last_backup_utc: null,
    });
    expect(words).toBe("My iPhone · iPhone 15 Pro Max · +1 555 0100 · ID ending 801E");
  });
});

describe("Make an exhibit starts somewhere that works", () => {
  it("starts on whole conversations when nothing is tagged", () => {
    expect(startingChoice([])).toEqual({ mode: "conversations", chosenTags: [] });
    expect(startingChoice([{ tag: "For exhibit", count: 0, preset: false }])).toEqual({ mode: "conversations", chosenTags: [] });
  });

  it("starts on tagged items, marked ones ticked, when something is tagged", () => {
    expect(startingChoice([{ tag: "For exhibit", count: 3, preset: false }])).toEqual({ mode: "tagged", chosenTags: ["For exhibit"] });
    expect(startingChoice([{ tag: "Missed Exchange", count: 2, preset: true }])).toEqual({ mode: "tagged", chosenTags: [] });
  });
});

describe("Add documents counts the files found, not the paths chosen", () => {
  const p = (done: number, total: number): DocsProgress => ({ job: "j", done, total, current: "Letter.pdf", message: null }) as DocsProgress;
  it("says how many files came out of a dropped folder", () => {
    expect(readingHeading(["/Users/example/Desktop/School letters"], null)).toBe("Looking inside 1 folder…");
    expect(readingHeading(["/Users/example/Desktop/School letters"], p(1, 40))).toBe("Reading 40 files from 1 folder");
    expect(readingHeading(["/a/x.pdf", "/a/y.eml"], p(0, 2))).toBe("Reading 2 files");
  });
});

describe("mock matches the backend's shapes", () => {
  it("lists every file of an exhibit folder and reports the verify verdict", async () => {
    const v = await api.vaultVerify();
    expect(v.ok).toBe(true);
    expect(v.documents_altered).toEqual([]);
    const found = await api.sourcesDiscover();
    expect(found.backups_need_full_disk_access).toBe(false);
  });
});
