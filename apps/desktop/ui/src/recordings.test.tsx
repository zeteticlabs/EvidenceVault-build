/**
 * Recorded conversations, UI side (docs/RECORDINGS.md section 10, UI list). No DOM here: the
 * screens are rendered to markup, the player runs against a fake audio element, and the mock
 * backend stands in for the vault.
 */
import { readFileSync } from "node:fs";
import { beforeAll, describe, expect, it } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { api, setBackend } from "./api.ts";
import { createMockBackend } from "./mock/backend.ts";
import { AppContext } from "./context.ts";
import type { AnswerSource, PlaybackInfo, RecordingSummary, SourceRecordings, SpeakerCard, TurnView, VoiceView } from "./ipc-types.ts";
import { RecordingPlayerCore, type AudioLike } from "./lib/player.ts";
import {
  CONSENT_NOTE,
  LABELS_DONE_LINE,
  NO_VOICE_MEMOS,
  PERSON_ADD_NOTE,
  addDoneWords,
  LABEL_PHRASES,
  LABEL_STEMS,
  LABEL_WORDS,
  NAME_IS_A_LABEL,
  addPersonLabel,
  fixNameNote,
  nearPerson,
  peopleOnCard,
  personButtonLabel,
  personNameProblem,
  samePersonName,
  tidyPersonName,
  choiceInput,
  listenBefore,
  parseTurnId,
  recordingsInDates,
  suggestionYes,
  timeSourceLine,
  turnId,
  voicesShown,
} from "./lib/recordings.ts";
import { RecordingsCardView, VoiceMemosChecklist, defaultMemoKeys } from "./components/RecordingsCard.tsx";
import { SpeakerCardView } from "./components/SpeakerCard.tsx";
import { ExhibitRecordings, EXHIBIT_MACHINE_LINE } from "./components/ExhibitRecordings.tsx";
import { SourceItem, sourceWho } from "./screens/Ask.tsx";
import { FIRST_HEADLINE, FirstLaunch, VOICE_MEMOS_LINE } from "./screens/FirstLaunch.tsx";
import { NOT_HER_VOICE_LINE } from "./lib/recordings.ts";
import { bringInLabel } from "./screens/BringInMessages.tsx";
import { turnAt, turnWho } from "./screens/Recording.tsx";
import { chipWords } from "./screens/MorningReview.tsx";
import { parseRecordingFocus } from "./state/recordingNav.ts";

const TZ = "America/New_York";
const SAMPLE = "/Users/example/Evidence Vault/Example custody case";

function rec(over: Partial<RecordingSummary> = {}): RecordingSummary {
  return {
    id: "rec-kitchen",
    title: "Kitchen talk",
    origin: "VoiceMemos",
    recorded_utc: "2025-03-14T22:02:00Z",
    time_source: "VoiceMemos",
    time_note: null,
    time_set_by_user: false,
    as_read_utc: "2025-03-14T22:02:00Z",
    needs_time_check: false,
    time_confirmed: false,
    time_source_words: "Time from Voice Memos",
    duration_ms: 42 * 60_000,
    size_bytes: 40 * 1024 * 1024,
    sha256: "a".repeat(64),
    file_name: "Kitchen talk.m4a",
    recently_deleted: false,
    state: "NeedsNames",
    ...over,
  };
}

function voice(over: Partial<VoiceView> = {}): VoiceView {
  return {
    voice: 1,
    label: "Voice 1",
    speech_ms: 18 * 60_000,
    clips: [{ start_ms: 1_000, end_ms: 9_000 }],
    decision: null,
    suggestion: null,
    ...over,
  };
}

function card(voices: VoiceView[], over: Partial<SpeakerCard> = {}): SpeakerCard {
  return {
    recording: rec(),
    voices,
    people: [{ handle_key: "+15555550142", name: "Alex Example", messages: 900 }],
    all_decided: voices.every((v) => v.decision !== null),
    separated: true,
    ...over,
  };
}

const render = (el: React.ReactElement) => renderToStaticMarkup(el);

// ---------------------------------------------------------------------------
// Step 1
// ---------------------------------------------------------------------------

const FOUND: SourceRecordings = {
  found: [
    { key: "m1", title: "Phone call on speaker", recorded_utc: "2025-03-20T15:00:00Z", duration_ms: 18 * 60_000, size_bytes: 1, recently_deleted: false, already_in_case: false },
    { key: "m2", title: "Kitchen talk", recorded_utc: "2025-03-14T22:02:00Z", duration_ms: 42 * 60_000, size_bytes: 1, recently_deleted: false, already_in_case: false },
    { key: "m3", title: "Pickup talk", recorded_utc: "2025-03-08T22:41:00Z", duration_ms: 6 * 60_000, size_bytes: 1, recently_deleted: false, already_in_case: true },
  ],
  listed_not_in_backup: 1,
  empty_note: null,
};

