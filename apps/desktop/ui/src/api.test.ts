import { beforeAll, describe, expect, it } from "vitest";
import { api, isApiError, runJob, setBackend, toApiError } from "./api.ts";
import { createMockBackend } from "./mock/backend.ts";
import type { DocsDone, ImportDone, TimelineQuery } from "./ipc-types.ts";

const SAMPLE = "/Users/example/Evidence Vault/Example custody case";
const q = (over: Partial<TimelineQuery> = {}): TimelineQuery => ({
  text: null, chat_guids: [], handle_keys: [], kinds: [], since: null, until: null, tag: null,
  cursor: null, direction: "Forward", limit: 400, ...over,
});

beforeAll(async () => {
  setBackend(createMockBackend());
  await api.acknowledgeDisclaimer();
  await api.vaultOpen(SAMPLE, "example passphrase");
});

describe("errors", () => {
  it("normalizes anything into { code, message }", () => {
    expect(toApiError("boom")).toEqual({ code: "Internal", message: "boom" });
    expect(isApiError({ code: "Io", message: "x" })).toBe(true);
    expect(isApiError(new Error("x"))).toBe(false);
  });

  it("rejects a wrong passphrase with a plain message", async () => {
    await expect(api.vaultOpen(SAMPLE, "wrong")).rejects.toMatchObject({ code: "WrongPassphrase" });
  });
});

describe("mock backend", () => {
  it("reports state and a case overview with 3,000 timeline items", async () => {
    const s = await api.appState();
    expect(s.first_run).toBe(false);
    expect(s.unlocked?.case_name).toBe("Example custody case");
    const home = await api.caseOverview();
    expect(home.overview.message_count + home.overview.document_count).toBe(3000);
    expect(home.next_step).toBe("PrepareOvernight");
    expect(home.path.next).toBe("Overnight");
  });

  it("pages forward and backward with opaque cursors, documents without a date last", async () => {
    const first = await api.timeline(q());
    expect(first.total).toBe(3000);
    expect(first.items).toHaveLength(400);
    expect(first.prev_cursor).toBeNull();
    const second = await api.timeline(q({ cursor: first.next_cursor }));
    const back = await api.timeline(q({ cursor: second.prev_cursor, direction: "Backward" }));
    expect(back.items.map((i) => ("Message" in i ? i.Message.guid : i.Document.id))).toEqual(
      first.items.map((i) => ("Message" in i ? i.Message.guid : i.Document.id)),
    );
    const last = await api.timeline(q({ direction: "Backward", limit: 10 }));
    expect(last.next_cursor).toBeNull();
    const tail = last.items[last.items.length - 1];
    expect(tail && "Document" in tail ? tail.Document.document_date_utc : "dated").toBeNull();
    // Everything is in time order.
    const times = first.items.map((i) => ("Message" in i ? i.Message.sent_utc : i.Document.document_date_utc ?? "~"));
    expect([...times].sort()).toEqual(times);
  });

  it("filters by text, kind and person", async () => {
    const docs = await api.timeline(q({ kinds: ["Document"], limit: 1000 }));
    expect(docs.total).toBe(140);
    const hits = await api.timeline(q({ text: "pickup" }));
    expect(hits.total).toBeGreaterThan(0);
    for (const i of hits.items) {
      const t = "Message" in i ? (i.Message.text ?? "") : `${i.Document.title} ${i.Document.text ?? ""}`;
      expect(t.toLowerCase()).toContain("pickup");
    }
    const jordan = await api.timeline(q({ handle_keys: ["+15555550108"], limit: 1000 }));
    expect(jordan.items.every((i) => "Message" in i)).toBe(true);
  });

  it("rejects a cursor it did not make", async () => {
    await expect(api.timeline(q({ cursor: "not-a-cursor" }))).rejects.toMatchObject({ code: "InvalidInput" });
  });

  it("adds and removes tags and notes on messages and documents", async () => {
    const page = await api.timeline(q({ limit: 5 }));
    const first = page.items[0];
    const guid = first && "Message" in first ? first.Message.guid : (first?.Document.id ?? "");
    expect(await api.tagAdd(guid, "Missed Exchange")).toBe(true);
    expect(await api.tagAdd(guid, "Missed Exchange")).toBe(false);
    expect(await api.tagsFor(guid)).toContain("Missed Exchange");
    expect(await api.tagRemove(guid, "Missed Exchange")).toBe(true);
    const note = await api.noteAdd(guid, "Picked up late");
    expect((await api.notesFor(guid)).map((n) => n.id)).toContain(note.id);
    await expect(api.noteAdd(guid, "   ")).rejects.toMatchObject({ code: "InvalidInput" });
  });

  it("sets a document date as UserSet", async () => {
    const undated = await api.timeline(q({ kinds: ["Document"], direction: "Backward", limit: 1 }));
    const d = undated.items[0];
    if (!d || !("Document" in d)) throw new Error("no document");
    const updated = await api.documentSetDate(d.Document.id, "2025-05-05T17:00:00Z");
    expect(updated.date_source).toBe("UserSet");
    expect(updated.document_date_utc).toBe("2025-05-05T17:00:00Z");
  });

  it("gives ± context in the same chat", async () => {
    const page = await api.timeline(q({ kinds: ["Message"], limit: 200 }));
    const m = page.items[150];
    if (!m || !("Message" in m)) throw new Error("no message");
    const ctx = await api.messageContext(m.Message.guid, { Around: { n: 3 } });
    expect(ctx.messages.length).toBeLessThanOrEqual(7);
    expect(ctx.messages.some((x) => x.guid === m.Message.guid)).toBe(true);
    expect(ctx.messages.every((x) => x.chat_guid === m.Message.chat_guid)).toBe(true);
  });

  it("previews an exhibit from tags with context and gaps", async () => {
    const p = await api.exportPreview({
      selection: { chat_guids: [], handle_keys: [], since: null, until: null, tags: ["For exhibit"], context: 2 },
      document_ids: [], exhibit_label: "B", bates_start: 1, timezone: "UTC", include_image_appendix: false, title: null, out_dir: null,
      stamped_copies: true, chronology_docx: true, chronology_xlsx: true, chronology_private_notes: false, print_tag_names: false,
    });
    expect(p.selected_messages).toBeGreaterThan(0);
    expect(p.context_messages).toBeGreaterThan(0);
    expect(p.bates_prefix).toBe("EX-B-");
  });

  it("asks for the backup password, then rejects a wrong one", async () => {
    const found = await api.sourcesDiscover();
    const enc = found.backups.find((b) => b.encrypted);
    if (!enc) throw new Error("no encrypted backup");
    await expect(api.sourceOpen({ Backup: { path: enc.path } }, null)).rejects.toMatchObject({ code: "PasswordRequired" });
    await expect(api.sourceOpen({ Backup: { path: enc.path } }, "wrong")).rejects.toMatchObject({ code: "WrongPassword" });
    const s = await api.sourceOpen({ Backup: { path: enc.path } }, "example-backup-pass");
    const threads = await api.sourceThreads(s.session);
    expect(threads[0]?.message_count).toBeGreaterThanOrEqual(threads[1]?.message_count ?? 0);
  });
});

