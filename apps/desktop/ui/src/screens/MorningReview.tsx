/**
 * Step 4, "Read your morning review" (docs/OVERNIGHT.md section 5, GUIDED-FLOW section 7):
 * the safety block when danger cues were found, a short summary with what to look at first,
 * then five folding sections. About five items show in each before "Show more".
 */
import { Fragment, useCallback, useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { AnswerSource, ApiError, MorningReview, PatternCandidate, PatternDecision, ReviewSection } from "../ipc-types.ts";
import { formatClock, formatDate, formatWeekdayDateTime, formatWeekdayTime, plural } from "../lib/format.ts";
import { EXHIBIT_TAG, TAG_PRESETS, tagName } from "../lib/words.ts";
import { OWN_KEEP_TAG, PATTERN_TAGS, PATTERN_WORDS, categoryOf } from "../lib/patterns.ts";
import { rememberExpanded, rememberOpen, rememberScroll, reviewPlace, setCameFromReview } from "../state/reviewPlace.ts";
import { parseAnswer, type Inline } from "../state/assistant.ts";
import { refreshCaseHome } from "../state/path.ts";
import { Dialog, ErrorBox, PageHead, useFocusHeading } from "../components/ui.tsx";
import { Details, Fold, MoreOptions } from "../components/Fold.tsx";
import { SyncedFolderDialog, syncedPick, type SyncedPick } from "../components/SyncedFolder.tsx";
import { SafetyBox } from "./Ask.tsx";
import { PatternCounts } from "./PatternCounts.tsx";
import type { SpeakerCard } from "../ipc-types.ts";
import { formatOffset, listenFailed, namesNeededLine, parseTurnId, turnPlace } from "../lib/recordings.ts";
import { openRecordingItem } from "../state/recordingNav.ts";
import { StandaloneSpeakerCard } from "../components/SpeakerCard.tsx";

/** Items shown in a section before "Show more". */
export const FIRST_SHOWN = 5;

/** The five sections, in order, with their titles. */
export const REVIEW_SECTIONS: ReadonlyArray<{ id: ReviewSection; title: string }> = [
  { id: "Answers", title: "Answers to your questions" },
  { id: "Months", title: "Month by month" },
  { id: "Patterns", title: "Patterns in the messages" },
  { id: "VoiceNotes", title: "Voice notes listened to" },
  { id: "Recordings", title: "Recorded conversations" },
  { id: "Checks", title: "Things to check" },
];

/** Words of the "Save a copy" warning (section 5). */
export const SAVE_COPY_WARNING =
  "This copy is an AI draft, not evidence. The other side may be able to ask for it. Ask your lawyer before you save or share it.";
/** The second line of that warning: the copy is outside her passphrase. */
export const SAVE_COPY_UNLOCKED =
  "The copy is not locked with your passphrase. Anyone who can open this computer's files can read it.";

/** What the copy is, for the cloud-folder warning. */
export const REVIEW_SYNC_WHAT = "This AI draft of your case";

/**
 * The line beside "Next: Make an exhibit" at the end of the review (GUIDED-FLOW section 5:
 * every finished screen ends with the one next step). `kept`: Patterns messages she kept;
 * `taggedHere`: messages she tagged from a source chip on this screen.
 */
export function nextStepLine(kept: number, taggedHere: number): string {
  if (kept === 1) return "The message you kept can go into an exhibit for your lawyer.";
  if (kept > 1) return `The ${plural(kept, "message")} you kept can go into an exhibit for your lawyer.`;
  if (taggedHere > 0) return "The messages you tagged can go into an exhibit for your lawyer.";
  return "The messages you keep or tag can go into an exhibit for your lawyer.";
}

/** Under a quote or note that comes from a voice note's transcript. */
export const HEARD_NOT_TYPED =
  "From a voice note: these are the words as the app heard them, not typed words. Listen to the recording before you rely on them.";

/** A message's tag as it reads after "Keep this": her own messages are kept for her lawyer. */
export function keptTag(c: PatternCandidate): string {
  return c.from_me ? OWN_KEEP_TAG : categoryOf(c.category).tag;
}

/** How many of `total` items a section shows: the first five, or all after "Show more". */
export function shownCount(total: number, expanded: boolean): number {
  return expanded ? total : Math.min(total, FIRST_SHOWN);
}

/** "[S3] Mar 14, 2025, Alex": the words on a source chip (always with the year). */
export function chipWords(s: AnswerSource, tz: string): string {
  if (s.kind === "recording") return `[${s.label}] Recorded conversation, ${formatOffset(s.offset_ms ?? 0)}`;
  const who = s.who === "You" ? "you" : (s.who.split(" ")[0] ?? s.who);
  return `[${s.label}] ${s.when_utc ? `${formatDate(s.when_utc, tz)}, ` : ""}${who}`;
}

/** A source she can tag: a message, or the voice note's message. */
function taggable(s: AnswerSource): boolean {
  return s.kind === "message" || s.kind === "voice note";
}

/** A list's "Show more" state, kept while she checks a source in the timeline. */
function useExpanded(key: string): [boolean, () => void] {
  const [all, setAll] = useState(() => reviewPlace().expanded.has(key));
  const toggle = () =>
    setAll((x) => {
      rememberExpanded(key, !x);
      return !x;
    });
  return [all, toggle];
}

/** Applies a Keep / Not relevant / Undo answer to the review held on screen. */
export function applyDecision(r: MorningReview, updated: PatternCandidate): MorningReview {
  const candidates = r.patterns.candidates.map((c) => (c.id === updated.id ? updated : c));
  const count = (s: PatternCandidate["state"]) => candidates.filter((c) => c.state === s).length;
  return {
    ...r,
    patterns: { ...r.patterns, candidates, pending: count("Pending"), kept: count("Kept"), not_relevant: count("NotRelevant") },
  };
}

export function MorningReviewScreen() {
  const { go, settings } = useApp();
  const tz = settings.default_timezone;
  const [review, setReview] = useState<MorningReview | null | undefined>(undefined);
  const [error, setError] = useState<ApiError | null>(null);
  const [open, setOpen] = useState<Set<ReviewSection>>(() => new Set(reviewPlace().open));
  const [view, setView] = useState<"review" | "counts">("review");
  const [tagFor, setTagFor] = useState<AnswerSource | null>(null);
  /** Tags each message has after she tagged it here: its row then says "Tagged: …". */
  const [tagged, setTagged] = useState<Map<string, string[]>>(new Map());
  const [saving, setSaving] = useState<"warn" | "busy" | null>(null);
  const [saved, setSaved] = useState<string | null>(null);
  const [synced, setSynced] = useState<SyncedPick | null>(null);
  useFocusHeading(view === "counts" ? "counts" : review === undefined ? "review-loading" : "review");

  useEffect(() => {
    api.reviewGet().then(
      (r) => {
        setReview(r);
        void refreshCaseHome();
      },
      (e: ApiError) => {
        setError(e);
        setReview(null);
      },
    );
  }, []);

  // Recording titles, for Patterns items that come from a recording (their id is a turn id).
  const [recTitles, setRecTitles] = useState<ReadonlyMap<string, string>>(new Map());
  useEffect(() => {
    api.recordingsList().then(
      (rs) => setRecTitles(new Map(rs.map((r) => [r.id, r.title]))),
      () => undefined,
    );
  }, []);

  const toggle = useCallback((id: ReviewSection, on: boolean) => {
    setOpen((s) => {
      const n = new Set(s);
      if (on) n.add(id);
      else n.delete(id);
      rememberOpen(n);
      return n;
    });
  }, []);

  // Back from the timeline: the same place on the page. Leaving: remember how far down she was.
  const loaded = review !== undefined && review !== null;
  useLayoutEffect(() => {
    const main = document.getElementById("main");
    if (!main || !loaded) return;
    main.scrollTop = reviewPlace().scrollTop;
    const onScroll = () => rememberScroll(main.scrollTop);
    main.addEventListener("scroll", onScroll, { passive: true });
    return () => main.removeEventListener("scroll", onScroll);
  }, [loaded, view]);

  const openInTimeline = useCallback(
    (id: string) => {
      // A recording or one of its turns opens the recording's page, at that turn.
      if (openRecordingItem(go, "review", id)) return;
      setCameFromReview(true);
      go("timeline", id);
    },
    [go],
  );

  const lookAt = (id: ReviewSection) => {
    toggle(id, true);
    requestAnimationFrame(() => {
      const el = document.getElementById(`review-${id}`);
      el?.scrollIntoView?.({ block: "start", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
      el?.querySelector<HTMLElement>(".fold-button")?.focus({ preventScroll: true });
    });
  };

  const decide = async (c: PatternCandidate, decision: PatternDecision) => {
    try {
      const updated = await api.reviewDecide(c.id, decision);
      setReview((r) => (r ? applyDecision(r, updated) : r));
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const saveCopy = async (startAt?: string) => {
    setSaving("busy");
    const dir = await api.pickFolder("Choose a folder for the copy", startAt).catch((e: ApiError) => {
      setError(e);
      return null;
    });
    // A synced folder (OneDrive on most new Windows laptops) would upload the draft: ask first.
    const cloud = dir ? syncedPick(dir, "Evidence Vault copies") : null;
    if (!dir || cloud) {
      setSynced(cloud);
      setSaving(null);
      return;
    }
    await saveCopyIn(dir);
  };

  const saveCopyIn = async (dir: string) => {
    setSaving("busy");
    try {
      setSaved(await api.reviewSaveCopy(dir));
    } catch (e) {
      setError(e as ApiError);
    }
    setSaving(null);
  };

  if (view === "counts") {
    return <PatternCounts onBack={() => setView("review")} safety={review?.safety ?? false} />;
  }

  if (review === undefined) {
    return (
      <div className="page" aria-busy="true">
        <PageHead title="Read your morning review" lede="Opening your review…" />
      </div>
    );
  }

  if (review === null) {
    return (
      <div className="page">
        <PageHead
          title="Read your morning review"
          lede="There is no review to read yet. The app writes it overnight, in step 3."
        />
        <ErrorBox error={error} />
        <div className="row">
          <button className="btn btn-primary btn-lg" onClick={() => go("overnight")}>
            Go to step 3: Prepare my case overnight
          </button>
        </div>
      </div>
    );
  }

  const p = review.patterns;
  const rec = review.recordings ?? null;
  const counts: Record<ReviewSection, number> = {
    Answers: review.answers.length,
    Months: review.months.length,
    Patterns: p.candidates.length,
    VoiceNotes: review.voice_notes.items.length,
    Recordings: rec ? rec.awaiting_names.length + rec.failed.length + rec.listened : 0,
    Checks: review.checks.length,
  };
  const asides: Record<ReviewSection, string> = {
    Answers: plural(review.answers.length, "answer"),
    Months: plural(review.months.length, "month"),
    Patterns: p.pending > 0 ? `${plural(p.pending, "message")} worth a look` : p.kept > 0 ? `${p.kept} kept` : "Nothing picked out",
    VoiceNotes: plural(review.voice_notes.transcribed, "voice note"),
    Recordings: rec && rec.awaiting_names.length > 0 ? namesNeededLine(rec.awaiting_names.length) : plural(rec?.listened ?? 0, "recording"),
    Checks: review.checks.length === 0 ? "Nothing" : plural(review.checks.length, "thing"),
  };
  const sourceActions = { tz, onOpen: openInTimeline, onTag: (s: AnswerSource) => setTagFor(s), tagged };

  return (
    <div className="page page-review">
      <PageHead
        title="Read your morning review"
        lede={`Written ${review.partial ? "so far" : "overnight"}, finished ${formatWeekdayTime(review.finished_utc, tz)}. Read it when you have a quiet moment.`}
      />
      {review.safety && <SafetyBox />}
      <p className="review-notice">{review.ai_notice}</p>
      <ErrorBox error={error} />

      <section className="card review-summary" aria-labelledby="summary-title">
        <h2 id="summary-title" className="sr-only">
          Summary
        </h2>
        <p className="review-headline">{review.summary.headline}</p>
        {review.summary.found.length > 0 && (
          <ul className="review-found">
            {review.summary.found.map((f) => (
              <li key={f}>{f}</li>
            ))}
          </ul>
        )}
        {review.partial && (
          <div className="msg msg-info review-partial">
            <span>{review.partial}</span>
            <button className="btn btn-sm" onClick={() => go("overnight")}>
              Go to step 3
            </button>
          </div>
        )}
        {review.summary.look_first.length > 0 && (
          <div className="review-look">
            <h3 className="review-look-title">Look at this first</h3>
            <ul className="review-look-list">
              {review.summary.look_first.map((l) => (
                <li key={l.label}>
                  <button className="btn btn-link review-look-btn" onClick={() => lookAt(l.section)}>
                    {l.label}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
        <p className="review-next-hint">
          When you have read it:{" "}
          <button className="btn btn-link" onClick={() => go("exhibit")}>
            Next, make an exhibit (step 5)
          </button>
        </p>
        <div className="review-tools">
          <span className="meta">Kept only in your case file. It is never added to an exhibit.</span>
          <MoreOptions
            align="end"
            actions={[
              { label: "Save a copy", onPress: () => setSaving("warn") },
              { label: "See the pattern counts", onPress: () => setView("counts") },
            ]}
          />
        </div>
        {saved && (
          <div className="msg msg-ok" role="status">
            Saved a copy: {saved.split(/[\\/]/).pop()}{" "}
            <button className="btn btn-link btn-sm" onClick={() => void api.revealInFolder(saved)}>
              Show it in its folder
            </button>
          </div>
        )}
      </section>

      <div className="review-sections">
        {REVIEW_SECTIONS.filter((s) => s.id !== "Recordings" || rec !== null).map((s) => (
          <Fold
            key={s.id}
            id={`review-${s.id}`}
            title={s.title}
            aside={asides[s.id]}
            open={open.has(s.id)}
            onToggle={(on) => toggle(s.id, on)}
            className="review-fold"
          >
            {s.id === "Answers" && <AnswersSection review={review} {...sourceActions} />}
            {s.id === "Months" && <MonthsSection review={review} {...sourceActions} />}
            {s.id === "Patterns" && (
              <PatternsSection
                review={review}
                tz={tz}
                onDecide={decide}
                onOpen={sourceActions.onOpen}
                onCounts={() => setView("counts")}
                recordingTitles={recTitles}
              />
            )}
            {s.id === "VoiceNotes" && <VoiceSection review={review} tz={tz} onOpen={sourceActions.onOpen} />}
            {s.id === "Recordings" && rec && <RecordingsSection rec={rec} tz={tz} onOpen={sourceActions.onOpen} />}
            {s.id === "Checks" && <ChecksSection review={review} onOpen={sourceActions.onOpen} />}
            {counts[s.id] === 0 && s.id !== "Patterns" && <p className="meta">Nothing here this time.</p>}
          </Fold>
        ))}
      </div>

      <section className="review-next" aria-labelledby="review-next-title">
        <h2 id="review-next-title" className="review-next-title">
          What comes next
        </h2>
        <p>{nextStepLine(p.kept, tagged.size)}</p>
        <div className="row">
          <button className="btn btn-primary btn-lg" onClick={() => go("exhibit")}>
            Next: Make an exhibit
          </button>
        </div>
      </section>

      {tagFor && (
        <TagDialog
          source={tagFor}
          tz={tz}
          onClose={(tags) => {
            if (tags) setTagged((m) => new Map(m).set(tagFor.item_id, tags));
            setTagFor(null);
          }}
        />
      )}
      {synced && (
        <SyncedFolderDialog
          pick={synced}
          what={REVIEW_SYNC_WHAT}
          onChooseAnother={() => {
            const startAt = synced.parent ?? undefined;
            setSynced(null);
            void saveCopy(startAt);
          }}
          onUseAnyway={() => {
            const dir = synced.folder;
            setSynced(null);
            void saveCopyIn(dir);
          }}
          onCancel={() => setSynced(null)}
        />
      )}
      {saving === "warn" && (
        <Dialog title="Save a copy of this review?" onClose={() => setSaving(null)}>
          <p>{SAVE_COPY_WARNING}</p>
          <p>{SAVE_COPY_UNLOCKED}</p>
          <div className="row dialog-actions">
            <button className="btn btn-primary" onClick={() => void saveCopy()}>
              Save a copy
            </button>
            <button className="btn" onClick={() => setSaving(null)}>
              Cancel
            </button>
          </div>
        </Dialog>
      )}
    </div>
  );
}

type SourceProps = {
  tz: string;
  onOpen: (id: string) => void;
  onTag: (s: AnswerSource) => void;
  /** Tags of messages she tagged on this screen. */
  tagged: Map<string, string[]>;
};

/** "Show more" for a section that holds more than five items. */
function ShowMore({ total, expanded, onToggle, noun }: { total: number; expanded: boolean; onToggle: () => void; noun: string }) {
  if (total <= FIRST_SHOWN) return null;
  return (
    <button className="btn btn-quiet show-more" onClick={onToggle} aria-expanded={expanded}>
      {expanded ? "Show fewer" : `Show ${plural(total - FIRST_SHOWN, `more ${noun}`, `more ${noun}s`)}`}
    </button>
  );
}

/** Answer text with [S#] labels drawn as small marks (the chips with dates sit below). */
function AnswerText({ text }: { text: string }) {
  const inline = (parts: Inline[]): ReactNode =>
    parts.map((x, i) =>
      x.t === "bold" ? (
        <strong key={i}>{x.text}</strong>
      ) : x.t === "text" ? (
        <Fragment key={i}>{x.text}</Fragment>
      ) : (
        <span key={i} className="src-mark">
          {x.label}
        </span>
      ),
    );
  const blocks = parseAnswer(text);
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
    if (b.t === "heading") out.push(<h4 key={i}>{b.text}</h4>);
    else out.push(<p key={i}>{inline(b.parts)}</p>);
  });
  flush();
  return <>{out}</>;
}

/** The sources of one answer or note: chip (opens the timeline) and "Tag this". */
function SourceChips({ sources, tz, onOpen, onTag, tagged }: { sources: AnswerSource[] } & SourceProps) {
  if (sources.length === 0) return null;
  return (
    <ul className="src-chips">
      {sources.map((s) => {
        const tags = tagged.get(s.item_id);
        return (
          <li key={s.label} className="src-chip-row">
            <button className="src-chip src-chip-wide" onClick={() => onOpen(s.item_id)} title={s.excerpt}>
              {chipWords(s, tz)}
              <span className="sr-only">: open it in the timeline</span>
            </button>
            {taggable(s) && (
              <button className="btn btn-link btn-sm" onClick={() => onTag(s)}>
                {tags && tags.length > 0 ? `Tagged: ${tags.map(tagName).join(", ")}` : "Tag this"}
                <span className="sr-only">: {s.label}</span>
              </button>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function AnswersSection({ review, ...src }: { review: MorningReview } & SourceProps) {
  const [all, toggleAll] = useExpanded("Answers");
  const list = review.answers.slice(0, shownCount(review.answers.length, all));
  return (
    <div className="stack">
      {list.map((a) => (
        <article key={a.starter_id} className="review-item">
          <h3 className="review-item-title">{a.label}</h3>
          {a.safety && !review.safety && <SafetyBox />}
          <div className="answer-main stack-sm">
            <AnswerText text={a.text} />
          </div>
          <SourceChips sources={a.sources} {...src} />
        </article>
      ))}
      <ShowMore total={review.answers.length} expanded={all} onToggle={toggleAll} noun="answer" />
      {review.left_out_note && <p className="meta">{review.left_out_note}</p>}
    </div>
  );
}

function MonthsSection({ review, ...src }: { review: MorningReview } & SourceProps) {
  const [all, toggleAll] = useExpanded("Months");
  // Newest first: the months that matter most, and the ones read first.
  const months = [...review.months].reverse();
  const list = months.slice(0, shownCount(months.length, all));
  return (
    <div className="stack">
      <p className="meta">Newest month first. Each note points to the message it came from.</p>
      {list.map((m) => (
        <article key={m.month} className="review-item">
          <h3 className="review-item-title">{m.label}</h3>
          <p className="meta">
            {plural(m.messages, "message")}
            {m.voice_notes > 0 ? ` · ${plural(m.voice_notes, "voice note")}` : ""}
            {m.candidates > 0 ? ` · ${m.candidates} worth a look in Patterns` : ""}
          </p>
          {m.safety && !review.safety && <SafetyBox />}
          {m.notes.length === 0 ? (
            <p className="meta">Nothing to note.</p>
          ) : (
            <ul className="month-notes">
              {m.notes.map((n) => (
                <li key={n.text}>
                  <span>{n.text.replace(/(?:\s*[,;]?\s*\[S\d+(?:\s*[,;]\s*S\d+)*\])+/g, "")}</span>
                  {n.sources.some((x) => x.kind === "voice note") && <p className="meta heard-note">{HEARD_NOT_TYPED}</p>}
                  <SourceChips sources={n.sources} {...src} />
                </li>
              ))}
            </ul>
          )}
        </article>
      ))}
      <ShowMore total={months.length} expanded={all} onToggle={toggleAll} noun="month" />
    </div>
  );
}

/** Patterns: the gentle intro, the caution, each item with Keep this / Not relevant, and the people to talk to. */
export function PatternsSection(props: {
  review: MorningReview;
  tz: string;
  onDecide: (c: PatternCandidate, d: PatternDecision) => void | Promise<void>;
  onOpen: (id: string) => void;
  onCounts: () => void;
  /** Recording id to title (Patterns items from a recording). */
  recordingTitles?: ReadonlyMap<string, string>;
}) {
  const { review, tz } = props;
  const [all, toggleAll] = useExpanded("Patterns");
  const items = review.patterns.candidates;
  const list = items.slice(0, shownCount(items.length, all));
  return (
    <div className="stack patterns">
      {review.safety && <SafetyBox />}
      <p>{PATTERN_WORDS.intro}</p>
      <p className="meta">{PATTERN_WORDS.caution}</p>
      <Details summary="What each kind means">
        <dl className="pattern-kinds">
          {review.patterns.categories.map((c) => (
            <div key={c.id}>
              <dt>{c.name}</dt>
              <dd>{c.description}</dd>
            </div>
          ))}
        </dl>
      </Details>
      {items.length === 0 ? (
        <p className="meta">The AI helper didn't pick out any messages this time.</p>
      ) : (
        <ul className="pattern-list">
          {list.map((c) => (
            <PatternItem key={c.id} c={c} tz={tz} onDecide={props.onDecide} onOpen={props.onOpen} recordingTitles={props.recordingTitles} />
          ))}
        </ul>
      )}
      <ShowMore total={items.length} expanded={all} onToggle={toggleAll} noun="message" />
      <p className="soft-note">{PATTERN_WORDS.people}</p>
      <div>
        <button className="btn" onClick={props.onCounts}>
          See the counts by month
        </button>
      </div>
    </div>
  );
}

function PatternItem({
  c,
  tz,
  onDecide,
  onOpen,
  recordingTitles,
}: {
  c: PatternCandidate;
  tz: string;
  onDecide: (c: PatternCandidate, d: PatternDecision) => void | Promise<void>;
  onOpen: (id: string) => void;
  recordingTitles?: ReadonlyMap<string, string>;
}) {
  const [busy, setBusy] = useState(false);
  const cat = categoryOf(c.category);
  // RECORDINGS.md 5.2: a candidate on a recording turn has the turn id as its message id.
  const turn = parseTurnId(c.message_guid);
  const act = async (d: PatternDecision) => {
    setBusy(true);
    await onDecide(c, d);
    setBusy(false);
  };
  return (
    <li className="pattern-item" data-state={c.state}>
      <div className="pattern-cat">{cat.name}</div>
      <blockquote className="pattern-quote">“{c.quote}”</blockquote>
      {turn ? (
        <p className="meta">
          {c.sender_name}, recorded conversation: {turnPlace(recordingTitles?.get(turn.recordingId) ?? "Recording", turn.startMs)}{" "}
          <button className="btn btn-link btn-sm" onClick={() => onOpen(c.message_guid)}>
            Play it<span className="sr-only"> from {formatOffset(turn.startMs)}</span>
          </button>
        </p>
      ) : (
        <p className="meta">
          {c.sender_name}, {formatDate(c.sent_utc, tz)}
          {c.from_me && c.chat_name ? ` · to ${c.chat_name}` : ""}{" "}
          <button className="btn btn-link btn-sm" onClick={() => onOpen(c.message_guid)}>
            Open in timeline
          </button>
        </p>
      )}
      {c.from_transcript && <p className="meta heard-note">{HEARD_NOT_TYPED}</p>}
      {c.from_me && <p className="pattern-own">{PATTERN_WORDS.ownMessages}</p>}
      {c.state === "Pending" ? (
        <div className="row pattern-actions">
          <button className="btn btn-sm" onClick={() => void act("Keep")} disabled={busy}>
            {c.from_me ? "Keep for my lawyer" : "Keep this"}
          </button>
          <button className="btn btn-sm" onClick={() => void act("NotRelevant")} disabled={busy}>
            Not relevant
          </button>
        </div>
      ) : (
        <p className="pattern-decided" role="status">
          {c.state === "Kept" ? `Kept. Tagged “${keptTag(c)}”.` : "Marked not relevant."}{" "}
          <button className="btn btn-link btn-sm" onClick={() => void act("Undo")} disabled={busy}>
            Undo
          </button>
        </p>
      )}
    </li>
  );
}

/** "Recorded conversations" (RECORDINGS.md 5.2): "Who is speaking?" cards first, then what failed. */
function RecordingsSection({ rec, tz, onOpen }: { rec: NonNullable<MorningReview["recordings"]>; tz: string; onOpen: (id: string) => void }) {
  const [all, toggleAll] = useExpanded("Recordings");
  const [cards, setCards] = useState<Map<string, SpeakerCard>>(new Map());
  const waiting = rec.awaiting_names.slice(0, shownCount(rec.awaiting_names.length, all));
  const ids = waiting.map((r) => r.id).join(",");
  useEffect(() => {
    let alive = true;
    for (const r of waiting) {
      if (cards.has(r.id)) continue;
      api.speakerCard(r.id).then(
        (c) => alive && setCards((m) => new Map(m).set(r.id, c)),
        () => undefined,
      );
    }
    return () => {
      alive = false;
    };
  }, [ids]);
  return (
    <div className="stack">
      <p className="meta">
        {plural(rec.listened, "recording")} listened to overnight. What was said is a machine-made transcript: check it against the audio.
      </p>
      {waiting.map((r) => {
        const c = cards.get(r.id);
        return c ? (
          <StandaloneSpeakerCard key={r.id} card={c} tz={tz} level={3} onCard={(n) => setCards((m) => new Map(m).set(r.id, n))} />
        ) : (
          <p key={r.id} className="meta">
            Getting {r.title} ready…
          </p>
        );
      })}
      <ShowMore total={rec.awaiting_names.length} expanded={all} onToggle={toggleAll} noun="recording" />
      {rec.failed.length > 0 && (
        <ul className="voice-list">
          {rec.failed.map((r) => {
            const t = listenFailed(r);
            return (
              <li key={r.id} className="review-item">
                <p>
                  <strong>{t.what}</strong> {t.safe}
                </p>
                <button className="btn btn-link btn-sm" onClick={() => onOpen(r.id)}>
                  Open it<span className="sr-only">: {r.title}</span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
      {rec.awaiting_names.length === 0 && rec.failed.length === 0 && rec.listened > 0 && (
        <p className="meta">Every voice has a name or a choice. You can change them on each recording's page.</p>
      )}
    </div>
  );
}

function VoiceSection({ review, tz, onOpen }: { review: MorningReview; tz: string; onOpen: (id: string) => void }) {
  const [all, toggleAll] = useExpanded("VoiceNotes");
  const v = review.voice_notes;
  const list = v.items.slice(0, shownCount(v.items.length, all));
  if (v.items.length === 0) return null;
  return (
    <div className="stack">
      <p className="meta">{v.notice}</p>
      <ul className="voice-list">
        {list.map((n) => (
          <li key={n.attachment_sha256} className="review-item">
            <p className="meta">
              {n.sender_name}, {formatWeekdayDateTime(n.sent_utc, tz)} · {formatClock(n.duration_ms)}
            </p>
            <blockquote className="voice-excerpt">{n.excerpt}</blockquote>
            {n.incomplete && <p className="meta">Part of the recording could not be read.</p>}
            <button className="btn btn-link btn-sm" onClick={() => onOpen(n.message_guid)}>
              Open in timeline
            </button>
          </li>
        ))}
      </ul>
      <ShowMore total={v.items.length} expanded={all} onToggle={toggleAll} noun="voice note" />
    </div>
  );
}

function ChecksSection({ review, onOpen }: { review: MorningReview; onOpen: (id: string) => void }) {
  const [all, toggleAll] = useExpanded("Checks");
  const list = review.checks.slice(0, shownCount(review.checks.length, all));
  if (review.checks.length === 0) return null;
  return (
    <div className="stack">
      <ul className="check-list">
        {list.map((c, i) => (
          <li key={`${c.kind}-${i}`} className="review-item">
            <strong>{c.label}</strong>
            {c.detail && <p className="meta">{c.detail}</p>}
            {c.message_guid && (
              <button className="btn btn-link btn-sm" onClick={() => onOpen(c.message_guid ?? "")}>
                Open in timeline
              </button>
            )}
          </li>
        ))}
      </ul>
      <ShowMore total={review.checks.length} expanded={all} onToggle={toggleAll} noun="thing" />
    </div>
  );
}

/** Tag picker for one message: which message (quote, date, sender), the presets, then the pattern tags, then her own. */
function TagDialog({ source, tz, onClose }: { source: AnswerSource; tz: string; onClose: (tags: string[] | null) => void }) {
  const guid = source.item_id;
  const [tags, setTags] = useState<string[] | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  useEffect(() => {
    api.tagsFor(guid).then(setTags, (e: ApiError) => setError(e));
  }, [guid]);
  const toggle = async (t: string) => {
    if (!tags) return;
    try {
      if (tags.includes(t)) {
        await api.tagRemove(guid, t);
        setTags(tags.filter((x) => x !== t));
      } else {
        await api.tagAdd(guid, t);
        setTags([...tags, t].sort());
      }
    } catch (e) {
      setError(e as ApiError);
    }
  };
  const offered = [EXHIBIT_TAG, ...TAG_PRESETS, ...PATTERN_TAGS];
  const own = (tags ?? []).filter((t) => !offered.includes(t));
  const who = source.who === "You" ? "You" : source.who;
  return (
    <Dialog title="Tag this message" onClose={() => onClose(tags)} light>
      <ErrorBox error={error} />
      <figure className="tag-what">
        <blockquote className="tag-quote">“{source.excerpt}”</blockquote>
        <figcaption className="meta">
          {who}
          {source.when_utc ? `, ${formatDate(source.when_utc, tz)}` : ""}
          {source.kind === "voice note" ? " · from a voice note (words as the app heard them)" : ""}
        </figcaption>
      </figure>
      <p className="meta">Tags help you find it again and pick it for an exhibit.</p>
      <div className="tag-grid" role="group" aria-label="Tags">
        {[...offered, ...own].map((t) => (
          <button key={t} className="tag-btn" aria-pressed={tags?.includes(t) ?? false} disabled={!tags} onClick={() => void toggle(t)}>
            {tagName(t)}
          </button>
        ))}
      </div>
      <div className="row dialog-actions">
        <button className="btn btn-primary" onClick={() => onClose(tags)}>
          Done
        </button>
      </div>
    </Dialog>
  );
}
