import { describe, expect, it } from "vitest";
import type { Document, Message, TimelineItem, TimelinePage } from "../ipc-types.ts";
import { buildRows, emptyFilters, initialTimeline, queryFromFilters, rowOfItem, timelineReducer } from "./timeline.ts";

function msg(guid: string, sent: string): TimelineItem {
  const m: Message = {
    guid, source_rowid: 1, chat_guid: "c", sender: null, is_from_me: true, service: "IMessage", sent_utc: sent,
    delivered_utc: null, read_utc: null, edited_utc: null, text: "hi", subject: null, edit_history: [], unsent: false,
    unsent_parts: 0, unsent_utc: null, recently_deleted: false, deleted_utc: null, reply_to_guid: null, tapbacks: [],
    attachment_guids: [],
  };
  return { Message: m };
}

function doc(id: string, date: string | null): TimelineItem {
  const d: Document = {
    id, sha256: "0".repeat(64), size_bytes: 1, original_name: "a.pdf", original_path: "/x/a.pdf", kind: "Pdf",
    mime_type: null, title: "A", text: null, text_method: "Embedded", document_date_utc: date,
    date_source: date ? "PdfMetadata" : null, detected_dates: [], email: null, page_count: 1, local_path: null, notes: [],
  };
  return { Document: d };
}

const page = (items: TimelineItem[], next: string | null, total: number): TimelinePage => ({
  items, next_cursor: next, prev_cursor: null, total,
});

describe("timeline reducer", () => {
  it("starts a new generation on filter change and ignores stale pages", () => {
    let m = timelineReducer(initialTimeline, { type: "filters", filters: emptyFilters });
    expect(m.generation).toBe(1);
    expect(m.loading).toBe(true);
    m = timelineReducer(m, { type: "page", generation: 1, page: page([msg("a", "2025-01-01T00:00:00Z")], "c1", 2), append: false });
    m = timelineReducer(m, { type: "filters", filters: { ...emptyFilters, text: "x" } });
    const stale = timelineReducer(m, { type: "page", generation: 1, page: page([msg("z", "2025-01-01T00:00:00Z")], null, 1), append: true });
    expect(stale.items).toEqual([]);
    expect(stale.generation).toBe(2);
  });

  it("appends pages and keeps the next cursor", () => {
    let m = timelineReducer(initialTimeline, { type: "filters", filters: emptyFilters });
    m = timelineReducer(m, { type: "page", generation: 1, page: page([msg("a", "2025-01-01T00:00:00Z")], "c1", 2), append: false });
    m = timelineReducer(m, { type: "page", generation: 1, page: page([msg("b", "2025-01-02T00:00:00Z")], null, 2), append: true });
    expect(m.items).toHaveLength(2);
    expect(m.next).toBeNull();
    expect(m.loading).toBe(false);
  });

  it("moves the selection within bounds", () => {
    let m = timelineReducer(initialTimeline, { type: "filters", filters: emptyFilters });
    m = timelineReducer(m, { type: "page", generation: 1, page: page([msg("a", "2025-01-01T00:00:00Z"), msg("b", "2025-01-01T01:00:00Z")], null, 2), append: false });
    m = timelineReducer(m, { type: "move", delta: 1 });
    expect(m.selected).toBe(0);
    m = timelineReducer(m, { type: "move", delta: 5 });
    expect(m.selected).toBe(1);
    m = timelineReducer(m, { type: "move", delta: -9 });
    expect(m.selected).toBe(0);
  });

  it("replaces an item in place (date set by the person)", () => {
    let m = timelineReducer(initialTimeline, { type: "filters", filters: emptyFilters });
    m = timelineReducer(m, { type: "page", generation: 1, page: page([doc("d1", null)], null, 1), append: false });
    m = timelineReducer(m, { type: "replace-item", item: doc("d1", "2025-05-05T12:00:00Z") });
    const first = m.items[0];
    expect(first && "Document" in first ? first.Document.document_date_utc : null).toBe("2025-05-05T12:00:00Z");
  });
});

describe("timeline rows", () => {
  it("adds a header per local day and a final no-date group", () => {
    const items = [msg("a", "2025-03-04T03:00:00Z"), msg("b", "2025-03-04T16:00:00Z"), doc("d", null)];
    const chicago = buildRows(items, "America/Chicago");
    expect(chicago.filter((r) => r.kind === "day").map((r) => (r.kind === "day" ? r.label : ""))).toEqual([
      "Monday, March 3, 2025",
      "Tuesday, March 4, 2025",
      "No date found",
    ]);
    const utc = buildRows(items, "UTC");
    expect(utc.filter((r) => r.kind === "day")).toHaveLength(2);
    expect(rowOfItem(chicago, 1)).toBe(3);
  });
});

describe("query from filters", () => {
  const toUtc = (d: string, end: boolean) => `${d}T${end ? "23:59:59" : "00:00:00"}Z`;
  it("maps who to chats or people and keeps until inclusive", () => {
    const q = queryFromFilters({ ...emptyFilters, who: "person:+15555550142", since: "2025-01-01", until: "2025-01-31", kind: "Message", text: "  pickup " }, toUtc, null);
    expect(q.handle_keys).toEqual(["+15555550142"]);
    expect(q.chat_guids).toEqual([]);
    expect(q.until).toBe("2025-01-31T23:59:59Z");
    expect(q.kinds).toEqual(["Message"]);
    expect(q.text).toBe("pickup");
    const c = queryFromFilters({ ...emptyFilters, who: "iMessage;-;+15555550142" }, toUtc, "cur");
    expect(c.chat_guids).toEqual(["iMessage;-;+15555550142"]);
    expect(c.cursor).toBe("cur");
    expect(c.text).toBeNull();
  });
});