describe("step 1: the Recordings card", () => {
  const noop = () => undefined;

  it("files only: the card offers files and a folder, with the consent note under both ways", () => {
    const html = render(createElement(RecordingsCardView, { onAddFiles: noop, onAddFolder: noop }));
    expect(html).toContain("Recordings of conversations");
    expect(html).toContain("Add recording files");
    expect(html).toContain("Choose a folder");
    expect(html).toContain(CONSENT_NOTE);
    // Never blocking: the card holds no checkbox and no disabled button.
    expect(html).not.toContain('type="checkbox"');
    expect(html).not.toContain("disabled");
  });

  it("backup with recordings: all are ticked except one already in the case", () => {
    const keys = defaultMemoKeys(FOUND);
    expect(keys).toEqual(["m1", "m2"]);
    const html = render(createElement(VoiceMemosChecklist, { found: FOUND, chosen: keys, tz: TZ, onToggle: noop, onToggleAll: noop, onAddFiles: noop }));
    expect(html).toContain("Voice Memos in this backup: 3 recordings");
    expect(html).toContain("Phone call on speaker");
    expect(html).toContain("42 min");
    expect(html).toContain("Already in your case");
    expect((html.match(/checked=""/g) ?? []).length).toBe(3); // two memos + "Select all"
    expect(html).toContain("1 recording is listed on the phone, but its sound is not in this backup.");
    expect(html).toContain(CONSENT_NOTE);
  });

  it("backup without recordings: the three lines and the how-to fold", () => {
    const none: SourceRecordings = { found: [], listed_not_in_backup: 0, empty_note: NO_VOICE_MEMOS.what };
    const html = render(createElement(VoiceMemosChecklist, { found: none, chosen: [], tz: TZ, onToggle: noop, onToggleAll: noop, onAddFiles: noop }));
    expect(html).toContain(NO_VOICE_MEMOS.what);
    expect(html).toContain(NO_VOICE_MEMOS.safe);
    expect(html).toContain("Add recording files");
    expect(html).toContain("How to get them from your iPhone");
    expect(html).toContain(CONSENT_NOTE);
  });

  it("the start button counts conversations and recordings, and allows recordings alone", () => {
    expect(bringInLabel(0, 0, 0)).toBe("Choose at least one conversation or recording");
    expect(bringInLabel(0, 0, 2)).toBe("Bring in 2 recordings");
    expect(bringInLabel(3, 1200, 2)).toBe("Bring in 3 conversations (1,200 messages) and 2 recordings");
  });

  it("the add card's after state asks for a time check", () => {
    const w = addDoneWords({ job: "j", added: [rec(), rec({ id: "rec-2" })], already_present: 1, skipped: [], needs_time_check: 2, error: null });
    expect(w.changes[0]).toBe("2 recordings added (1 was already in your case).");
    expect(w.timeCheck).toContain("check the time");
  });

  it("listening again warns that her choices are cleared", () => {
    const b = listenBefore([rec({ state: "Named" }), rec({ state: "NotListened" })]);
    expect(b.willDo[0]).toContain("tell the voices apart");
    expect(b.extra).toBe("Listening again to 1 recording clears your choices of who is speaking in it. You will be asked again.");
  });

  it("the listen estimate is never below the measured speed", () => {
    const b = listenBefore([rec({ duration_ms: 25 * 60_000 })]);
    // 25 minutes at 11.25 + 9.915 s per minute is about 8.8 minutes of work.
    expect(b.duration.low_s).toBeGreaterThanOrEqual(25 * 21.165);
    expect(b.duration.high_s).toBeGreaterThanOrEqual(25 * 21.165 * 1.4);
  });
});

// ---------------------------------------------------------------------------
// Who is speaking?
// ---------------------------------------------------------------------------

