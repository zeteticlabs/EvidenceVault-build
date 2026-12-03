import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { api, runJob, type Unlisten } from "../api.ts";
import { useApp } from "../context.ts";
import type { AnswerSource, ApiError, AssistantAnswer, AssistantStatus, DownloadState, Handle, ModelOption, People, TagInfo } from "../ipc-types.ts";
import { formatDateTime, localEndOfDayUtc, localToUtc, plural } from "../lib/format.ts";
import { chatLabel } from "../lib/words.ts";
import { ErrorBox, PageHead, radioGroupKeys, radioTabIndex, useFocusHeading } from "../components/ui.tsx";
import { JobCard } from "../components/JobCard.tsx";
import { useTimeLeft } from "../lib/jobSteps.ts";
import { formatOffset } from "../lib/recordings.ts";
import { openRecording } from "../state/recordingNav.ts";
import { SAFETY_LINES, STARTERS, ask, clearChat, isWriting, parseAnswer, stopWriting, useChat, type Block, type Inline, type Turn } from "../state/assistant.ts";

/** Download sizes in decimal GB, as download sites show them: 5154941280 → "5.2 GB". */
export function gb(bytes: number): string {
  return `${(bytes / 1e9).toFixed(1)} GB`;
}

/** Footer under every answer. */
export const ANSWER_FOOTER = "Not legal advice. Answers are not saved. Check every source before relying on it.";

/** Screen: "Ask your records". Not available → not set up → choose a model → ready. */
export function AskScreen() {
  const [status, setStatus] = useState<AssistantStatus | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  useFocusHeading(status === null ? "ask-loading" : stageOf(status));

  const reload = useCallback(async () => {
    try {
      setStatus(await api.assistantStatus());
      setError(null);
    } catch (e) {
      setError(e as ApiError);
    }
  }, []);
  useEffect(() => {
    void reload();
  }, [reload]);

  if (!status) {
    return (
      <div className="page">
        <PageHead title="Ask your records" lede="Checking this computer…" />
        <ErrorBox error={error} />
      </div>
    );
  }
  switch (stageOf(status)) {
    case "unavailable":
      return <NotAvailable reason={status.unavailable_reason} />;
    case "notice":
      return <SetupNotice onDone={reload} />;
    case "choose":
      return <ChooseModel status={status} onDone={reload} />;
    case "ready":
      return <Ready status={status} />;
  }
}

/** Which state the screen is in. */
export function stageOf(s: AssistantStatus): "unavailable" | "notice" | "choose" | "ready" {
  if (!s.available) return "unavailable";
  if (!s.notice_acknowledged) return "notice";
  if (!s.enabled || !s.active_model || s.download) return "choose";
  return "ready";
}

function NotAvailable({ reason }: { reason: string | null }) {
  return (
    <div className="page">
      <PageHead title="Ask your records" lede="The AI helper isn't available on this computer yet." />
      <div className="soft-note">
        {reason ?? "It needs a Mac with Apple silicon or a 64-bit Windows PC, and at least 16 GB of memory."} Everything else in the app works as before.
      </div>
    </div>
  );
}

function SetupNotice({ onDone }: { onDone: () => Promise<void> }) {
  const { go } = useApp();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const accept = async () => {
    setBusy(true);
    try {
      await api.assistantAcknowledgeNotice();
      await onDone();
    } catch (e) {
      setError(e as ApiError);
      setBusy(false);
    }
  };
  return (
    <div className="page">
      <PageHead
        title="Ask your records"
        lede="An optional AI helper that answers questions about your messages and documents, using only what is in this case."
      />
      <div className="stack">
        <AssistantNotice />
        <ErrorBox error={error} />
        <div className="row">
          <button className="btn btn-primary" onClick={() => void accept()} disabled={busy}>
            Set up the AI helper
          </button>
          <button className="btn btn-quiet" onClick={() => go("home")}>
            Not now
          </button>
        </div>
      </div>
    </div>
  );
}

