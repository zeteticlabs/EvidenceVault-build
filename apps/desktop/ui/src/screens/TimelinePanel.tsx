import { useEffect, useRef, useState } from "react";
import { api } from "../api.ts";
import type { ApiError, Attachment, Chat, Document, Handle, Message, MessageContext, Note, TimelineItem, TranscriptView } from "../ipc-types.ts";
import {
  dayKey,
  formatBytes,
  formatDate,
  formatDateTime,
  formatDayHeader,
  formatPhone,
  formatTime,
  formatUtc,
  localToUtc,
  plural,
  utcToLocalDate,
} from "../lib/format.ts";
import { CloseIcon } from "../components/icons.tsx";
import {
  EXHIBIT_TAG,
  isAudioAttachment,
  TAG_PRESETS,
  chatLabel,
  dateSourceLabel,
  documentKindLabel,
  handleName,
  serviceLabel,
  tapbackLabel,
  textMethodLabel,
} from "../lib/words.ts";
import { ErrorBox } from "../components/ui.tsx";
import { PATTERN_TAGS } from "../lib/patterns.ts";
import { useApp } from "../context.ts";
import type { RecordingSummary } from "../ipc-types.ts";
import { formatLength, originWords, recordingStateWords } from "../lib/recordings.ts";
import { RecordingTime } from "../components/RecordingTime.tsx";
import { openRecording } from "../state/recordingNav.ts";
import { timelineItemId } from "../state/timeline.ts";

/** A recording in the side panel: its time (editable), length, and the way to its page. */
function RecordingDetails(props: {
  r: RecordingSummary;
  tz: string;
  searchText: string | null;
  transcriptHit: boolean;
  onChanged: (r: RecordingSummary) => void;
}) {
  const { go } = useApp();
  const { r } = props;
  return (
    <section className="panel-section" aria-label="Recording">
      <p className="doc-title">{r.title}</p>
      <RecordingTime rec={r} tz={props.tz} onChanged={props.onChanged} />
      <p className="meta">
        {formatLength(r.duration_ms)} · {originWords(r)} · {recordingStateWords(r.state)}
      </p>
      {props.transcriptHit && <p className="rec-hit">Matched in a machine transcript</p>}
      <div>
        <button type="button" className="btn btn-primary" onClick={() => openRecording(go, "timeline", r.id, null, props.searchText)}>
          Open the recording
        </button>
      </div>
    </section>
  );
}

