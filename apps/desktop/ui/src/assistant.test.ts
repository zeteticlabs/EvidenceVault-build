/** Records helper: answer parsing, chips, removed list, safety box, chat cleared on lock (fictional data only). */
import { beforeAll, describe, expect, it } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { api, setBackend } from "./api.ts";
import { createMockBackend } from "./mock/backend.ts";
import { AppContext, type AppCtx } from "./context.ts";
import { initialAppModel } from "./state/app.ts";
import { ANSWER_FOOTER, AnswerView, stageOf } from "./screens/Ask.tsx";
import { ask, chatTurns, clearChat, parseAnswer, parseInline, plainItemLine, STARTERS } from "./state/assistant.ts";
import type { AssistantAnswer, AssistantStatus } from "./ipc-types.ts";

const SAMPLE = "/Users/example/Evidence Vault/Example custody case";

const until = async (check: () => boolean, ms = 20_000) => {
  const end = Date.now() + ms;
  while (!check()) {
    if (Date.now() > end) throw new Error("timed out");
    await new Promise((r) => setTimeout(r, 20));
  }
};

const ANSWER: AssistantAnswer = {
  text: [
    "**What the record shows**",
    "- Pickup was logged at 6:40 pm [S1].",
    "- Both parents wrote about it [S1, S2].",
    "- A label the app never sent [S9].",
    "",
    "Based on 12 items shown to me.",
  ].join("\n"),
  sources: [
    { label: "S1", item_id: "msg-1", kind: "message", when_utc: "2026-03-14T23:02:00Z", who: "Alex Example", excerpt: "I'm running late." },
    { label: "S2", item_id: "doc-2", kind: "document", when_utc: null, who: "You", excerpt: "Parenting plan, page 3." },
  ],
  removed: ["Alex is always late [S7]."],
  items_considered: 12,
  model_id: "gemma4-e4b",
  elapsed_ms: 9000,
  safety: false,
};

function render(answer: AssistantAnswer): string {
  const ctx = {
    model: initialAppModel,
    dispatch: () => undefined,
    settings: { auto_lock_minutes: 5, discreet_mode: false, look: "sky", default_timezone: "America/Chicago", context_messages: 10, late_night_start_hour: 23, late_night_end_hour: 5 },
    openCase: null,
    go: () => undefined,
    saveSettings: async () => undefined,
    lock: async () => undefined,
    isMock: true,
  } as AppCtx;
  return renderToStaticMarkup(createElement(AppContext.Provider, { value: ctx }, createElement(AnswerView, { answer, tz: "America/Chicago", turnId: 1 })));
}

describe("answer parsing", () => {
  it("splits [S#] labels, grouped labels and bold text", () => {
    expect(parseInline("Late [S1, S2] and **bold** [S3]")).toEqual([
      { t: "text", text: "Late " },
      { t: "src", label: "S1" },
      { t: "src", label: "S2" },
      { t: "text", text: " and " },
      { t: "bold", text: "bold" },
      { t: "text", text: " " },
      { t: "src", label: "S3" },
    ]);
  });
  it("drops the safety block and the 'Based on' line, keeps headings and bullets", () => {
    const blocks = parseAnswer('"If you or your children are in danger right now, call 911.\nIf you are thinking about hurting yourself, call or text 988."\n**Gaps**\n- None [S1]\nBased on 3 items shown to me.');
    expect(blocks.map((b) => b.t)).toEqual(["heading", "bullet"]);
  });
  it("shows an evidence line the AI copied as it is in plain words", () => {
    expect(plainItemLine("[S8] | 2026-09-05 23:48 | message (WhatsApp) | Alex Example -> You | Pathetic.")).toBe(
      "Alex Example, 2026-09-05 23:48: “Pathetic.” [S8]",
    );
    expect(plainItemLine("You asked to swap [S1].")).toBe("You asked to swap [S1].");
    const [b] = parseAnswer("- [S2] | 2026-03-14 18:30 | message (iMessage) | Alex Example -> You | No.");
    expect(b?.t === "bullet" && b.parts.at(-1)).toEqual({ t: "src", label: "S2" });
  });
  it("has the 8 starter questions", () => {
    expect(STARTERS).toHaveLength(8);
    expect(new Set(STARTERS.map((s) => s.id)).size).toBe(8);
  });
});