function ChooseModel({ status, onDone }: { status: AssistantStatus; onDone: () => Promise<void> }) {
  const firstPick = status.download?.model_id ?? status.options.find((o) => o.installed)?.id ?? status.options.find((o) => o.recommended)?.id ?? status.options[0]?.id ?? "";
  const [pick, setPick] = useState(firstPick);
  const [dl, setDl] = useState<DownloadState | null>(status.download);
  const [error, setError] = useState<ApiError | string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const stopRef = useRef<Unlisten | null>(null);
  const chosen = status.options.find((o) => o.id === pick);
  const dlLeft = useTimeLeft(dl !== null, dl && dl.total_bytes > 0 ? dl.done_bytes / dl.total_bytes : null);

  const finish = useCallback(
    (ok: boolean, err: ApiError | null | undefined, modelId: string) => {
      setDl(null);
      if (ok) {
        void api
          .assistantSetActive(modelId)
          .catch(() => undefined)
          .then(onDone);
      }
      else if (err?.code === "Cancelled") setError("Download stopped. Press Download to start again; it continues where it stopped.");
      else setError(`The download didn't finish. ${err?.message ?? "Check the internet connection and try again."}`);
    },
    [onDone],
  );

  // A download that was already running when this screen opened.
  useEffect(() => {
    const job = status.download?.job;
    if (!job) return;
    const offs: Unlisten[] = [];
    void api.on("assistant-download-progress", (p) => {
      if (p.job === job) setDl((d) => (d ? { ...d, done_bytes: p.done_bytes, total_bytes: p.total_bytes } : d));
    }).then((f) => offs.push(f));
    void api.on("assistant-download-done", (d) => {
      if (d.job === job) finish(d.ok, d.error, status.download?.model_id ?? "");
    }).then((f) => offs.push(f));
    return () => offs.forEach((f) => f());
  }, [status.download?.job, status.download?.model_id, finish]);

  useEffect(() => () => stopRef.current?.(), []);

  const download = async () => {
    if (!chosen) return;
    setError(null);
    try {
      const { stop } = await runJob(
        () => api.assistantDownload(chosen.id),
        "assistant-download-progress",
        "assistant-download-done",
        (p) => setDl({ job: p.job, model_id: chosen.id, done_bytes: p.done_bytes, total_bytes: p.total_bytes }),
        (d) => finish(d.ok, d.error, chosen.id),
        (job) => setDl({ job, model_id: chosen.id, done_bytes: 0, total_bytes: chosen.download_bytes }),
      );
      stopRef.current = stop;
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const useInstalled = async () => {
    if (!chosen) return;
    setBusy("Turning it on…");
    try {
      await api.assistantSetActive(chosen.id);
      await onDone();
    } catch (e) {
      setError(e as ApiError);
      setBusy(null);
    }
  };

  const importFile = async () => {
    setError(null);
    const [path] = await api.pickFiles("Choose the AI helper file (.gguf)");
    if (!path) return;
    setBusy("Checking the file's fingerprint… this can take a minute.");
    try {
      const m = await api.assistantImportModel(path);
      await api.assistantSetActive(m.id);
      await onDone();
    } catch (e) {
      setError(e as ApiError);
      setBusy(null);
    }
  };

  if (dl) {
    const name = status.options.find((o) => o.id === dl.model_id)?.name ?? "the AI helper";
    return (
      <div className="page">
        <PageHead title="Ask your records" lede={`Getting the AI helper files (${name}). You can keep using the app while they download.`} />
        <JobCard
          title="Downloading the AI helper"
          phase="running"
          running={{
            activity: `Downloading the AI helper: ${gb(dl.done_bytes)} of ${gb(dl.total_bytes)}`,
            steps: [],
            timeLeft: dlLeft,
            fraction: dl.total_bytes > 0 ? dl.done_bytes / dl.total_bytes : null,
            meanwhile: "You can go to other screens. The files are checked against their fingerprint when they finish.",
            lockNote: null,
            warning: null,
            stop: { label: "Stop", onPress: () => void api.jobCancel(dl.job).catch(() => undefined) },
          }}
        />
      </div>
    );
  }

  return (
    <div className="page">
      <PageHead
        title="Choose the AI helper files"
        lede={`This computer has ${Math.round(status.total_memory_gb)} GB of memory. The recommended one is marked.`}
      />
      <div className="stack">
        {status.speed_note && <p className="soft-note">{status.speed_note}</p>}
        <div className="options" role="radiogroup" aria-label="AI helper files" onKeyDown={radioGroupKeys}>
          {status.options.map((o: ModelOption, i) => (
            <button
              key={o.id}
              className="option"
              role="radio"
              aria-checked={pick === o.id}
              tabIndex={radioTabIndex(pick === o.id, i, status.options.some((x) => x.id === pick))}
              onClick={() => setPick(o.id)}
            >
              <span className="option-body">
                <span className="option-title">
                  {o.name} {o.recommended && <span className="pill pill-accent">Recommended</span>}{" "}
                  {o.installed && <span className="pill">On this computer</span>}
                </span>
                <span className="meta">
                  {gb(o.download_bytes)} · {o.memory_note}
                </span>
              </span>
            </button>
          ))}
        </div>
        <ErrorBox error={error} />
        {busy ? (
          <p className="meta" role="status">
            {busy}
          </p>
        ) : (
          <div className="row">
            {chosen?.installed ? (
              <button className="btn btn-primary" onClick={() => void useInstalled()}>
                Use these files
              </button>
            ) : (
              <button className="btn btn-primary" onClick={() => void download()} disabled={!chosen}>
                Download ({chosen ? gb(chosen.download_bytes) : ""})
              </button>
            )}
            <button className="btn" onClick={() => void importFile()}>
              Use AI helper files I already have…
            </button>
          </div>
        )}
        <p className="meta">The download comes from Hugging Face. It sees your internet address, nothing from your case.</p>
      </div>
    </div>
  );
}

function Ready({ status }: { status: AssistantStatus }) {
  const { settings } = useApp();
  const tz = settings.default_timezone;
  const turns = useChat();
  const writing = isWriting(turns);
  const [question, setQuestion] = useState("");
  const [chat, setChat] = useState("");
  const [since, setSince] = useState("");
  const [until, setUntil] = useState("");
  const [tag, setTag] = useState("");
  const [people, setPeople] = useState<People>({ handles: [], chats: [] });
  const [tags, setTags] = useState<TagInfo[]>([]);
  const endRef = useRef<HTMLDivElement>(null);
  const model = status.options.find((o) => o.id === status.active_model);

  useEffect(() => {
    api.people().then(setPeople, () => undefined);
    api.tagsList().then(setTags, () => undefined);
  }, []);
  const handles = useMemo(() => new Map<string, Handle>(people.handles.map((h) => [h.key, h])), [people]);
  const chatOptions = useMemo(() => people.chats.map((c) => ({ value: c.guid, label: chatLabel(c, handles) })), [people, handles]);

  const lastStatus = turns[turns.length - 1]?.status;
  useEffect(() => {
    endRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [turns.length, lastStatus]);

  const submit = (text: string, starter: string | null) => {
    const q = text.trim();
    if (!q || writing) return;
    const scope = [
      chat ? chatOptions.find((c) => c.value === chat)?.label : null,
      since ? `from ${since}` : null,
      until ? `until ${until}` : null,
      tag ? `tagged ${tag}` : null,
    ]
      .filter(Boolean)
      .join(" · ");
    void ask(
      {
        question: q,
        chat_guids: chat ? [chat] : [],
        since: since ? localToUtc(since, null, tz) : null,
        until: until ? localEndOfDayUtc(until, tz) : null,
        tag: tag || null,
        starter,
      },
      scope,
    );
    setQuestion("");
  };

  return (
    <div className="page ask-page">
      <PageHead
        title="Ask your records"
        lede="Ask about your messages and documents. Facts should point to the item they came from; open each one to check. Chats are not saved."
      />
      <p className="meta ask-model">
        Using the AI helper on this computer{model ? ` (${model.name})` : ""}. Answers are kept only until the case locks; nothing is saved.
        {status.speed_note ? ` ${status.speed_note}` : ""}
      </p>

      <section aria-labelledby="starters-h" className="stack-sm">
        <h2 id="starters-h">Start with a question</h2>
        <div className="ask-starters">
          {STARTERS.map((s) => (
            <button key={s.id} className="btn ask-starter" onClick={() => submit(s.text, s.id)} disabled={writing}>
              {s.text}
            </button>
          ))}
        </div>
      </section>

      <form
        className="stack-sm ask-form"
        onSubmit={(e) => {
          e.preventDefault();
          submit(question, null);
        }}
      >
        <label htmlFor="ask-q" className="field-label">
          Or ask your own
        </label>
        <textarea
          id="ask-q"
          value={question}
          onChange={(e) => setQuestion(e.target.value)}
          placeholder="For example: What did we agree about the summer schedule?"
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              submit(question, null);
            }
          }}
        />
        <details className="ask-scope">
          <summary>Look only at part of the case{chat || since || until || tag ? " (limited)" : ""}</summary>
          <div className="row ask-scope-row">
            <label htmlFor="ask-chat" className="meta">
              Conversation
            </label>
            <select id="ask-chat" value={chat} onChange={(e) => setChat(e.target.value)}>
              <option value="">All conversations</option>
              {chatOptions.map((o) => (
                <option key={o.value} value={o.value}>
                  {o.label}
                </option>
              ))}
            </select>
            <label htmlFor="ask-since" className="meta">
              From
            </label>
            <input id="ask-since" type="date" value={since} onChange={(e) => setSince(e.target.value)} />
            <label htmlFor="ask-until" className="meta">
              until
            </label>
            <input id="ask-until" type="date" value={until} onChange={(e) => setUntil(e.target.value)} />
            <label htmlFor="ask-tag" className="meta">
              Tag
            </label>
            <select id="ask-tag" value={tag} onChange={(e) => setTag(e.target.value)}>
              <option value="">Tagged or not</option>
              {tags.map((t) => (
                <option key={t.tag} value={t.tag}>
                  {t.tag}
                </option>
              ))}
            </select>
          </div>
        </details>
        <div className="row">
          {writing ? (
            <button type="button" className="btn btn-primary" onClick={stopWriting}>
              Stop
            </button>
          ) : (
            <button type="submit" className="btn btn-primary" disabled={!question.trim()}>
              Ask
            </button>
          )}
          {turns.length > 0 && !writing && (
            <button type="button" className="btn btn-quiet" onClick={clearChat}>
              Clear answers
            </button>
          )}
        </div>
      </form>

      <div className="ask-turns">
        {turns.map((t) => (
          <TurnView key={t.id} turn={t} tz={tz} />
        ))}
        <div ref={endRef} />
      </div>
    </div>
  );
}