/** The side panel for one timeline item: details, context, tags, notes, "Add to exhibit". */
export function TimelinePanel(props: {
  item: TimelineItem;
  tz: string;
  handles: Map<string, Handle>;
  chats: Map<string, Chat>;
  contextSize: number;
  /** Above 0 when T was just pressed: focus the tags once, then call `onTagsFocused`. */
  focusTags: number;
  onTagsFocused: () => void;
  onClose: () => void;
  onItemChanged: (item: TimelineItem) => void;
  onTagsChanged: () => void;
  /** The timeline's search words (a recording opens at the first turn that has them). */
  searchText?: string | null;
  /** The search matched this recording's machine transcript. */
  transcriptHit?: boolean;
}) {
  const id = timelineItemId(props.item);
  const [tags, setTags] = useState<string[]>([]);
  const [notes, setNotes] = useState<Note[]>([]);
  const [error, setError] = useState<ApiError | null>(null);
  const tagsRef = useRef<HTMLDivElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);

  useEffect(() => {
    let alive = true;
    setError(null);
    Promise.all([api.tagsFor(id), api.notesFor(id)]).then(
      ([t, n]) => {
        if (!alive) return;
        setTags(t);
        setNotes(n);
      },
      (e: ApiError) => alive && setError(e),
    );
    return () => {
      alive = false;
    };
  }, [id]);

  useEffect(() => {
    if (props.focusTags <= 0) return;
    tagsRef.current?.querySelector<HTMLElement>("button, input")?.focus();
    props.onTagsFocused();
  }, [props.focusTags]);

  const toggleTag = async (tag: string) => {
    try {
      if (tags.includes(tag)) {
        await api.tagRemove(id, tag);
        setTags((t) => t.filter((x) => x !== tag));
      } else {
        await api.tagAdd(id, tag);
        setTags((t) => [...t, tag].sort());
      }
      props.onTagsChanged();
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const onKey = (e: React.KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      props.onClose();
    }
  };

  const inExhibit = tags.includes(EXHIBIT_TAG);
  const title = "Message" in props.item ? "Message" : "Recording" in props.item ? "Recording" : "Document";

  return (
    <aside className="panel" aria-label={`${title} details`} onKeyDown={onKey}>
      <div className="panel-head">
        <h2 ref={headingRef} style={{ fontSize: 16 }}>
          {title}
        </h2>
        <span className="spacer" />
        <button className="btn icon-btn" aria-label="Close details" title="Close (Esc)" onClick={props.onClose}>
          <CloseIcon />
        </button>
      </div>
      <div className="panel-body">
        <ErrorBox error={error} />
        {"Message" in props.item ? (
          <MessageDetails m={props.item.Message} {...props} />
        ) : "Recording" in props.item ? (
          <RecordingDetails
            r={props.item.Recording}
            tz={props.tz}
            searchText={props.searchText ?? null}
            transcriptHit={props.transcriptHit ?? false}
            onChanged={(r) => props.onItemChanged({ Recording: r })}
          />
        ) : (
          <DocumentDetails d={props.item.Document} tz={props.tz} onChanged={(d) => props.onItemChanged({ Document: d })} />
        )}

        <section className="panel-section" aria-labelledby="exhibit-h">
          <h3 id="exhibit-h">Exhibit</h3>
          <p className="meta">
            {inExhibit
              ? "Tagged “For my exhibit”. Its surrounding messages are added for context when you make the exhibit."
              : "Tag this “For my exhibit” to include it when you make an exhibit."}
          </p>
          <div>
            <button className={`btn ${inExhibit ? "" : "btn-primary"}`} onClick={() => void toggleTag(EXHIBIT_TAG)} aria-pressed={inExhibit}>
              {inExhibit ? "Remove from exhibit" : "Add to exhibit"}
            </button>
          </div>
        </section>

        <section className="panel-section" aria-labelledby="tags-h">
          <h3 id="tags-h">Tags</h3>
          <div className="tag-grid" ref={tagsRef} role="group" aria-labelledby="tags-h">
            {[...TAG_PRESETS, ...PATTERN_TAGS, ...tags.filter((t) => !(TAG_PRESETS as readonly string[]).includes(t) && !PATTERN_TAGS.includes(t) && t !== EXHIBIT_TAG)].map((t) => (
              <button key={t} className="tag-btn" aria-pressed={tags.includes(t)} onClick={() => void toggleTag(t)}>
                {t}
              </button>
            ))}
          </div>
          <CustomTag onAdd={(t) => void toggleTag(t)} existing={tags} />
        </section>

        <section className="panel-section" aria-labelledby="notes-h">
          <h3 id="notes-h">Private notes</h3>
          <p className="meta">Only for you. Notes are left out of exhibits, unless you choose to include them in a list of events.</p>
          {notes.length > 0 && (
            <ul className="ctx-list">
              {notes.map((n) => (
                <li key={n.id}>
                  <div className="panel-quote" style={{ fontSize: 14 }}>
                    {n.body}
                  </div>
                  <div className="meta">{formatDateTime(n.created_at_utc, props.tz)}</div>
                </li>
              ))}
            </ul>
          )}
          <NoteForm
            onSave={async (body) => {
              try {
                const n = await api.noteAdd(id, body);
                setNotes((x) => [...x, n]);
                return true;
              } catch (e) {
                setError(e as ApiError);
                return false;
              }
            }}
          />
        </section>
      </div>
    </aside>
  );
}

function CustomTag(props: { onAdd: (t: string) => void; existing: string[] }) {
  const [v, setV] = useState("");
  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const t = v.trim();
    if (!t || props.existing.includes(t)) return;
    props.onAdd(t);
    setV("");
  };
  return (
    <form className="row" style={{ flexWrap: "nowrap" }} onSubmit={submit}>
      <label htmlFor="custom-tag" className="sr-only">
        New tag
      </label>
      <input id="custom-tag" type="text" placeholder="Your own tag" value={v} onChange={(e) => setV(e.target.value)} maxLength={200} />
      <button className="btn btn-sm" type="submit" disabled={!v.trim()}>
        Add tag
      </button>
    </form>
  );
}

