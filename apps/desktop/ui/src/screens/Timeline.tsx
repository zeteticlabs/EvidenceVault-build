import { memo, useCallback, useEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, Chat, Handle, Message, Document, People, RecordingSummary, TagInfo, TimelineItem } from "../ipc-types.ts";
import { MicIcon } from "../components/RecordingPlayer.tsx";
import { formatLength, originWords, recordingStateWords, timeSourceLine } from "../lib/recordings.ts";
import { formatCount, formatDate, formatDateTime, formatPhone, formatTime, localEndOfDayUtc, localToUtc } from "../lib/format.ts";
import { DocIcon } from "../components/icons.tsx";
import { EXHIBIT_TAG, EXHIBIT_TAG_NAME, chatLabel, dateSourceLabel, documentKindLabel, handleName, isOcr, serviceLabel } from "../lib/words.ts";
import {
  buildRows,
  emptyFilters,
  hasFilters,
  initialTimeline,
  queryFromFilters,
  rowOfItem,
  timelineItemId,
  timelineReducer,
  type TimelineFilters,
  type TimelineRow,
} from "../state/timeline.ts";
import { ErrorBox } from "../components/ui.tsx";
import { reviewPlace, setCameFromReview } from "../state/reviewPlace.ts";
import { TimelinePanel } from "./TimelinePanel.tsx";

const PAGE = 400;