describe("Who is speaking?", () => {
  const suggested = voice({ suggestion: { choice: "Me", words: "Looks like you. Right?" } });

  it("Yes reads 'Play to check' until that voice's clip has played", () => {
    expect(suggestionYes(suggested, new Set())).toEqual({ label: "Play to check", confirms: false });
    expect(suggestionYes(suggested, new Set([2]))).toEqual({ label: "Play to check", confirms: false });
    expect(suggestionYes(suggested, new Set([1]))).toEqual({ label: "Yes, that's you", confirms: true });
    const alex = voice({ voice: 2, suggestion: { choice: { Person: { handle_key: "+15555550142", name: "Alex Example" } }, words: "Looks like Alex Example. Right?" } });
    expect(suggestionYes(alex, new Set([2])).label).toBe("Yes, that's Alex Example");
  });

  it("the card shows 'Play to check' with the reason, then the one-tap Yes once heard", () => {
    const c = card([suggested, voice({ voice: 2, label: "Voice 2" })]);
    const before = render(createElement(SpeakerCardView, { card: c, tz: TZ, player: null, onCard: () => undefined }));
    expect(before).toContain("Who is speaking in Kitchen talk (March 14, 2025, 42 min)?");
    expect(before).toContain("The computer heard 2 voices.");
    expect(before).toContain("Looks like you. Right?");
    expect(before).toContain("Play to check");
    expect(before).toContain("Listen first, then say yes.");
    expect(before).not.toContain("Yes, that&#x27;s you");
    // The plain choices stay available for the other voice without playing anything.
    expect(before).toMatch(/>Me<\/button>/);
    expect(before).toContain("Alex Example");
    expect(before).toContain("Someone else");
    expect(before).toContain("Not sure");

    const after = render(createElement(SpeakerCardView, { card: c, tz: TZ, player: null, onCard: () => undefined, initialHeard: [1] }));
    expect(after).toContain("Yes, that&#x27;s you");
    expect(after).not.toContain("Listen first, then say yes.");
  });

  it("No shows the four choices; a decided voice offers Change; Undo puts back what it had", () => {
    // After No the suggestion row is gone and the four choices show (rendered without it).
    const plain = render(createElement(SpeakerCardView, { card: card([voice()]), tz: TZ, player: null, onCard: () => undefined }));
    expect(plain).toContain('aria-label="Who is Voice 1?"');
    const decided = render(
      createElement(SpeakerCardView, { card: card([voice({ decision: "Me", label: "You" })]), tz: TZ, player: null, onCard: () => undefined }),
    );
    expect(decided).toContain("Change");
    // Undo sends what the voice had before, or nothing at all.
    expect(choiceInput({ Person: { handle_key: "+15555550142", name: "Alex Example" } })).toEqual({ Person: { handle_key: "+15555550142" } });
  });

  it("every voice decided: the done line", () => {
    const html = render(
      createElement(SpeakerCardView, {
        card: card([voice({ decision: "Me" }), voice({ voice: 2, decision: { Person: { handle_key: "+15555550142", name: "Alex Example" } } })]),
        tz: TZ,
        player: null,
        onCard: () => undefined,
      }),
    );
    expect(html).toContain(LABELS_DONE_LINE);
  });

  it("more than 4 voices: the 4 who speak most, then 'Show 3 more voices'", () => {
    const vs = [1, 2, 3, 4, 5, 6, 7].map((n) => voice({ voice: n, speech_ms: (8 - n) * 1000 }));
    const { shown, hidden } = voicesShown(vs, false);
    expect(shown.map((v) => v.voice)).toEqual([1, 2, 3, 4]);
    expect(hidden).toBe(3);
    const html = render(createElement(SpeakerCardView, { card: card(vs), tz: TZ, player: null, onCard: () => undefined }));
    expect(html).toContain("Show 3 more voices");
  });

  it("decide and undo through the backend", async () => {
    setBackend(createMockBackend({ timeScale: 0.01 }));
    await api.acknowledgeDisclaimer();
    await api.vaultOpen(SAMPLE, "example passphrase");
    const pending = await api.speakersPending();
    const first = pending[0];
    expect(first?.recording.title).toBe("Phone call about the dentist");
    const v = first?.voices[0];
    expect(v?.suggestion?.words).toBe("Looks like you. Right?");
    const id = first?.recording.id ?? "";
    const after = await api.speakerDecide(id, v?.voice ?? 1, "Me", true);
    expect(after.voices.find((x) => x.voice === v?.voice)?.decision).toBe("Me");
    const undone = await api.speakerDecide(id, v?.voice ?? 1, null, false);
    expect(undone.voices.find((x) => x.voice === v?.voice)?.decision).toBeNull();
  });
});

// ---------------------------------------------------------------------------
// "A person in the case...": a person named by typing (contract change 2026-12-03)
// ---------------------------------------------------------------------------

