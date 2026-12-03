/**
 * Opening a recording's page from anywhere (timeline, Ask, the morning review, Case home,
 * step 1) and coming back: the page says "Back to ..." for the screen it came from, so leaving
 * never loses her place. The focus string is "<recording id>" or "<recording id>@<ms>"; a turn
 * id ("<id>@<start>-<end>") works too.
 */
import type { CaseScreen } from "./app.ts";

let from: CaseScreen = "timeline";
let search: string | null = null;
let autoplay = false;

/** True once after a "Play from" button opened the page: the player starts on its own. */
export function takeAutoplay(): boolean {
  const on = autoplay;
  autoplay = false;
  return on;
}

/** Where the recording page goes back to, and the search words it opened with. */
export function recordingReturn(): { from: CaseScreen; search: string | null } {
  return { from, search };
}

/** Opens a recording, at `ms` when given; `play` starts it there (a "Play from" button). */
export function openRecording(
  go: (screen: CaseScreen, focusItem?: string | null) => void,
  back: CaseScreen,
  id: string,
  ms: number | null = null,
  searchText: string | null = null,
  play = false,
): void {
  from = back;
  search = searchText;
  autoplay = play;
  go("recording", ms === null ? id : `${id}@${Math.max(0, Math.round(ms))}`);
}

/**
 * Opens whatever an id names when it is a recording or one of its turns (Ask chips, Patterns
 * items, review checks); returns false for any other id so the caller opens the timeline.
 */
export function openRecordingItem(
  go: (screen: CaseScreen, focusItem?: string | null) => void,
  back: CaseScreen,
  itemId: string,
): boolean {
  if (!parseRecordingFocus(itemId)) return false;
  from = back;
  search = null;
  autoplay = false;
  go("recording", itemId);
  return true;
}

/** Splits the focus string of the recording page. */
export function parseRecordingFocus(focus: string | null): { id: string; ms: number | null; endMs: number | null } | null {
  if (!focus) return null;
  const m = /^(rec-[^@]+)(?:@(\d+)(?:-(\d+))?)?$/.exec(focus);
  if (!m) return null;
  return { id: m[1] ?? "", ms: m[2] !== undefined ? Number(m[2]) : null, endMs: m[3] !== undefined ? Number(m[3]) : null };
}

/** "Back to your timeline" etc. */
export function backWords(screen: CaseScreen): string {
  return (
    {
      home: "Back to Case home",
      import: "Back to step 1",
      documents: "Back to step 2",
      overnight: "Back to step 3",
      review: "Back to your review",
      exhibit: "Back to your exhibit",
      timeline: "Back to your timeline",
      ask: "Back to your question",
      settings: "Back to Settings",
      recording: "Back",
    } as Record<CaseScreen, string>
  )[screen];
}
