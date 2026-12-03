/**
 * Mock records helper. URL `?assistant=unavailable|new|big|ready` picks the starting state
 * (default `new`: not set up yet). Answers stream a fixed sample built from the sample case.
 */
import type { AnswerSource, ApiError, AssistantAnswer, AssistantStatus, Commands, Events, Message, ModelOption } from "../ipc-types.ts";

type Emit = <E extends keyof Events>(event: E, payload: Events[E]) => void;

const CATALOG: Array<Omit<ModelOption, "recommended" | "installed">> = [
  { id: "gemma4-e4b", name: "Standard (Gemma 4 E4B)", download_bytes: 5_154_941_280, memory_note: "For computers with 16 GB of memory or more." },
  { id: "gemma4-12b", name: "Larger (Gemma 4 12B)", download_bytes: 6_975_879_296, memory_note: "Recommended with 32 GB of memory or more. Slower, more careful answers." },
];

function apiErr(code: ApiError["code"], message: string): ApiError {
  return { code, message };
}

/** Builds the mock helper's command handlers. */
export function createMockAssistant(opts: {
  mode: string | null;
  emit: Emit;
  newJob: () => string;
  isCancelled: (job: string) => boolean;
  messages: () => Message[];
  name: (key: string | null) => string;
  /** Turns of recordings to cite (RECORDINGS.md 5.1), read when an answer is made. */
  recordingSources?: () => Array<Omit<AnswerSource, "label">>;
}) {
  // `big` (`?assistant=big`): a 36 GB computer, offered both models; otherwise 16 GB, Standard only.
  const big = opts.mode === "big";
  const mode = big ? "new" : (opts.mode ?? "new");
  let acknowledged = mode === "ready";
  const installed = new Set<string>(mode === "ready" ? ["gemma4-e4b"] : []);
  let active: string | null = mode === "ready" ? "gemma4-e4b" : null;
  let enabled = mode === "ready";
  let download: AssistantStatus["download"] = null;
  const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

  const status = (): AssistantStatus => ({
    available: mode !== "unavailable",
    unavailable_reason:
      mode === "unavailable" ? "This computer has 8 GB of memory. The helper needs at least 16 GB to run well, so it is turned off here." : null,
    total_memory_gb: mode === "unavailable" ? 8 : big ? 36 : 16,
    enabled,
    notice_acknowledged: acknowledged,
    options: (mode === "unavailable" ? [] : big ? CATALOG : CATALOG.slice(0, 1)).map((c) => ({
      ...c,
      recommended: c.id === (big ? "gemma4-12b" : "gemma4-e4b"),
      installed: installed.has(c.id),
    })),
    active_model: active,
    download,
  });

  const sampleAnswer = (question: string): { raw: string; answer: AssistantAnswer } => {
    const msgs = opts.messages();
    const find = (text: string) => [...msgs].reverse().find((m) => m.text === text);
    const picks: Array<[string, string]> = [
      ["S1", "I won't be able to make the exchange this weekend."],
      ["S2", "That's the third missed exchange this month. Please confirm Sunday."],
      ["S3", "Waited until 6:30, nobody came. Heading home."],
      ["S4", "I'm running about 20 minutes late, sorry."],
      ["S5", "Stop changing the schedule at the last minute."],
    ];
    const sources: AnswerSource[] = [];
    for (const [label, text] of picks) {
      const m = find(text);
      if (!m) continue;
      sources.push({ label, item_id: m.guid, kind: "message", when_utc: m.sent_utc, who: m.is_from_me ? "You" : opts.name(m.sender), excerpt: text });
    }
    // Recorded conversations: one confirmed turn and one not confirmed, cited like the messages.
    const recLines: string[] = [];
    for (const r of (opts.recordingSources?.() ?? []).slice(0, 2)) {
      const label = `S${sources.length + 1}`;
      sources.push({ ...r, label });
      recLines.push(`- In a recorded conversation, ${r.who} said "${r.excerpt}" [${label}]`);
    }
    const removedLine = "- Alex has missed every exchange since March [S9].";
    const safety = /danger|hurt|afraid|scared|violence|unsafe|safety/i.test(question);
    const lines = [
      ...(safety ? ["I hear that you are worried. Here is help you can reach at any time, and then what your records show."] : []),
      "**What the record shows**",
      "- Alex wrote that they could not make the exchange that weekend [S1].",
      "- You wrote \"Waited until 6:30, nobody came. Heading home.\" [S3]",
      "- You asked Alex to confirm Sunday after a missed exchange [S2].",
      "- Alex wrote \"I'm running about 20 minutes late, sorry.\" [S4]",
      ...recLines,
      removedLine,
      "",
      "**What the other side may point to**",
      "- Alex wrote \"Stop changing the schedule at the last minute.\" [S5]",
      "",
      "**Gaps**",
      "- The agreed pickup time for these weekends is not in these items. You could search for \"parenting plan\".",
      "",
      "**Questions for your lawyer**",
      "- How should missed exchanges be shown in an exhibit?",
      "- Should the late pickups be listed with the missed ones?",
      "",
      "Based on 46 items shown to me.",
    ];
    const raw = lines.join("\n");
    return {
      raw,
      answer: {
        text: lines.filter((l) => l !== removedLine).join("\n"),
        sources,
        removed: ["Alex has missed every exchange since March [S9]."],
        items_considered: 46,
        model_id: active ?? "gemma4-e4b",
        elapsed_ms: 18_400,
        safety,
      },
    };
  };

  const handlers = {
    async assistant_status(): Promise<AssistantStatus> {
      return status();
    },
    async assistant_acknowledge_notice(): Promise<null> {
      acknowledged = true;
      return null;
    },
    async assistant_download({ model_id }: Commands["assistant_download"]["args"]) {
      const opt = CATALOG.find((c) => c.id === model_id);
      if (!opt) throw apiErr("InvalidInput", "That model isn't one the app knows.");
      if (download) throw apiErr("Busy", "A download is already running.");
      const job = opts.newJob();
      const total = opt.download_bytes;
      download = { job, model_id, done_bytes: 0, total_bytes: total };
      void (async () => {
        const steps = 80;
        for (let s = 1; s <= steps; s += 1) {
          await sleep(220);
          if (opts.isCancelled(job)) {
            download = null;
            opts.emit("assistant-download-done", { job, ok: false, error: apiErr("Cancelled", "Download stopped. Nothing was kept.") });
            return;
          }
          const done = Math.round((total * s) / steps);
          download = { job, model_id, done_bytes: done, total_bytes: total };
          opts.emit("assistant-download-progress", { job, done_bytes: done, total_bytes: total });
        }
        download = null;
        installed.add(model_id);
        active = model_id;
        enabled = true;
        opts.emit("assistant-download-done", { job, ok: true, error: null });
      })();
      return { job };
    },
    async assistant_import_model({ path }: Commands["assistant_import_model"]["args"]): Promise<ModelOption> {
      await sleep(1200);
      const opt = /12b/i.test(path) ? CATALOG[1] : /e4b/i.test(path) ? CATALOG[0] : undefined;
      if (!opt) throw apiErr("InvalidInput", "That file isn't one of the models the app can use. Its fingerprint doesn't match. Nothing was copied.");
      installed.add(opt.id);
      active = opt.id;
      enabled = true;
      return { ...opt, recommended: opt.id === "gemma4-12b", installed: true };
    },
    async assistant_remove_model({ model_id }: Commands["assistant_remove_model"]["args"]): Promise<null> {
      installed.delete(model_id);
      if (active === model_id) {
        active = null;
        enabled = false;
      }
      return null;
    },
    async assistant_set_active({ model_id }: Commands["assistant_set_active"]["args"]): Promise<null> {
      if (!installed.has(model_id)) throw apiErr("NotFound", "That model isn't on this computer yet.");
      active = model_id;
      enabled = true;
      return null;
    },
    async assistant_disable(): Promise<null> {
      enabled = false;
      active = null;
      return null;
    },
    async assistant_ask({ request }: Commands["assistant_ask"]["args"]) {
      if (!enabled || !active) throw apiErr("Unsupported", "The helper isn't set up yet.");
      if (!request.question.trim()) throw apiErr("InvalidInput", "Type a question first.");
      const job = opts.newJob();
      const { raw, answer } = sampleAnswer(request.question);
      void (async () => {
        await sleep(900);
        let i = 0;
        while (i < raw.length) {
          if (opts.isCancelled(job)) {
            opts.emit("assistant-done", { job, answer: null, error: apiErr("Cancelled", "Stopped.") });
            return;
          }
          const n = 3 + ((i * 7) % 5);
          opts.emit("assistant-token", { job, text: raw.slice(i, i + n) });
          i += n;
          await sleep(28);
        }
        await sleep(400);
        opts.emit("assistant-done", { job, answer, error: null });
      })();
      return { job };
    },
  };
  /** What the overnight mock needs to know (and change) about the helper. */
  const state = {
    available: () => mode !== "unavailable",
    unavailableReason: () => status().unavailable_reason,
    noticeAcknowledged: () => acknowledged,
    acknowledge: () => {
      acknowledged = true;
    },
    /** The model the overnight review would use, installed or not. */
    model: () => CATALOG.find((c) => c.id === (active ?? "gemma4-e4b")) ?? CATALOG[0],
    installed: () => installed.size > 0,
    install: (id = "gemma4-e4b") => {
      installed.add(id);
      if (!active) active = id;
      enabled = true;
    },
  };
  return Object.assign(handlers, { state });
}