describe("A person in the case…", () => {
  const typedJordan = { handle_key: "person-1", name: "Jordan Sample", messages: 0, typed: true };
  const noPeople = (voices: VoiceView[]) => card(voices, { people: [] });

  it("names are checked in the vault's own plain words", () => {
    expect(personNameProblem("")).toBe("Type the person's name.");
    expect(personNameProblem("   \t ")).toBe("Type the person's name.");
    expect(personNameProblem("a".repeat(81))).toBe("That name is too long. Use 80 letters or fewer.");
    expect(personNameProblem("a".repeat(80))).toBeNull();
    expect(personNameProblem("Me")).toBe("For your own voice, choose Me.");
    for (const bad of ["Voice 2", "Someone else", "Not sure", "1234", "[S3]"]) {
      expect(personNameProblem(bad)).toBe("Type the person's name, for example Alex Example.");
    }
    expect(personNameProblem("  Alex   Example ")).toBeNull();
    expect(samePersonName("alex  EXAMPLE", "Alex Example")).toBe(true);
    expect(samePersonName("", "")).toBe(false);
  });

  it("people she named come first as buttons; message people after, 3 at most", () => {
    const handles = ["A", "B", "C", "D"].map((n, i) => ({ handle_key: `h${i}`, name: n, messages: 10 - i }));
    const { buttons, more } = peopleOnCard([typedJordan, ...handles]);
    expect(buttons.map((p) => p.name)).toEqual(["Jordan Sample", "A", "B", "C"]);
    expect(more.map((p) => p.name)).toEqual(["D"]);
    expect(addPersonLabel([], "  Jordan  Sample")).toBe("Add Jordan Sample");
    expect(addPersonLabel([typedJordan], "jordan sample")).toBe("Use Jordan Sample");
    expect(addPersonLabel([], "")).toBe("Add");
  });

  it("a case with no messages still offers the choice to name a person", () => {
    const html = render(createElement(SpeakerCardView, { card: noPeople([voice(), voice({ voice: 2, label: "Voice 2" })]), tz: TZ, player: null, onCard: () => undefined }));
    expect(html).toContain("A person in the case…");
    expect(html).toMatch(/>Me<\/button>/);
    expect(html).toContain("Someone else");
    expect(html).toContain("Not sure");
    expect(html).not.toContain("Alex Example");
  });

  it("the name field: 'Add <name>' and what adding does", () => {
    const html = render(
      createElement(SpeakerCardView, {
        card: noPeople([voice(), voice({ voice: 2, label: "Voice 2" })]),
        tz: TZ,
        player: null,
        onCard: () => undefined,
        initialAdding: { voice: 2, name: "Jordan  Sample" },
      }),
    );
    expect(html).toContain("Who is Voice 2? Type their name.");
    expect(html).toContain("Add Jordan Sample");
    expect(html).toContain(PERSON_ADD_NOTE);
    expect(html).toContain('aria-expanded="true"');
  });

  it("someone already in the case is offered instead of a twin", () => {
    const html = render(
      createElement(SpeakerCardView, { card: card([voice({ voice: 2, label: "Voice 2" })]), tz: TZ, player: null, onCard: () => undefined, initialAdding: { voice: 2, name: "alex example" } }),
    );
    expect(html).toContain("Use Alex Example");
    expect(html).toContain("Alex Example is already in your case.");
    expect(html).not.toContain("Add alex example");
  });

  it("a voice named as a typed person can have the name fixed", () => {
    const decided = voice({ voice: 2, label: "Jordan Sample", decision: { Person: { handle_key: "person-1", name: "Jordan Sample" } } });
    const c = card([voice({ decision: "Me" }), decided], { people: [typedJordan] });
    const html = render(createElement(SpeakerCardView, { card: c, tz: TZ, player: null, onCard: () => undefined }));
    expect(html).toContain("Fix the name");
    const fixing = render(createElement(SpeakerCardView, { card: c, tz: TZ, player: null, onCard: () => undefined, initialFixing: { voice: 2, name: "Jordan Sample" } }));
    expect(fixing).toContain("Save the name");
    expect(fixing).toContain('value="Jordan Sample"');
    // A message person's name is not hers to change.
    const handle = card([voice({ decision: { Person: { handle_key: "+15555550142", name: "Alex Example" } } })]);
    expect(render(createElement(SpeakerCardView, { card: handle, tz: TZ, player: null, onCard: () => undefined }))).not.toContain("Fix the name");
  });

  it("through the backend: add, fix, no twin, and a suggestion on another recording", async () => {
    setBackend(createMockBackend({ timeScale: 0.01, params: "people=none" }));
    await api.acknowledgeDisclaimer();
    await api.vaultOpen(SAMPLE, "example passphrase");
    const dentist = (await api.speakersPending())[0];
    const id = dentist?.recording.id ?? "";
    expect(dentist?.people).toEqual([]);
    await expect(api.speakerNamePerson(id, 2, "   ")).rejects.toMatchObject({ code: "InvalidInput", message: "Type the person's name." });
    const named = await api.speakerNamePerson(id, 2, "Jordan  Smaple");
    expect(named.existing).toBeNull();
    const jordan = named.card.people[0];
    expect(jordan?.typed).toBe(true);
    expect(named.card.voices.find((v) => v.voice === 2)?.label).toBe("Jordan Smaple");
    const fixed = await api.personRename(jordan?.handle_key ?? "", "Jordan Sample");
    expect(fixed.name).toBe("Jordan Sample");
    const again = await api.speakerCard(id);
    expect(again.voices.find((v) => v.voice === 2)?.label).toBe("Jordan Sample");
    const twin = await api.speakerNamePerson(id, 1, "jordan sample");
    expect(twin.existing?.handle_key).toBe(jordan?.handle_key);
    expect(twin.card.people.length).toBe(1);
    expect(twin.card.voices.find((v) => v.voice === 1)?.decision).toBeNull();
    // The other recording: undo its voice 2 and the typed person is suggested.
    const soccer = await api.speakerDecide("rec-soccer", 2, null, false);
    expect(soccer.people.map((p) => p.name)).toEqual(["Jordan Sample"]);
    expect(soccer.voices.find((v) => v.voice === 2)?.suggestion?.words).toBe("Looks like Jordan Sample. Right?");
  });
});