/** Screen 6: one chronological column of messages and documents, with filters and a side panel. */
export function TimelineScreen() {
  const { settings, model, go } = useApp();
  const tz = settings.default_timezone;
  const [t, dispatch] = useReducer(timelineReducer, initialTimeline);
  const [people, setPeople] = useState<People | null>(null);
  const [tags, setTags] = useState<TagInfo[]>([]);
  const [draft, setDraft] = useState<TimelineFilters>(emptyFilters);
  const [panelOpen, setPanelOpen] = useState(false);
  const [focusTags, setFocusTags] = useState(0);
  const [pendingFocus, setPendingFocus] = useState<string | null>(model.focusItem);
  // Opened from the morning review: one link straight back to her place there.
  const [fromReview] = useState(() => reviewPlace().cameFromReview);
  useEffect(() => () => setCameFromReview(false), []);
  const scrollRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const loadingRef = useRef(false);

  const handles = useMemo(() => new Map((people?.handles ?? []).map((h) => [h.key, h])), [people]);
  const chats = useMemo(() => new Map((people?.chats ?? []).map((c) => [c.guid, c])), [people]);

  // Ids marked "Add to exhibit", so their rows can say so. Read with the same timeline query
  // the exhibit screen uses, a page at a time.
  const [marked, setMarked] = useState<ReadonlySet<string>>(new Set());
  const refreshMarked = useCallback(() => {
    void (async () => {
      const ids = new Set<string>();
      let cursor: string | null = null;
      for (let pageNo = 0; pageNo < 50; pageNo += 1) {
        const page = await api.timeline({
          text: null,
          chat_guids: [],
          handle_keys: [],
          kinds: [],
          since: null,
          until: null,
          tag: EXHIBIT_TAG,
          cursor,
          direction: "Forward",
          limit: 1000,
        });
        page.items.forEach((it) => ids.add(timelineItemId(it)));
        cursor = page.next_cursor;
        if (!cursor) break;
      }
      setMarked(ids);
    })().catch(() => undefined);
  }, []);

  useEffect(() => {
    api.people().then(setPeople, () => setPeople({ handles: [], chats: [] }));
    api.tagsList().then(setTags, () => setTags([]));
    refreshMarked();
  }, [refreshMarked]);

  const toUtc = useCallback((d: string, end: boolean) => (end ? localEndOfDayUtc(d, tz) : localToUtc(d, null, tz)), [tz]);

  const load = useCallback(
    async (filters: TimelineFilters, cursor: string | null, append: boolean, generation: number) => {
      loadingRef.current = true;
      try {
        const page = await api.timeline(queryFromFilters(filters, toUtc, cursor, PAGE));
        dispatch({ type: "page", generation, page, append });
      } catch (e) {
        dispatch({ type: "failed", generation, message: (e as ApiError).message });
      } finally {
        loadingRef.current = false;
      }
    },
    [toUtc],
  );

  // Apply filters (search text debounced, others at once).
  useEffect(() => {
    const delay = draft.text !== t.filters.text ? 250 : 0;
    if (JSON.stringify(draft) === JSON.stringify(t.filters) && t.generation > 0) return;
    const h = setTimeout(() => dispatch({ type: "filters", filters: draft }), delay);
    return () => clearTimeout(h);
  }, [draft, t.filters, t.generation]);

  useEffect(() => {
    if (t.generation === 0) return;
    void load(t.filters, null, false, t.generation);
  }, [t.generation, t.filters, load]);

  const rows = useMemo(() => buildRows(t.items, tz), [t.items, tz]);

  const virt = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => {
      const r = rows[i];
      if (!r || r.kind === "day") return 52;
      return "Document" in r.item ? 104 : 78;
    },
    overscan: 10,
    getItemKey: (i) => rows[i]?.key ?? i,
  });

  const vItems = virt.getVirtualItems();
  const lastVisible = vItems[vItems.length - 1]?.index ?? 0;

  // Load the next page when the reader nears the end of what is loaded.
  useEffect(() => {
    if (t.next && !t.loading && !loadingRef.current && lastVisible > rows.length - 40) {
      dispatch({ type: "loading", generation: t.generation });
      void load(t.filters, t.next, true, t.generation);
    }
  }, [lastVisible, rows.length, t.next, t.loading, t.filters, t.generation, load]);

  // Select an item asked for by another screen, loading more pages until it appears.
  useEffect(() => {
    if (!pendingFocus || t.loading) return;
    const i = t.items.findIndex((it) => timelineItemId(it) === pendingFocus);
    if (i >= 0) {
      dispatch({ type: "select", index: i });
      setPanelOpen(true);
      setPendingFocus(null);
    } else if (t.next && !loadingRef.current) {
      dispatch({ type: "loading", generation: t.generation });
      void load(t.filters, t.next, true, t.generation);
    } else if (!t.next && t.generation > 0) setPendingFocus(null);
  }, [pendingFocus, t.items, t.next, t.loading, t.filters, t.generation, load]);

  // Keep the selection in view.
  useEffect(() => {
    if (t.selected === null) return;
    const r = rowOfItem(rows, t.selected);
    if (r >= 0) virt.scrollToIndex(r, { align: "auto" });
  }, [t.selected]);

  // "/" focuses search from anywhere on this screen.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      const typing = tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
      if (e.key === "/" && !typing && !e.metaKey && !e.ctrlKey) {
        e.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const onListKey = (e: React.KeyboardEvent) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    switch (e.key) {
      case "ArrowDown":
      case "j":
        e.preventDefault();
        dispatch({ type: "move", delta: 1 });
        setPanelOpen(true);
        break;
      case "ArrowUp":
      case "k":
        e.preventDefault();
        dispatch({ type: "move", delta: -1 });
        setPanelOpen(true);
        break;
      case "PageDown":
        e.preventDefault();
        dispatch({ type: "move", delta: 10 });
        break;
      case "PageUp":
        e.preventDefault();
        dispatch({ type: "move", delta: -10 });
        break;
      case "Home":
        e.preventDefault();
        dispatch({ type: "select", index: 0 });
        break;
      case "End":
        e.preventDefault();
        dispatch({ type: "select", index: t.items.length - 1 });
        break;
      case "Enter":
        if (t.selected !== null) setPanelOpen(true);
        break;
      case "t":
      case "T":
        if (t.selected !== null) {
          e.preventDefault();
          setPanelOpen(true);
          setFocusTags((n) => n + 1);
        }
        break;
      case "Escape":
        setPanelOpen(false);
        setFocusTags(0);
        break;
    }
  };

  const selectedItem = t.selected !== null ? (t.items[t.selected] ?? null) : null;
  const activeId = selectedItem ? `tl-${timelineItemId(selectedItem)}` : undefined;
  const words = useMemo(() => t.filters.text.trim().split(/\s+/).filter((w) => w.length > 1), [t.filters.text]);

  const whoOptions = useMemo(() => {
    const cs = (people?.chats ?? []).map((c) => ({ value: c.guid, label: `Conversation: ${chatLabel(c, handles)}` }));
    const ps = (people?.handles ?? []).map((h) => ({ value: `person:${h.key}`, label: `Person: ${handleName(h, h.key)}${h.display_name ? ` (${formatPhone(h.raw)})` : ""}` }));
    return [...cs, ...ps];
  }, [people, handles]);

  const empty = !t.loading && t.items.length === 0 && t.generation > 0 && !t.error;

  return (
    <div className={`tl${panelOpen && selectedItem ? " has-panel" : ""}`}>
      <div className="tl-main">
        {fromReview && (
          <div className="tl-back">
            <button className="btn btn-link" onClick={() => go("review")}>
              ← Back to your review
            </button>
          </div>
        )}
        <div className="filterbar" role="search" aria-label="Filter the timeline">
          <div className="filterbar-row">
            <h1 className="sr-only" tabIndex={-1} data-autofocus-heading>
              Timeline
            </h1>
            <div className="search">
              <label htmlFor="tl-search" className="sr-only">
                Search messages and documents
              </label>
              <input
                id="tl-search"
                ref={searchRef}
                type="search"
                placeholder="Search words, names, numbers"
                value={draft.text}
                onChange={(e) => setDraft({ ...draft, text: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === "ArrowDown" || e.key === "Enter") {
                    e.preventDefault();
                    scrollRef.current?.focus();
                    if (t.selected === null && t.items.length) dispatch({ type: "select", index: 0 });
                  }
                }}
                aria-keyshortcuts="/"
              />
            </div>
            <label htmlFor="tl-who" className="sr-only">
              Person or conversation
            </label>
            <select id="tl-who" value={draft.who} onChange={(e) => setDraft({ ...draft, who: e.target.value })}>
              <option value="">Everyone</option>
              {whoOptions.map((o) => (
                <option key={o.value} value={o.value}>
                  {o.label}
                </option>
              ))}
            </select>
            <label htmlFor="tl-kind" className="sr-only">
              Kind
            </label>
            <select id="tl-kind" value={draft.kind} onChange={(e) => setDraft({ ...draft, kind: e.target.value as TimelineFilters["kind"] })}>
              <option value="">Everything</option>
              <option value="Message">Messages only</option>
              <option value="Document">Documents only</option>
              <option value="Recording">Recordings only</option>
            </select>
          </div>
          <div className="filterbar-row">
            <label htmlFor="tl-since" className="meta">
              From
            </label>
            <input id="tl-since" type="date" value={draft.since} onChange={(e) => setDraft({ ...draft, since: e.target.value })} />
            <label htmlFor="tl-until" className="meta">
              until
            </label>
            <input id="tl-until" type="date" value={draft.until} onChange={(e) => setDraft({ ...draft, until: e.target.value })} />
            <label htmlFor="tl-tag" className="sr-only">
              Tag
            </label>
            <select id="tl-tag" value={draft.tag} onChange={(e) => setDraft({ ...draft, tag: e.target.value })}>
              <option value="">Tagged or not</option>
              {tags.map((tg) => (
                <option key={tg.tag} value={tg.tag}>
                  {tg.tag} ({tg.count})
                </option>
              ))}
            </select>
            {hasFilters(draft) && (
              <button className="btn btn-quiet btn-sm" onClick={() => setDraft(emptyFilters)}>
                Clear filters
              </button>
            )}
          </div>
        </div>

        <ErrorBox error={t.error} />

        {empty ? (
          <div className="tl-empty">
            {hasFilters(t.filters) ? (
              <>
                <p>Nothing matches these filters.</p>
                <button className="btn" onClick={() => setDraft(emptyFilters)}>
                  Clear filters
                </button>
              </>
            ) : (
              <>
                <p>Your timeline is empty. Messages, recordings and documents you bring in appear here in date order.</p>
                <button className="btn btn-primary" onClick={() => go("import")}>
                  Bring in messages and recordings
                </button>
              </>
            )}
          </div>
        ) : (
          <div
            ref={scrollRef}
            className="tl-scroll"
            role="listbox"
            aria-label={`Timeline, ${formatCount(t.total)} items. Use the up and down arrows to move, T to tag, slash to search.`}
            aria-activedescendant={activeId}
            aria-busy={t.loading}
            tabIndex={0}
            onKeyDown={onListKey}
            onFocus={() => {
              if (t.selected === null && t.items.length > 0) dispatch({ type: "select", index: 0 });
            }}
          >
            <div className="tl-inner" style={{ height: virt.getTotalSize() }} role="presentation">
              {vItems.map((v) => {
                const row = rows[v.index];
                if (!row) return null;
                return (
                  <div
                    key={v.key}
                    data-index={v.index}
                    ref={virt.measureElement}
                    className="tl-row"
                    style={{ transform: `translateY(${v.start}px)` }}
                    role="presentation"
                  >
                    <div className="tl-col" role="presentation">
                      <Row
                        row={row}
                        selected={row.kind === "item" && row.index === t.selected}
                        marked={row.kind === "item" && marked.has(timelineItemId(row.item))}
                        tz={tz}
                        handles={handles}
                        chats={chats}
                        words={words}
                        matches={t.transcriptMatches}
                        onSelect={(i) => {
                          dispatch({ type: "select", index: i });
                          setPanelOpen(true);
                        }}
                      />
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
        <div className="tl-status" role="status" aria-live="polite">
          <span>
            {t.generation === 0 || (t.loading && t.items.length === 0)
              ? "Loading…"
              : `${formatCount(t.total)} ${t.total === 1 ? "item" : "items"}${hasFilters(t.filters) ? " match" : ""}`}
          </span>
          {t.loading && t.items.length > 0 && <span>Loading more…</span>}
          <span className="spacer" />
          <span className="keys" aria-hidden="true">
            <span>
              <kbd>↑</kbd>
              <kbd>↓</kbd>move
            </span>
            <span>
              <kbd>T</kbd>tag
            </span>
            <span>
              <kbd>/</kbd>search
            </span>
            <span>
              <kbd>Esc</kbd>close
            </span>
          </span>
        </div>
      </div>
      {panelOpen && selectedItem && (
        <TimelinePanel
          item={selectedItem}
          tz={tz}
          handles={handles}
          chats={chats}
          contextSize={settings.context_messages}
          searchText={t.filters.text.trim() || null}
          transcriptHit={t.transcriptMatches.includes(timelineItemId(selectedItem))}
          focusTags={focusTags}
          onTagsFocused={() => setFocusTags(0)}
          onClose={() => {
            setPanelOpen(false);
            setFocusTags(0);
            scrollRef.current?.focus();
          }}
          onItemChanged={(item) => dispatch({ type: "replace-item", item })}
          onTagsChanged={() => {
            void api.tagsList().then(setTags);
            refreshMarked();
          }}
        />
      )}
    </div>
  );
}

/** Wraps search words in `<mark>`. */
export function highlight(text: string, words: string[]): ReactNode {
  if (words.length === 0 || !text) return text;
  const esc = words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const re = new RegExp(`(${esc.join("|")})`, "gi");
  const parts = text.split(re);
  return parts.map((p, i) => (i % 2 === 1 ? <mark key={i}>{p}</mark> : p));
}

const Row = memo(function Row(props: {
  row: TimelineRow;
  selected: boolean;
  marked: boolean;
  tz: string;
  handles: Map<string, Handle>;
  chats: Map<string, Chat>;
  words: string[];
  matches: string[];
  onSelect: (i: number) => void;
}) {
  const { row } = props;
  if (row.kind === "day") {
    return (
      <div className="day" aria-hidden="true">
        {row.label}
      </div>
    );
  }
  const item: TimelineItem = row.item;
  if ("Message" in item) {
    return <MessageRow m={item.Message} index={row.index} {...props} />;
  }
  if ("Recording" in item) {
    return <RecordingRow r={item.Recording} index={row.index} transcriptHit={props.matches.includes(item.Recording.id)} {...props} />;
  }
  return <DocumentRow d={item.Document} index={row.index} {...props} />;
});

/** A recording on the timeline (RECORDINGS.md 1.5). Selecting it opens the side panel. */
function RecordingRow(props: {
  r: RecordingSummary;
  index: number;
  selected: boolean;
  marked: boolean;
  tz: string;
  words: string[];
  transcriptHit: boolean;
  onSelect: (i: number) => void;
}) {
  const { r, tz } = props;
  const when = r.recorded_utc ? formatTime(r.recorded_utc, tz) : "No recorded time";
  const line = timeSourceLine(r, tz);
  const state = recordingStateWords(r.state);
  return (
    <div
      id={`tl-${r.id}`}
      className="item"
      role="option"
      aria-selected={props.selected}
      aria-label={`Recording: ${r.title}, ${when}, ${formatLength(r.duration_ms)}, ${originWords(r)}. ${state}. ${line.text}${props.transcriptHit ? ". Matched in a machine transcript" : ""}${props.marked ? ". Marked for exhibit" : ""}`}
      onClick={() => props.onSelect(props.index)}
    >
      <div className="doc rec-row">
        <span className="doc-icon" aria-hidden="true">
          <MicIcon size={20} />
        </span>
        <div className="doc-body">
          <div className="row" style={{ gap: 8 }}>
            <span className="doc-title">{highlight(r.title, props.words)}</span>
            <span className="spacer" />
            {props.marked && <span className="flag-exhibit">{EXHIBIT_TAG_NAME}</span>}
            <span className="pill">{state}</span>
          </div>
          <div className="meta">
            {when} · {formatLength(r.duration_ms)} · {originWords(r)}
          </div>
          <div className={line.check ? "meta text-caution" : "meta"}>{line.text}</div>
          {props.transcriptHit && <div className="rec-hit">Matched in a machine transcript</div>}
        </div>
      </div>
    </div>
  );
}

function MessageRow(props: {
  m: Message;
  index: number;
  selected: boolean;
  marked: boolean;
  tz: string;
  handles: Map<string, Handle>;
  chats: Map<string, Chat>;
  words: string[];
  onSelect: (i: number) => void;
}) {
  const { m, tz } = props;
  const h = m.sender ? props.handles.get(m.sender) : undefined;
  const who = m.is_from_me ? "You" : handleName(h, m.sender ?? "Unknown sender");
  const raw = m.is_from_me ? "device owner" : (h?.raw ?? m.sender ?? "");
  const chat = m.chat_guid ? props.chats.get(m.chat_guid) : undefined;
  const chatName = chat?.is_group ? chatLabel(chat, props.handles) : null;
  const text = m.unsent ? null : m.text;
  const label = `${who}${raw && !m.is_from_me ? ` ${raw}` : ""}, ${formatDateTime(m.sent_utc, tz)}: ${m.unsent ? "unsent message" : (m.text ?? "no text")}${props.marked ? ". Marked for exhibit" : ""}`;
  return (
    <div
      id={`tl-${m.guid}`}
      className={`item${m.is_from_me ? " me" : ""}`}
      role="option"
      aria-selected={props.selected}
      aria-label={label}
      onClick={() => props.onSelect(props.index)}
    >
      <div className="bubble">
        <div className="bubble-head">
          <span className="who">{who}</span>
          {raw && !m.is_from_me && formatPhone(raw) !== who && <span>{formatPhone(raw)}</span>}
          {chatName && <span>in {chatName}</span>}
          <span>{formatTime(m.sent_utc, tz)}</span>
        </div>
        {m.unsent ? (
          <div className="bubble-text removed">Unsent by the sender{m.unsent_utc ? ` at ${formatTime(m.unsent_utc, tz)}` : ""}.</div>
        ) : (
          <div className="bubble-text">{text ? highlight(text, props.words) : <span className="meta">{m.attachment_guids.length > 0 ? "(no text: select it to see the attachment, or what a voice note says)" : "(no text)"}</span>}</div>
        )}
        {(props.marked || m.edited_utc || m.recently_deleted || m.attachment_guids.length > 0 || m.tapbacks.length > 0 || m.service !== "IMessage") && (
          <div className="bubble-flags">
            {props.marked && <span className="flag-exhibit">{EXHIBIT_TAG_NAME}</span>}
            {m.edited_utc && <span className="pill">Edited</span>}
            {m.recently_deleted && <span className="pill">Deleted by you, recovered</span>}
            {m.attachment_guids.length > 0 && (
              <span className="pill">
                {m.attachment_guids.length === 1 ? "1 attachment" : `${m.attachment_guids.length} attachments`}
              </span>
            )}
            {m.tapbacks.length > 0 && <span className="pill">{m.tapbacks.length === 1 ? "1 reaction" : `${m.tapbacks.length} reactions`}</span>}
            {m.service !== "IMessage" && <span className="pill">{serviceLabel(m.service)}</span>}
          </div>
        )}
      </div>
    </div>
  );
}

function DocumentRow(props: {
  d: Document;
  index: number;
  selected: boolean;
  marked: boolean;
  tz: string;
  words: string[];
  onSelect: (i: number) => void;
}) {
  const { d, tz } = props;
  const when = d.document_date_utc ? `${formatDate(d.document_date_utc, tz)}, ${dateSourceLabel(d.date_source)}` : "No date found";
  return (
    <div
      id={`tl-${d.id}`}
      className="item"
      role="option"
      aria-selected={props.selected}
      aria-label={`Document: ${d.title}, ${documentKindLabel(d.kind)}, ${when}${props.marked ? ". Marked for exhibit" : ""}`}
      onClick={() => props.onSelect(props.index)}
    >
      <div className="doc">
        <span className="doc-icon" aria-hidden="true">
          <DocIcon size={20} />
        </span>
        <div className="doc-body">
        <div className="row" style={{ gap: 8 }}>
          <span className="doc-title">{highlight(d.title, props.words)}</span>
          <span className="spacer" />
          {props.marked && <span className="flag-exhibit">{EXHIBIT_TAG_NAME}</span>}
          <span className="pill">{documentKindLabel(d.kind)}</span>
        </div>
        <div className="meta">
          {when}
          {isOcr(d.text_method) ? " · text read from picture" : ""}
        </div>
        {d.text && <div className="doc-preview">{highlight(d.text, props.words)}</div>}
        </div>
      </div>
    </div>
  );
}
