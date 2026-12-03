/**
 * Timeline state: loaded items, paging cursors, filters, selection, and the flat row list
 * (day headers + items) the virtual list draws. Pure functions, tested in isolation.
 */
import type { TimelineItem, TimelineKind, TimelinePage, TimelineQuery } from "../ipc-types.ts";
import { dayKey, formatDayHeader } from "../lib/format.ts";

/** Filters the person sets in the filter bar. */
export interface TimelineFilters {
  text: string;
  /** A chat GUID, `person:<handle key>`, or "" for everyone. */
  who: string;
  /** Local `YYYY-MM-DD`, or "". */
  since: string;
  until: string;
  kind: "" | TimelineKind;
  tag: string;
}

/** Empty filters (show everything). */
export const emptyFilters: TimelineFilters = { text: "", who: "", since: "", until: "", kind: "", tag: "" };

/** The timeline model. */
export interface TimelineModel {
  filters: TimelineFilters;
  items: TimelineItem[];
  /** Cursor for loading later items; null when everything is loaded. */
  next: string | null;
  total: number;
  loading: boolean;
  /** Bumped on every filter change so stale pages are ignored. */
  generation: number;
  selected: number | null;
  error: string | null;
  /** Recordings whose machine transcript matched the search (RECORDINGS.md 1.5). */
  transcriptMatches: string[];
}

/** Starting model. */
export const initialTimeline: TimelineModel = {
  filters: emptyFilters,
  items: [],
  next: null,
  total: 0,
  loading: false,
  generation: 0,
  selected: null,
  error: null,
  transcriptMatches: [],
};

/** Timeline actions. */
export type TimelineAction =
  | { type: "filters"; filters: TimelineFilters }
  | { type: "loading"; generation: number }
  | { type: "page"; generation: number; page: TimelinePage; append: boolean }
  | { type: "failed"; generation: number; message: string }
  | { type: "select"; index: number | null }
  | { type: "move"; delta: number }
  | { type: "replace-item"; item: TimelineItem };

/** Item id: message GUID, document id or recording id. */
export function timelineItemId(item: TimelineItem): string {
  if ("Recording" in item) return item.Recording.id;
  return "Message" in item ? item.Message.guid : item.Document.id;
}

/** UTC time of an item, or null for an undated document or a recording with no time. */
export function timelineItemTime(item: TimelineItem): string | null {
  if ("Recording" in item) return item.Recording.recorded_utc;
  return "Message" in item ? item.Message.sent_utc : item.Document.document_date_utc;
}

/** The timeline reducer. */
export function timelineReducer(m: TimelineModel, a: TimelineAction): TimelineModel {
  switch (a.type) {
    case "filters":
      return {
        ...m,
        filters: a.filters,
        generation: m.generation + 1,
        items: [],
        next: null,
        total: 0,
        selected: null,
        loading: true,
        error: null,
        transcriptMatches: [],
      };
    case "loading":
      if (a.generation !== m.generation) return m;
      return { ...m, loading: true };
    case "page": {
      if (a.generation !== m.generation) return m;
      const items = a.append ? [...m.items, ...a.page.items] : a.page.items;
      const found = a.page.transcript_matches ?? [];
      const transcriptMatches = a.append ? [...new Set([...m.transcriptMatches, ...found])] : found;
      return { ...m, items, next: a.page.next_cursor, total: a.page.total, loading: false, error: null, transcriptMatches };
    }
    case "failed":
      if (a.generation !== m.generation) return m;
      return { ...m, loading: false, error: a.message };
    case "select":
      if (a.index === null) return { ...m, selected: null };
      return { ...m, selected: clamp(a.index, 0, m.items.length - 1) };
    case "move": {
      if (m.items.length === 0) return m;
      const from = m.selected ?? (a.delta > 0 ? -1 : m.items.length);
      return { ...m, selected: clamp(from + a.delta, 0, m.items.length - 1) };
    }
    case "replace-item": {
      const id = timelineItemId(a.item);
      return { ...m, items: m.items.map((it) => (timelineItemId(it) === id ? a.item : it)) };
    }
  }
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v));
}

/** One row of the virtual list. */
export type TimelineRow =
  | { kind: "day"; key: string; label: string }
  | { kind: "item"; key: string; index: number; item: TimelineItem };

/** Flattens items into rows with a header before each new local day (and one "No date" group). */
export function buildRows(items: TimelineItem[], tz: string): TimelineRow[] {
  const rows: TimelineRow[] = [];
  let lastDay: string | null = null;
  items.forEach((item, index) => {
    const t = timelineItemTime(item);
    const day = t === null ? "no-date" : dayKey(t, tz);
    if (day !== lastDay) {
      rows.push({
        kind: "day",
        key: `day-${day}`,
        label: t === null ? "No date found" : formatDayHeader(t, tz),
      });
      lastDay = day;
    }
    rows.push({ kind: "item", key: timelineItemId(item), index, item });
  });
  return rows;
}

/** Row index of item `index` in `rows` (for scrolling to the selection). */
export function rowOfItem(rows: TimelineRow[], index: number): number {
  return rows.findIndex((r) => r.kind === "item" && r.index === index);
}

/**
 * Builds the backend query from the filter bar. `toUtc` turns a local `YYYY-MM-DD` into UTC
 * (start of day, or end of day when `end` is true, so `until` is inclusive).
 */
export function queryFromFilters(
  f: TimelineFilters,
  toUtc: (date: string, end: boolean) => string | null,
  cursor: string | null,
  limit = 400,
): TimelineQuery {
  const who = f.who;
  return {
    text: f.text.trim() ? f.text.trim() : null,
    chat_guids: who && !who.startsWith("person:") ? [who] : [],
    handle_keys: who.startsWith("person:") ? [who.slice("person:".length)] : [],
    kinds: f.kind ? [f.kind] : [],
    since: f.since ? toUtc(f.since, false) : null,
    until: f.until ? toUtc(f.until, true) : null,
    tag: f.tag || null,
    cursor,
    direction: "Forward",
    limit,
  };
}

/** True when any filter is set. */
export function hasFilters(f: TimelineFilters): boolean {
  return Object.values(f).some((v) => v !== "");
}