describe("A person in the case…: after the first review", () => {
  const typedAlex = { handle_key: "person-1", name: "Alex Example", messages: 0, typed: true, recordings: 3 };

  it("a label is not a name, in her words; the lists match the Rust ones", () => {
    for (const bad of ["Narcissist", "Abuser", "My abusive ex", "bad dad"]) expect(personNameProblem(bad)).toBe(NAME_IS_A_LABEL);
    expect(personNameProblem("Coach Taylor")).toBeNull();
    const rust = readFileSync(new URL("../../../../crates/case-assistant/src/labels.rs", import.meta.url), "utf8");
    const list = (name: string) => {
      const m = new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`).exec(rust);
      return [...(m?.[1] ?? "").matchAll(/"([^"]+)"/g)].map((x) => x[1]);
    };
    expect(list("LABEL_WORDS")).toEqual(LABEL_WORDS);
    expect(list("LABEL_STEMS")).toEqual(LABEL_STEMS);
    expect(list("LABEL_PHRASES")).toEqual(LABEL_PHRASES);
  });

  it("invisible characters from a pasted name do not make a twin", () => {
    expect(tidyPersonName("\u2068Alex Example\u2069")).toBe("Alex Example");
    expect(tidyPersonName("\u202EAlex\u200B \uFEFFExample")).toBe("Alex Example");
    expect(tidyPersonName("\u200Cab\u200Ccd\u200C")).toBe("ab\u200Ccd");
    expect(addPersonLabel([typedAlex], "\u2068alex example\u2069")).toBe("Use Alex Example");
    expect(personNameProblem("\u200B\u2068")).toBe("Type the person's name.");
  });

  it("a name sharing a word with someone in the case is asked about, and Add stays", () => {
    expect(nearPerson([typedAlex], "Alex")?.name).toBe("Alex Example");
    expect(nearPerson([typedAlex], "alex exmaple")?.name).toBe("Alex Example");
    expect(nearPerson([typedAlex], "Alex Example")).toBeNull();
    expect(nearPerson([typedAlex], "Jordan Sample")).toBeNull();
    const html = render(
      createElement(SpeakerCardView, {
        card: card([voice({ voice: 2, label: "Voice 2" })], { people: [typedAlex] }),
        tz: TZ,
        player: null,
        onCard: () => undefined,
        initialAdding: { voice: 2, name: "Alex" },
      }),
    );
    expect(html).toContain("Is this Alex Example?");
    expect(html).toContain("Use Alex Example");
    expect(html).toContain("Add Alex");
  });

  it("a typed person and a message person with the same name can be told apart", () => {
    const fromMessages = { handle_key: "+15555550142", name: "Alex Example", messages: 40 };
    const people = [typedAlex, fromMessages];
    expect(personButtonLabel(typedAlex, people)).toBe("Alex Example (you typed)");
    expect(personButtonLabel(fromMessages, people)).toBe("Alex Example (messages)");
    expect(personButtonLabel(typedAlex, [typedAlex])).toBe("Alex Example");
    const html = render(createElement(SpeakerCardView, { card: card([voice({ voice: 2, label: "Voice 2" })], { people }), tz: TZ, player: null, onCard: () => undefined }));
    expect(html).toContain("Alex Example (you typed)");
    expect(html).toContain("Alex Example (messages)");
  });

  it("Fix the name says how many recordings it changes and offers choosing someone else", () => {
    expect(fixNameNote(1)).toBe("The new name shows on 1 recording with this person, and in exhibits you make from now on.");
    expect(fixNameNote(3)).toBe("The new name shows on all 3 recordings with this person, and in exhibits you make from now on.");
    const decided = voice({ voice: 2, label: "Alex Example", decision: { Person: { handle_key: "person-1", name: "Alex Example" } } });
    const c = card([voice({ decision: "Me" }), decided], { people: [typedAlex] });
    const html = render(createElement(SpeakerCardView, { card: c, tz: TZ, player: null, onCard: () => undefined, initialFixing: { voice: 2, name: "Alex Example" } }));
    expect(html).toContain("all 3 recordings");
    expect(html).toContain("Is this voice someone else?");
    expect(html).toContain("Choose who it is instead");
  });

  it("through the backend: Undo right after Add takes the unused person out again", async () => {
    setBackend(createMockBackend({ timeScale: 0.01, params: "people=none" }));
    await api.acknowledgeDisclaimer();
    await api.vaultOpen(SAMPLE, "example passphrase");
    const dentist = (await api.speakersPending())[0];
    const id = dentist?.recording.id ?? "";
    await expect(api.speakerNamePerson(id, 2, "Narcissist")).rejects.toMatchObject({ code: "InvalidInput", message: NAME_IS_A_LABEL });
    const named = await api.speakerNamePerson(id, 2, "Alex Exmaple");
    const typo = named.card.people[0];
    expect(typo?.recordings).toBe(1);
    // Still named: stays.
    await expect(api.personRemove(id, typo?.handle_key ?? "")).rejects.toMatchObject({ code: "InvalidInput" });
    await api.speakerDecide(id, 2, null, false);
    const after = await api.personRemove(id, typo?.handle_key ?? "");
    expect(after.people).toEqual([]);
    expect(after.voices.find((v) => v.voice === 2)?.decision).toBeNull();
    const right = await api.speakerNamePerson(id, 2, "Alex Example");
    expect(right.existing).toBeNull();
    expect(right.card.people.map((p) => p.name)).toEqual(["Alex Example"]);
  });
});

// ---------------------------------------------------------------------------
// The player (fake audio element)
// ---------------------------------------------------------------------------

class FakeAudio implements AudioLike {
  src = "";
  currentTime = 0;
  paused = true;
  failNext = false;
  private on = new Map<string, Set<() => void>>();
  addEventListener(t: string, cb: () => void) {
    if (!this.on.has(t)) this.on.set(t, new Set());
    this.on.get(t)?.add(cb);
  }
  removeEventListener(t: string, cb: () => void) {
    this.on.get(t)?.delete(cb);
  }
  fire(t: string) {
    for (const cb of this.on.get(t) ?? []) cb();
  }
  async play() {
    if (this.failNext) {
      this.failNext = false;
      this.fire("error");
      throw new Error("NotSupportedError");
    }
    this.paused = false;
    this.fire("play");
  }
  pause() {
    if (this.paused) return;
    this.paused = true;
    this.fire("pause");
  }
  /** Moves the clock and tells the player. */
  tick(seconds: number) {
    this.currentTime = seconds;
    this.fire("timeupdate");
  }
}

function deps(modes: PlaybackInfo[], log: Array<[string, unknown]>) {
  let n = 0;
  return {
    playback: async (_id: string, force: boolean) => {
      log.push(["playback", force]);
      const m = force ? modes.find((x) => x.mode === "Windows") : modes[Math.min(n++, modes.length - 1)];
      if (!m) throw new Error("no mode");
      return m;
    },
    audio: async (_id: string, w: number) => {
      log.push(["audio", w]);
      return new ArrayBuffer(8);
    },
    makeUrl: () => `blob:${log.length}`,
    revokeUrl: (u: string) => log.push(["revoke", u]),
  };
}
const flush = () => new Promise((r) => setTimeout(r, 0));
const WINDOWS: PlaybackInfo = { mode: "Windows", mime: "audio/wav", duration_ms: 42 * 60_000, window_ms: 300_000 };
const ORIGINAL: PlaybackInfo = { mode: "Original", mime: "audio/mp4", duration_ms: 42 * 60_000, window_ms: 0 };

describe("the player", () => {
  it("seeks to a turn inside the right 5-minute window", async () => {
    const el = new FakeAudio();
    const log: Array<[string, unknown]> = [];
    const p = new RecordingPlayerCore("rec-kitchen", el, deps([WINDOWS], log));
    await p.seek(12 * 60_000 + 4_000, true); // 12:04
    expect(log).toContainEqual(["audio", 2]);
    expect(el.currentTime).toBeCloseTo(124, 3); // 12:04 - 10:00
    expect(p.snapshot().positionMs).toBe(724_000);
    expect(el.paused).toBe(false);
  });

  it("stops a clip at its end and counts it as heard after 3 s", async () => {
    const el = new FakeAudio();
    const p = new RecordingPlayerCore("rec-kitchen", el, deps([WINDOWS], []));
    const heard: string[] = [];
    p.onHeard = (t) => heard.push(t);
    await p.playClip("2", 61_000, 69_000);
    el.tick(62); // 1 s in
    expect(heard).toEqual([]);
    el.tick(64.2); // 3.2 s in
    expect(heard).toEqual(["2"]);
    el.tick(69.1); // past the end
    expect(el.paused).toBe(true);
    expect(p.snapshot().positionMs).toBe(69_000);
    expect(p.snapshot().clip).toBeNull();
    expect(heard).toEqual(["2"]);
  });

  it("falls back from Original to Windows at the same second", async () => {
    const el = new FakeAudio();
    const log: Array<[string, unknown]> = [];
    const p = new RecordingPlayerCore("rec-kitchen", el, deps([ORIGINAL, WINDOWS], log));
    el.failNext = true;
    await p.seek(400_000, true);
    for (let i = 0; i < 5; i += 1) await flush();
    expect(log).toContainEqual(["playback", true]);
    expect(log).toContainEqual(["audio", 1]); // 400 s is in window 1
    expect(p.mode).toBe("Windows");
    expect(el.currentTime).toBeCloseTo(100, 3);
    expect(p.snapshot().error).toBeNull();
  });

  it("lets the Blob URL go when the page closes", async () => {
    const el = new FakeAudio();
    const log: Array<[string, unknown]> = [];
    const p = new RecordingPlayerCore("rec-kitchen", el, deps([WINDOWS], log));
    await p.seek(0, false);
    p.dispose();
    expect(log.some(([k]) => k === "revoke")).toBe(true);
  });
});

// ---------------------------------------------------------------------------
// Turns, times, Ask
// ---------------------------------------------------------------------------

describe("turns and times", () => {
  const turns: TurnView[] = [
    { voice: 1, label: "You", confirmed: true, start_ms: 0, end_ms: 5_000, text: "Can you get Sam?" },
    { voice: 2, label: "Voice 2", confirmed: false, start_ms: 5_000, end_ms: 9_000, text: "Thursday doesn't work." },
  ];

  it("a turn id names a time range and finds the turn that overlaps it most", () => {
    const id = turnId("rec-kitchen", 5_200, 8_800);
    expect(parseTurnId(id)).toEqual({ recordingId: "rec-kitchen", startMs: 5_200, endMs: 8_800 });
    expect(parseRecordingFocus(id)).toEqual({ id: "rec-kitchen", ms: 5_200, endMs: 8_800 });
    expect(turnAt(turns, 5_200, 8_800)?.voice).toBe(2);
    // Listened to again and nothing overlaps: the page plays from the same second instead.
    expect(turnAt(turns, 60_000, 61_000)).toBeNull();
  });

  it("an unconfirmed voice says so, once", () => {
    expect(turnWho(turns[1] as TurnView)).toBe("Voice 2 (not confirmed)");
    expect(turnWho({ ...(turns[1] as TurnView), label: "Voice 2 (not confirmed)" })).toBe("Voice 2 (not confirmed)");
    expect(turnWho(turns[0] as TurnView)).toBe("You");
  });

  it("a time from the file's date asks to be checked", () => {
    const line = timeSourceLine(rec({ time_source: "FileDate", time_source_words: "Time from the file's date on this computer", needs_time_check: true }), TZ);
    expect(line.check).toBe(true);
    expect(line.text).toContain("check it");
  });
});

describe("Ask: recording sources", () => {
  const src: AnswerSource = {
    label: "S6",
    item_id: "rec-kitchen@724000-731000",
    kind: "recording",
    when_utc: "2025-03-14T22:14:04Z",
    who: "Voice 2",
    excerpt: "I never agreed to that.",
    recording_id: "rec-kitchen",
    offset_ms: 724_000,
    speaker_confirmed: false,
  };

  it("shows the recorded-conversation place, 'not confirmed', the machine line and Play from", () => {
    const html = render(createElement(SourceItem, { s: src, tz: TZ, id: "x", picked: false, onOpen: () => undefined }));
    expect(html).toContain("Recorded conversation, 12:04");
    expect(html).toContain("Voice 2 (not confirmed)");
    expect(html).toContain("From a machine transcript of a recording.");
    expect(html).toContain("Play from 12:04");
    expect(html).not.toContain("Open in timeline");
  });

  it("a confirmed speaker keeps their name; a message source is unchanged", () => {
    expect(sourceWho({ ...src, who: "Alex Example", speaker_confirmed: true })).toBe("Alex Example");
    const msg: AnswerSource = { label: "S1", item_id: "m1", kind: "message", when_utc: null, who: "Alex Example", excerpt: "x" };
    const html = render(createElement(SourceItem, { s: msg, tz: TZ, id: "y", picked: false, onOpen: () => undefined }));
    expect(html).toContain("Open in timeline");
    expect(html).not.toContain("machine transcript");
  });

  it("the review's chips say the same", () => {
    expect(chipWords(src, TZ)).toBe("[S6] Recorded conversation, 12:04");
  });

  it("the sample case lists its recordings", async () => {
    setBackend(createMockBackend({ timeScale: 0.01, params: "assistant=ready" }));
    await api.acknowledgeDisclaimer();
    await api.vaultOpen(SAMPLE, "example passphrase");
    const recs = await api.recordingsList();
    expect(recs.map((r) => r.title)).toContain("Soccer pickup");
  });
});

// ---------------------------------------------------------------------------
// Make an exhibit
// ---------------------------------------------------------------------------

describe("exhibit: the Recordings list", () => {
  const recs = [
    rec({ id: "rec-a", title: "Kitchen talk", recorded_utc: "2025-03-14T22:02:00Z" }),
    rec({ id: "rec-b", title: "Voicemail", recorded_utc: "2025-05-01T12:00:00Z", needs_time_check: true, time_source: "FileDate" }),
    rec({ id: "rec-c", title: "No time", recorded_utc: null }),
  ];
  const props = { recs, onToggle: () => undefined, onAudio: () => undefined, printTitles: false, onPrintTitles: () => undefined, tz: TZ, onChanged: () => undefined };

  it("starts with the recordings inside the chosen dates (all when there are no dates)", () => {
    expect(recordingsInDates(recs, null, null)).toEqual(["rec-a", "rec-b", "rec-c"]);
    expect(recordingsInDates(recs, "2025-03-01T05:00:00Z", "2025-03-31T03:59:59Z")).toEqual(["rec-a"]);
  });

  it("audio on by default with its size, the machine-made line, and the consent note under the list", () => {
    const html = render(createElement(ExhibitRecordings, { ...props, chosen: ["rec-a"], includeAudio: true }));
    expect(html).toContain("Include the audio files");
    expect(html).toMatch(/Include the audio files[\s\S]*about 40 MB/);
    expect(html).toContain("transcript and speaker labels are made by the computer");
    expect(html).toContain(CONSENT_NOTE);
    expect(html.indexOf(CONSENT_NOTE)).toBeGreaterThan(html.indexOf("Voicemail"));
    expect(html).toContain("Time not checked.");
  });

  it("titles are not printed unless she turns it on, and a recording without her voice says so", () => {
    const html = render(
      createElement(ExhibitRecordings, { ...props, recs: [{ ...recs[0]!, not_her_voice: true }], chosen: ["rec-a"], includeAudio: true }),
    );
    expect(html).toContain("Print the recordings&#x27; titles and file names");
    expect(html).not.toMatch(/type="checkbox" checked=""[^>]*>\s*<span>\s*Print/);
    expect(html).toContain(NOT_HER_VOICE_LINE);
  });

  it("no consent note when no recording is chosen", () => {
    const html = render(createElement(ExhibitRecordings, { ...props, chosen: [], includeAudio: true }));
    expect(html).not.toContain(CONSENT_NOTE);
    expect(html).toContain("(0 chosen)");
  });
});

// ---------------------------------------------------------------------------
// The first window
// ---------------------------------------------------------------------------

describe("first window", () => {
  const ctx = { dispatch: () => {} } as unknown as Parameters<typeof AppContext.Provider>[0]["value"];
  const html = render(createElement(AppContext.Provider, { value: ctx }, createElement(FirstLaunch)));

  it("says the app takes recordings, and keeps the button pinned", () => {
    expect(FIRST_HEADLINE).toBe("Your messages, recordings and documents, ready for your lawyer");
    expect(html).toContain(FIRST_HEADLINE);
    expect(html).toContain(VOICE_MEMOS_LINE);
    expect(html).toContain("voice-note and recording listening");
    expect(html.indexOf("I understand")).toBeGreaterThan(html.indexOf('class="welcome-actions"'));
  });
});

beforeAll(() => {
  // Plain words only (RECORDINGS.md section 7, item 10).
  for (const w of [CONSENT_NOTE, LABELS_DONE_LINE, EXHIBIT_MACHINE_LINE, VOICE_MEMOS_LINE]) {
    expect(w).not.toMatch(/diariz|embedding|cluster|\bmodel\b/i);
  }
});