describe("jobs", () => {
  it("runs a document import with per-file progress and skips what it can't read", async () => {
    const progress: string[] = [];
    const done = await new Promise<DocsDone>((resolve, reject) => {
      runJob(
        () => api.documentsImport(["/Users/example/a.pdf", "/Users/example/b.zip"]),
        "docs-progress",
        "docs-done",
        (p) => p.current && progress.push(p.current),
        resolve,
      ).catch(reject);
    });
    expect(progress).toEqual(["a.pdf", "b.zip"]);
    expect(done.documents).toHaveLength(1);
    expect(done.skipped.map((s) => s.path)).toEqual(["/Users/example/b.zip"]);
    expect(done.summary?.documents_added).toBe(1);
  });

  it("cancels an import and reports Cancelled", async () => {
    const found = await api.sourcesDiscover();
    const plain = found.backups.find((b) => !b.encrypted);
    if (!plain) throw new Error("no plain backup");
    const s = await api.sourceOpen({ Backup: { path: plain.path } }, null);
    const done = await new Promise<ImportDone>((resolve, reject) => {
      runJob(
        () => api.importStart(s.session, { chat_guids: ["SMS;-;+15555550108"], handle_keys: [], since: null, until: null }),
        "import-progress",
        "import-done",
        () => undefined,
        resolve,
        (job) => void api.jobCancel(job),
      ).catch(reject);
    });
    expect(done.summary).toBeNull();
    expect(done.error?.code).toBe("Cancelled");
  });
});

describe("WhatsApp", () => {
  it("lists WhatsApp chats next to Messages ones and imports a chat export as its own weaker record", async () => {
    const found = await api.sourcesDiscover();
    const enc = found.backups.find((b) => b.encrypted);
    if (!enc) throw new Error("no encrypted backup");
    const s = await api.sourceOpen({ Backup: { path: enc.path } }, "example-backup-pass");
    expect(s.whatsapp).toEqual(["WhatsApp"]);
    const threads = await api.sourceThreads(s.session);
    expect(threads.some((t) => t.service === "WhatsApp")).toBe(true);
    expect(threads.some((t) => t.service !== "WhatsApp")).toBe(true);

    await expect(api.chatExportPreview("/Users/example/Downloads/notes.txt")).rejects.toMatchObject({ code: "InvalidInput" });
    const info = await api.chatExportPreview("/Users/example/Downloads/WhatsApp Chat - Alex Example.zip");
    expect(info.warning).toContain("weaker than a phone backup");
    const me = info.preview.names[1]?.name ?? null;
    const done = await new Promise<ImportDone>((resolve, reject) => {
      runJob(() => api.chatExportImport(info.path, me, info.time_zone, info.preview.date_order), "import-progress", "import-done", () => undefined, resolve).catch(reject);
    });
    expect(done.error).toBeNull();
    expect(done.summary?.messages_added).toBeGreaterThan(0);
    const home = await api.caseOverview();
    expect(home.overview.records.some((r) => r.source_kind === "WhatsAppChatExport")).toBe(true);
    const page = await api.timeline(q({ chat_guids: ["whatsapp-export:alex-example"], limit: 5 }));
    expect(page.items.every((i) => "Message" in i && i.Message.service === "WhatsApp")).toBe(true);
  }, 30_000);
});