function TurnView({ turn, tz }: { turn: Turn; tz: string }) {
  return (
    <article className="ask-turn" aria-labelledby={`turn-${turn.id}`}>
      <h2 id={`turn-${turn.id}`} className="ask-question">
        {turn.question}
      </h2>
      {turn.scope && <p className="meta">Looking only at: {turn.scope}</p>}
      {turn.status === "writing" && (
        <div className="stack-sm">
          <p className="meta" role="status">
            {turn.words > 0 ? `Writing… about ${turn.words} words so far.` : "Reading the items…"} The answer shows once it has been checked
            against your records.
          </p>
        </div>
      )}
      {turn.status === "stopped" && <p className="meta" role="status">Stopped. Nothing from this answer was kept.</p>}
      {turn.status === "failed" && <ErrorBox error={turn.error} title="No answer." />}
      {turn.status === "done" && turn.answer && <AnswerView answer={turn.answer} tz={tz} turnId={turn.id} />}
    </article>
  );
}

/** The checked answer: safety box, sections with source chips, side list of sources, removed sentences, footer. */
export function AnswerView({ answer, tz, turnId }: { answer: AssistantAnswer; tz: string; turnId: number }) {
  const { go } = useApp();
  const [picked, setPicked] = useState<string | null>(null);
  const blocks = useMemo(() => parseAnswer(answer.text), [answer.text]);
  const byLabel = useMemo(() => new Map(answer.sources.map((s) => [s.label, s])), [answer.sources]);
  const sourceId = (label: string) => `src-${turnId}-${label}`;

  const pick = (label: string) => {
    setPicked(label);
    document.getElementById(sourceId(label))?.scrollIntoView?.({ block: "nearest" });
  };

  const inline = (parts: Inline[]): ReactNode =>
    parts.map((p, i) => {
      if (p.t === "bold") return <strong key={i}>{p.text}</strong>;
      if (p.t === "text") return <Fragment key={i}>{p.text}</Fragment>;
      const s = byLabel.get(p.label);
      if (!s) return <Fragment key={i}>[{p.label}]</Fragment>;
      return (
        <button
          key={i}
          type="button"
          className="src-chip"
          aria-pressed={picked === p.label}
          aria-label={`Source ${p.label}: ${sourceWho(s)}${s.when_utc ? `, ${formatDateTime(s.when_utc, tz)}` : ""}`}
          aria-controls={sourceId(p.label)}
          onClick={() => pick(p.label)}
        >
          {p.label}
        </button>
      );
    });

  return (
    <div className="answer">
      <div className="answer-main stack-sm">
        {answer.safety && <SafetyBox />}
        {renderBlocks(blocks, inline)}
        {answer.removed.length > 0 && (
          // Only the count: a removed line may hold a made-up quote, so it is never shown.
          <p className="meta answer-removed">
            {answer.removed.length === 1
              ? "1 line was left out because it could not be checked against your records."
              : `${answer.removed.length} lines were left out because they could not be checked against your records.`}
          </p>
        )}
        <p className="meta">
          Based on {plural(answer.items_considered, "item")}
          {answer.elapsed_ms > 0 ? ` · took ${Math.max(1, Math.round(answer.elapsed_ms / 1000))} s` : ""}.
        </p>
        <p className="answer-footer">{ANSWER_FOOTER}</p>
      </div>
      <aside className="answer-sources" aria-label="Sources">
        <h3>Sources</h3>
        {answer.sources.length === 0 ? (
          <p className="meta">No sources.</p>
        ) : (
          <ol className="src-list">
            {answer.sources.map((s: AnswerSource) => (
              <SourceItem
                key={s.label}
                s={s}
                tz={tz}
                id={sourceId(s.label)}
                picked={picked === s.label}
                onOpen={() => {
                  if (s.kind === "recording" && s.recording_id) openRecording(go, "ask", s.recording_id, s.offset_ms ?? 0, null, true);
                  else go("timeline", s.item_id);
                }}
              />
            ))}
          </ol>
        )}
      </aside>
    </div>
  );
}