describe("answer view", () => {
  it("renders every known [S#] as a chip and an unknown one as plain text", () => {
    const html = render(ANSWER);
    expect(html.match(/class="src-chip"/g)).toHaveLength(3);
    expect(html).toContain('aria-label="Source S1: Alex Example');
    expect(html).toContain("[S9]");
    expect(html).toContain("Open in timeline");
    expect(html).toContain("I&#x27;m running late.");
  });
  it("counts the removed lines without showing them, the item count and the footer", () => {
    const html = render(ANSWER);
    expect(html).toMatch(/1 line was left out because it could not be checked against your records\./);
    // A removed line may hold a made-up quote: never shown word for word.
    expect(html).not.toContain("Alex is always late [S7].");
    expect(html).toContain("Based on 12 items");
    expect(html).toContain(ANSWER_FOOTER);
    expect(render({ ...ANSWER, removed: [] })).not.toContain("left out");
  });
  it("shows the safety box only when safety is true", () => {
    expect(render(ANSWER)).not.toContain("If you need help now");
    const html = render({ ...ANSWER, safety: true });
    expect(html).toContain("If you need help now");
    expect(html).toContain("1-800-799-7233");
    expect(html).toContain("call or text 988");
  });
});

describe("screen states", () => {
  const base: AssistantStatus = {
    available: true,
    unavailable_reason: null,
    total_memory_gb: 16,
    enabled: false,
    notice_acknowledged: false,
    options: [],
    active_model: null,
    download: null,
  };
  it("goes unavailable → notice → choose → ready", () => {
    expect(stageOf({ ...base, available: false })).toBe("unavailable");
    expect(stageOf(base)).toBe("notice");
    expect(stageOf({ ...base, notice_acknowledged: true })).toBe("choose");
    expect(stageOf({ ...base, notice_acknowledged: true, enabled: true, active_model: "gemma4-e4b" })).toBe("ready");
    expect(stageOf({ ...base, notice_acknowledged: true, enabled: true, active_model: "gemma4-e4b", download: { job: "j", model_id: "gemma4-12b", done_bytes: 0, total_bytes: 1 } })).toBe("choose");
  });
});

describe("chat in memory", () => {
  beforeAll(async () => {
    setBackend(createMockBackend());
    await api.acknowledgeDisclaimer();
    await api.vaultOpen(SAMPLE, "example passphrase");
    await api.assistantAcknowledgeNotice();
    const m = await api.assistantImportModel("/Users/example/Downloads/gemma-4-E4B_q4_0-it.gguf");
    await api.assistantSetActive(m.id);
  });

  it("streams, then lands the checked answer", async () => {
    clearChat();
    await ask({ question: "Late pickups?", chat_guids: [], since: null, until: null, tag: null, starter: "late_exchanges" }, "");
    await until(() => (chatTurns()[0]?.words ?? 0) > 0);
    await until(() => chatTurns()[0]?.status === "done");
    expect(chatTurns()[0]?.answer?.removed.length).toBe(1);
    expect(chatTurns()[0]?.answer?.sources.length).toBeGreaterThan(0);
  }, 30_000);

  it("is cleared on lock and ignores late tokens from the old answer", async () => {
    clearChat();
    await ask({ question: "Anything about school?", chat_guids: [], since: null, until: null, tag: null, starter: null }, "");
    await until(() => (chatTurns()[0]?.words ?? 0) > 0);
    clearChat(); // what App does on the `locked` event
    expect(chatTurns()).toEqual([]);
    await new Promise((r) => setTimeout(r, 300));
    expect(chatTurns()).toEqual([]);
  });
});