function NoteForm(props: { onSave: (body: string) => Promise<boolean> }) {
  const [v, setV] = useState("");
  const [busy, setBusy] = useState(false);
  return (
    <form
      className="stack-sm"
      onSubmit={(e) => {
        e.preventDefault();
        if (!v.trim()) return;
        setBusy(true);
        void props.onSave(v).then((ok) => {
          setBusy(false);
          if (ok) setV("");
        });
      }}
    >
      <label htmlFor="note-body" className="sr-only">
        New private note
      </label>
      <textarea id="note-body" placeholder="What happened, who was there, why it matters" value={v} onChange={(e) => setV(e.target.value)} />
      <div>
        <button className="btn btn-sm" type="submit" disabled={!v.trim() || busy}>
          Save note
        </button>
      </div>
    </form>
  );
}

function MessageDetails(props: { m: Message; tz: string; handles: Map<string, Handle>; chats: Map<string, Chat>; contextSize: number }) {
  const { m, tz, handles } = props;
  const [mode, setMode] = useState<"around" | "day">("around");
  const [ctx, setCtx] = useState<MessageContext | null>(null);
  const [ctxError, setCtxError] = useState<ApiError | null>(null);
  const h = m.sender ? handles.get(m.sender) : undefined;
  const chat = m.chat_guid ? props.chats.get(m.chat_guid) : undefined;
  const n = props.contextSize;

  useEffect(() => {
    let alive = true;
    setCtx(null);
    setCtxError(null);
    api.messageContext(m.guid, mode === "around" ? { Around: { n } } : { Day: { tz } }).then(
      (c) => alive && setCtx(c),
      (e: ApiError) => alive && setCtxError(e),
    );
    return () => {
      alive = false;
    };
  }, [m.guid, mode, n, tz]);

  const attachments: Attachment[] = ctx?.attachments.filter((a) => a.message_guid === m.guid) ?? [];

  return (
    <>
      <section className="panel-section" aria-label="Message">
        <div>
          <strong>{m.is_from_me ? "You (device owner)" : handleName(h, m.sender ?? "Unknown sender")}</strong>
          {!m.is_from_me && <div className="meta">{formatPhone(h?.raw ?? m.sender ?? "")}</div>}
        </div>
        {m.unsent ? (
          <p className="panel-quote" style={{ fontStyle: "italic" }}>
            Unsent by the sender{m.unsent_utc ? ` at ${formatDateTime(m.unsent_utc, tz)}` : ""}. The original text is not kept on the phone.
          </p>
        ) : (
          <p className="panel-quote">{m.text ?? "(no text)"}</p>
        )}
        <dl className="facts">
          <dt>Sent</dt>
          <dd>
            {formatDateTime(m.sent_utc, tz)}
            <div className="meta">{formatUtc(m.sent_utc)}</div>
          </dd>
          {m.delivered_utc && (
            <>
              <dt>Delivered</dt>
              <dd>{formatDateTime(m.delivered_utc, tz)}</dd>
            </>
          )}
          {m.read_utc && (
            <>
              <dt>Read</dt>
              <dd>{formatDateTime(m.read_utc, tz)}</dd>
            </>
          )}
          <dt>Sent as</dt>
          <dd>{serviceLabel(m.service)}</dd>
          {chat && (
            <>
              <dt>Conversation</dt>
              <dd>{chatLabel(chat, handles)}</dd>
            </>
          )}
          {m.recently_deleted && (
            <>
              <dt>Deleted</dt>
              <dd>
                Deleted by the device owner{m.deleted_utc ? ` on ${formatDate(m.deleted_utc, tz)}` : ""}; recovered from Recently Deleted.
              </dd>
            </>
          )}
          <dt>Record</dt>
          <dd>
            <span className="meta">Row {m.source_rowid}</span>
            <span className="mono record-id" title={m.guid}>
              {m.guid}
            </span>
          </dd>
        </dl>
        {m.edit_history.length > 0 && (
          <div className="stack-sm">
            <strong>Edited{m.edited_utc ? ` ${formatDateTime(m.edited_utc, tz)}` : ""}. Earlier versions:</strong>
            <ul className="ctx-list">
              {m.edit_history.map((v, i) => (
                <li key={i}>
                  “{v.text ?? "(no text)"}” <span className="meta">{v.at_utc ? formatDateTime(v.at_utc, tz) : ""}</span>
                </li>
              ))}
            </ul>
          </div>
        )}
        {m.tapbacks.length > 0 && (
          <ul className="ctx-list" aria-label="Reactions">
            {m.tapbacks.map((tb, i) => (
              <li key={i}>
                {tb.from ? handleName(handles.get(tb.from), tb.from) : "You"} {tapbackLabel(tb.kind).toLowerCase()} this
                {tb.removed ? " (taken back)" : ""} · <span className="meta">{formatTime(tb.at_utc, tz)}</span>
              </li>
            ))}
          </ul>
        )}
        {attachments.length > 0 && (
          <ul className="ctx-list" aria-label="Attachments">
            {attachments.map((a) => (
              <li key={a.guid}>
                <strong>{a.transfer_name ?? "Attachment"}</strong>
                {a.size_bytes ? <span className="meta"> · {formatBytes(a.size_bytes)}</span> : null}
                {isAudioAttachment(a) && !a.missing && a.sha256 && <VoiceTranscript sha256={a.sha256} />}
                <div className={a.missing ? "text-caution" : "meta mono"}>
                  {a.missing ? "Listed in the message but not found in the backup." : `Fingerprint ${a.sha256 ?? "not recorded"}`}
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className="panel-section" aria-labelledby="ctx-h">
        <div className="row">
          <h3 id="ctx-h">Context</h3>
          <span className="spacer" />
          <div className="segmented" role="group" aria-label="How much context">
            <button aria-pressed={mode === "around"} onClick={() => setMode("around")}>
              ±{n} messages
            </button>
            <button aria-pressed={mode === "day"} onClick={() => setMode("day")}>
              Whole day
            </button>
          </div>
        </div>
        <ErrorBox error={ctxError} />
        {!ctx && !ctxError && <p className="meta">Loading…</p>}
        {ctx && (
          <ul className="ctx-list" aria-label="Messages around this one">
            {ctx.messages.flatMap((c, i) => {
              const day = dayKey(c.sent_utc, tz);
              const prev = ctx.messages[i - 1];
              const divider =
                !prev || dayKey(prev.sent_utc, tz) !== day ? (
                  <li key={`day-${day}`} className="ctx-day">
                    {formatDayHeader(c.sent_utc, tz)}
                  </li>
                ) : null;
              const row = (
                <li key={c.guid} data-anchor={c.guid === m.guid}>
                  <span className="ctx-who">{c.is_from_me ? "You" : handleName(c.sender ? handles.get(c.sender) : undefined, c.sender ?? "?")}</span>
                  <span className="meta">{formatTime(c.sent_utc, tz)}</span>
                  <div>{c.unsent ? <em>Unsent</em> : (c.text ?? "(no text)")}</div>
                </li>
              );
              return divider ? [divider, row] : [row];
            })}
          </ul>
        )}
      </section>
    </>
  );
}

function DocumentDetails(props: { d: Document; tz: string; onChanged: (d: Document) => void }) {
  const { tz } = props;
  const [full, setFull] = useState<Document | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [date, setDate] = useState("");
  const [editing, setEditing] = useState(false);
  const d = full ?? props.d;

  useEffect(() => {
    let alive = true;
    setFull(null);
    api.documentGet(props.d.id).then(
      (x) => alive && setFull(x),
      (e: ApiError) => alive && setError(e),
    );
    return () => {
      alive = false;
    };
  }, [props.d.id]);

  useEffect(() => {
    setDate(d.document_date_utc ? utcToLocalDate(d.document_date_utc, tz) : "");
  }, [d.document_date_utc, tz]);

  const save = async () => {
    const utc = localToUtc(date, "12:00", tz);
    if (!utc) return;
    try {
      const updated = await api.documentSetDate(d.id, utc);
      setFull(updated);
      props.onChanged({ ...updated, text: props.d.text });
      setEditing(false);
    } catch (e) {
      setError(e as ApiError);
    }
  };

  return (
    <section className="panel-section" aria-label="Document">
      <strong style={{ fontSize: 16, overflowWrap: "anywhere" }}>{d.title}</strong>
      <ErrorBox error={error} />
      <dl className="facts">
        <dt>Kind</dt>
        <dd>{documentKindLabel(d.kind)}</dd>
        <dt>Date</dt>
        <dd>
          {d.document_date_utc ? formatDate(d.document_date_utc, tz) : "No date found"}
          <div className="meta">{dateSourceLabel(d.date_source)}</div>
          {!editing && (
            <button className="btn btn-quiet btn-sm" style={{ paddingLeft: 0 }} onClick={() => setEditing(true)}>
              {d.document_date_utc ? "Change date" : "Set a date"}
            </button>
          )}
          {editing && (
            <div className="row" style={{ marginTop: 6 }}>
              <label htmlFor="doc-date" className="sr-only">
                Document date
              </label>
              <input id="doc-date" type="date" value={date} onChange={(e) => setDate(e.target.value)} style={{ width: "auto" }} />
              <button className="btn btn-sm" onClick={() => void save()} disabled={!date}>
                Save
              </button>
              <button className="btn btn-quiet btn-sm" onClick={() => setEditing(false)}>
                Cancel
              </button>
            </div>
          )}
        </dd>
        <dt>File</dt>
        <dd>
          {d.original_name}
          <div className="meta">{formatBytes(d.size_bytes)}{d.page_count ? ` · ${plural(d.page_count, "page")}` : ""}</div>
        </dd>
        <dt>Text</dt>
        <dd>{textMethodLabel(d.text_method)}</dd>
        {d.email && (
          <>
            <dt>From</dt>
            <dd>{d.email.from ?? "Unknown"}</dd>
            <dt>To</dt>
            <dd>{d.email.to.join(", ") || "Unknown"}</dd>
          </>
        )}
        <dt>Fingerprint</dt>
        <dd className="mono">{d.sha256}</dd>
      </dl>
      {d.detected_dates.length > 0 && (
        <div className="stack-sm">
          <strong>Dates found in the text</strong>
          <ul className="ctx-list">
            {d.detected_dates.slice(0, 8).map((x, i) => (
              <li key={i}>
                {x.date} <span className="meta">“{x.snippet}”</span>
              </li>
            ))}
          </ul>
        </div>
      )}
      {d.notes.length > 0 && (
        <ul className="ctx-list" aria-label="Notes from reading the file">
          {d.notes.map((n) => (
            <li key={n} className="text-caution">
              {n}
            </li>
          ))}
        </ul>
      )}
      {d.text && (
        <details>
          <summary>Show the text</summary>
          <p className="panel-quote" style={{ fontSize: 13.5, marginTop: 8 }}>
            {d.text}
          </p>
        </details>
      )}
    </section>
  );
}

/** Words above every transcript (the same line the exhibit PDF prints). */
export const TRANSCRIPT_CHECK = "Machine-made transcript: check it against the audio.";

/** What a voice note says, under the recording, with the machine-transcript notice. */
export function VoiceTranscript({ sha256 }: { sha256: string }) {
  const [t, setT] = useState<TranscriptView | null | undefined>(undefined);
  useEffect(() => {
    let alive = true;
    setT(undefined);
    api.transcriptGet(sha256).then(
      (v) => alive && setT(v),
      () => alive && setT(null),
    );
    return () => {
      alive = false;
    };
  }, [sha256]);
  if (t === undefined) return <p className="meta">Looking for a transcript…</p>;
  if (t === null) {
    return (
      <p className="meta">
        Not turned into text yet. Turn on “Listen to voice notes and recordings” in Settings, or the overnight review will listen to it.
      </p>
    );
  }
  return (
    <div className="transcript">
      <p className="transcript-check">{TRANSCRIPT_CHECK}</p>
      <blockquote className="panel-quote transcript-text">{t.text}</blockquote>
      <p className="meta transcript-notice">{t.notice}</p>
    </div>
  );
}