/** Who said a source's words; a recording voice she has not confirmed says so (RECORDINGS.md 5.1). */
export function sourceWho(s: AnswerSource): string {
  if (s.kind !== "recording" || s.speaker_confirmed !== false || /not confirmed/.test(s.who)) return s.who;
  return `${s.who} (not confirmed)`;
}

/** One source beside an answer. A recording says so and plays from its second. */
export function SourceItem(props: { s: AnswerSource; tz: string; id: string; picked: boolean; onOpen: () => void }) {
  const { s, tz } = props;
  const rec = s.kind === "recording";
  const at = formatOffset(s.offset_ms ?? 0);
  return (
    <li id={props.id} className={props.picked ? "src-item is-picked" : "src-item"}>
      <div className="src-head">
        <span className="pill">{s.label}</span>
        <span className="src-who">{sourceWho(s)}</span>
      </div>
      {rec && <div className="src-kind">Recorded conversation, {at}</div>}
      {s.when_utc && (
        <div className="meta">
          {formatDateTime(s.when_utc, tz)}
          {rec && s.time_unchecked && <span className="src-time-unchecked"> · time not checked</span>}
        </div>
      )}
      <blockquote className="src-excerpt">{s.excerpt}</blockquote>
      {rec && <p className="meta src-machine">From a machine transcript of a recording.</p>}
      <button type="button" className="btn btn-link btn-sm" onClick={props.onOpen}>
        {rec ? `Play from ${at}` : "Open in timeline"}
        <span className="sr-only">: {s.label}</span>
      </button>
    </li>
  );
}

function renderBlocks(blocks: Block[], inline: (p: Inline[]) => ReactNode): ReactNode[] {
  const out: ReactNode[] = [];
  let bullets: ReactNode[] = [];
  const flush = () => {
    if (bullets.length) out.push(<ul key={`ul-${out.length}`} className="answer-list">{bullets}</ul>);
    bullets = [];
  };
  blocks.forEach((b, i) => {
    if (b.t === "bullet") {
      bullets.push(<li key={i}>{inline(b.parts)}</li>);
      return;
    }
    flush();
    if (b.t === "heading") out.push(<h3 key={i}>{b.text}</h3>);
    else out.push(<p key={i}>{inline(b.parts)}</p>);
  });
  flush();
  return out;
}

/** The safety block, calm and clear. */
export function SafetyBox() {
  return (
    <section className="safety-box" aria-label="If you need help now" role="note">
      <h3>If you need help now</h3>
      <ul>
        {SAFETY_LINES.map((l) => (
          <li key={l}>{l}</li>
        ))}
      </ul>
    </section>
  );
}

/**
 * What the AI helper does and doesn't do, and the one time it goes online. Shown before Ask is
 * set up and on the overnight before card ("About the AI helper").
 */
export function AssistantNotice({ level = 2 }: { level?: 2 | 3 }) {
  const H = level === 2 ? "h2" : "h3";
  return (
    <>
      <section aria-labelledby="ask-does" className="stack-sm">
        <H id="ask-does">What it does</H>
        <ul className="ask-list">
          <li>Answers questions like “Make a timeline of missed or late exchanges” from your own records.</li>
          <li>Points facts to the message or document they came from, so you can check them.</li>
          <li>Runs on this computer. Your messages, documents, questions and answers stay here.</li>
        </ul>
      </section>
      <section aria-labelledby="ask-cant" className="stack-sm">
        <H id="ask-cant">What it can't do</H>
        <ul className="ask-list">
          <li>It is not a lawyer and does not give legal advice.</li>
          <li>
            It can miss things or get things wrong. The app checks that every source it cites is real and that every quote matches that item
            word for word. It cannot check summaries, so open the sources before you rely on anything.
          </li>
        </ul>
      </section>
      <section aria-labelledby="ask-online" className="stack-sm">
        <H id="ask-online">Going online once</H>
        <p>
          To set it up, the app downloads the AI helper files (5 to 7 GB) from Hugging Face, a site that hosts them. Nothing from your case is
          sent. The download site sees your computer's internet address and that the files were fetched. If you'd rather stay offline, you
          can use AI helper files you already have.
        </p>
      </section>
      <section aria-labelledby="ask-court" className="soft-note stack-sm">
        <H id="ask-court" style={{ fontSize: 15 }}>
          Before you start
        </H>
        <p>
          Chats are not saved: they disappear when the case locks. But anything you write down or save from an answer could be asked for in
          court. If you have a lawyer, talk to them before you use this.
        </p>
      </section>
    </>
  );
}
