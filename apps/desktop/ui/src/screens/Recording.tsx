/**
 * One recording's page (docs/RECORDINGS.md section 1.5): the time and where it came from, the
 * player, "Who is speaking?" while voices still need her, and the transcript turn by turn, each
 * turn playing from its own second. Opened from the timeline, Ask, the morning review, Case
 * home and step 1, at a second when the place it came from had one; "Back" returns there.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, RecordingDetail, SpeakerCard, TurnView } from "../ipc-types.ts";
import { formatBytes } from "../lib/format.ts";
import {
  NOT_HER_VOICE_LINE,
  TOO_LONG,
  choiceLabel,
  formatLength,
  formatOffset,
  listenFailed,
  originWords,
} from "../lib/recordings.ts";
import { useJob } from "../state/jobs.ts";
import { backWords, parseRecordingFocus, recordingReturn, takeAutoplay } from "../state/recordingNav.ts";
import { CheckIcon } from "../components/icons.tsx";
import { Details } from "../components/Fold.tsx";
import { ListenJob } from "../components/RecordingJobs.tsx";
import { RecordingPlayerBar, useRecordingPlayer, usePlayerState } from "../components/RecordingPlayer.tsx";
import { RecordingTime } from "../components/RecordingTime.tsx";
import { SpeakerCardView } from "../components/SpeakerCard.tsx";
import { ErrorBox, PageHead, useFocusHeading } from "../components/ui.tsx";
import { highlight } from "./Timeline.tsx";

/** The turn a focus second falls in (null: none, e.g. the transcript changed since). */
export function turnAt(turns: TurnView[], ms: number, endMs: number | null = null): TurnView | null {
  if (endMs !== null) {
    // RECORDINGS.md 5.2 "Turn ids": the turn that overlaps most of the range.
    let best: TurnView | null = null;
    let bestOverlap = 0;
    for (const t of turns) {
      const o = Math.min(t.end_ms, endMs) - Math.max(t.start_ms, ms);
      if (o > bestOverlap) {
        best = t;
        bestOverlap = o;
      }
    }
    return best;
  }
  return turns.find((t) => ms >= t.start_ms && ms < t.end_ms) ?? null;
}

/** "Alex Example" | "Voice 2 (not confirmed)". */
export function turnWho(t: TurnView): string {
  return t.confirmed || /not confirmed/.test(t.label) ? t.label : `${t.label} (not confirmed)`;
}

export function RecordingScreen() {
  const { model, settings, go } = useApp();
  const tz = settings.default_timezone;
  const focus = useMemo(() => parseRecordingFocus(model.focusItem), [model.focusItem]);
  const back = useMemo(() => recordingReturn(), []);
  // Opened from a "Play from" button: the player starts at that second.
  const autoplay = useMemo(() => takeAutoplay(), []);
  const [detail, setDetail] = useState<RecordingDetail | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [changingVoices, setChangingVoices] = useState(false);
  const player = useRecordingPlayer(focus?.id ?? "");
  const st = usePlayerState(player);
  const listen = useJob("recordingsListen");
  const turnRefs = useRef(new Map<number, HTMLLIElement>());
  const placed = useRef(false);
  useFocusHeading(detail?.summary.id ?? null);

  const load = useCallback(async () => {
    if (!focus) return;
    try {
      setDetail(await api.recordingGet(focus.id));
      setError(null);
    } catch (e) {
      setError(e as ApiError);
    }
  }, [focus]);
  useEffect(() => {
    void load();
  }, [load]);
  // When listening finishes (here or elsewhere), the turns and voices are new.
  const listenDone = listen?.done ?? null;
  useEffect(() => {
    if (listenDone) void load();
  }, [listenDone, load]);

  const words = useMemo(() => (back.search ?? "").split(/\s+/).filter((w) => w.length > 1), [back.search]);
  // From a search: the first turn with the words (RECORDINGS.md 1.5, "open the page at that turn").
  const searchTurn = useMemo(
    () => (detail && focus?.ms == null && words.length > 0 ? (detail.turns.find((t) => words.some((w) => t.text.toLowerCase().includes(w.toLowerCase()))) ?? null) : null),
    [detail, focus, words],
  );
  const focusTurn = detail && focus?.ms != null ? turnAt(detail.turns, focus.ms, focus.endMs) : searchTurn;
  const moved = detail !== null && focus?.ms != null && detail.turns.length > 0 && focusTurn === null;

  // Put the player at the second she came for; it starts on its own only when she pressed a
  // "Play from" button. The player stays pinned at the top while the turn scrolls into view.
  useEffect(() => {
    if (!player || !detail || placed.current) return;
    const at = focusTurn?.start_ms ?? focus?.ms ?? null;
    if (at === null) return;
    placed.current = true;
    void player.seek(at, autoplay);
    if (focusTurn) turnRefs.current.get(focusTurn.start_ms)?.scrollIntoView({ block: "center" });
  }, [player, detail, focus, focusTurn, autoplay]);

  if (!focus) {
    return (
      <div className="page">
        <ErrorBox error="This recording could not be found." />
        <button type="button" className="btn" onClick={() => go("timeline")}>
          Go to your timeline
        </button>
      </div>
    );
  }

  const rec = detail?.summary ?? null;
  const card = detail?.speakers ?? null;
  const showCard = card !== null && card.separated && (!card.all_decided || changingVoices);
  const playingTurn = st.playing || st.positionMs > 0 ? (detail?.turns.find((t) => st.positionMs >= t.start_ms && st.positionMs < t.end_ms) ?? null) : null;

  return (
    <div className="page page-recording">
      <div className="row">
        <button type="button" className="btn btn-quiet back-btn" onClick={() => go(back.from)}>
          ← {backWords(back.from)}
        </button>
      </div>
      <PageHead
        title={rec?.title ?? "Recording"}
        lede={rec ? `A recorded conversation, ${formatLength(rec.duration_ms)} long. ${originWords(rec)}.` : "Opening the recording…"}
      />
      <ErrorBox error={error} />
      {rec && detail && (
        <>
          <RecordingTime rec={rec} tz={tz} onChanged={(r) => setDetail({ ...detail, summary: r })} />
          <div className="player-pin">
            <RecordingPlayerBar core={player} durationMs={rec.duration_ms} title={rec.title} />
          </div>
          {moved && <p className="msg msg-info">The transcript changed since this was found. Playing from the same second.</p>}

          {showCard && card && (
            <SpeakerCardView
              card={card}
              tz={tz}
              player={player}
              onCard={(c: SpeakerCard) => {
                // The choice that completes the card keeps it open (Undo, "Fix the name" and the
                // "Done" line stay) until she presses "Show the transcript with these names".
                if (c.all_decided && !card.all_decided) setChangingVoices(true);
                // Her choice shows at once on every turn: the turns come back with the names.
                setDetail({ ...detail, speakers: c, summary: c.recording });
                void load();
              }}
              after={
                <button type="button" className="btn btn-sm" onClick={() => {
                  setChangingVoices(false);
                  void load();
                }}>
                  Show the transcript with these names
                </button>
              }
            />
          )}
          {card && card.separated && card.all_decided && !changingVoices && (
            <p className="voices-line">
              <CheckIcon size={12} /> Voices: {card.voices.map((v) => (v.decision ? choiceLabel(v.decision) : v.label)).join(", ")}.{" "}
              <button type="button" className="btn btn-link btn-sm" onClick={() => setChangingVoices(true)}>
                Change who is speaking
              </button>
            </p>
          )}

          {rec.not_her_voice && !showCard && <p className="consent-note">{NOT_HER_VOICE_LINE}</p>}

          {rec.state === "Failed" && (
            <div className="msg msg-warn" role="note">
              <strong>{listenFailed(rec).what}</strong> {listenFailed(rec).safe}
            </div>
          )}
          {rec.state === "TooLong" && (
            <div className="msg msg-warn" role="note">
              <strong>{TOO_LONG.what}</strong> {TOO_LONG.safe}
            </div>
          )}
          <ListenJob
            recordings={[rec]}
            offer={rec.state === "NotListened" || rec.state === "Failed"}
            onClose={() => void load()}
            back="recording"
          />

          <section className="rec-transcript" aria-labelledby="rec-said">
            <h2 id="rec-said" className="section-title">
              What was said
            </h2>
            {detail.turns.length === 0 ? (
              <p className="meta">
                {rec.state === "Listening"
                  ? "Listening now. The words appear here when it finishes."
                  : rec.state === "NotListened"
                    ? "Not listened to yet. Listen now, or the overnight review does it tonight."
                    : "No words were heard in this recording. You can still play it."}
              </p>
            ) : (
              <>
                <p className="machine-line">{detail.exhibit_line}</p>
                {detail.transcript && <p className="meta transcript-notice">{detail.transcript.notice}</p>}
                <ol className="turns">
                  {detail.turns.map((t) => {
                    const here = playingTurn === t || (!playingTurn && focusTurn === t);
                    return (
                      <li
                        key={t.start_ms}
                        className="turn"
                        data-here={here || undefined}
                        ref={(el) => {
                          if (el) turnRefs.current.set(t.start_ms, el);
                          else turnRefs.current.delete(t.start_ms);
                        }}
                      >
                        <button
                          type="button"
                          className="btn btn-quiet btn-sm turn-at"
                          onClick={() => void player?.seek(t.start_ms, true)}
                          disabled={!player}
                        >
                          {formatOffset(t.start_ms)}
                          <span className="sr-only"> Play from here</span>
                        </button>
                        <div className="turn-body">
                          <p className="turn-who">
                            <span className="turn-name">{turnWho(t)}</span>
                            {t.confirmed && (
                              <span className="chip-confirmed">
                                <CheckIcon size={10} /> confirmed by you
                              </span>
                            )}
                          </p>
                          <p className="turn-text">{highlight(t.text, words)}</p>
                        </div>
                      </li>
                    );
                  })}
                </ol>
              </>
            )}
          </section>

          <Details summary="About this file">
            <dl className="facts">
              <dt>File</dt>
              <dd>{rec.file_name}</dd>
              <dt>Size</dt>
              <dd>{formatBytes(rec.size_bytes)}</dd>
              <dt>Came from</dt>
              <dd>{detail.sources.join("; ") || originWords(rec)}</dd>
              <dt>Fingerprint</dt>
              <dd className="mono hash-wrap">{rec.sha256}</dd>
            </dl>
            <p className="meta">The fingerprint shows the recording is exactly as it came in. It never changes.</p>
          </Details>
        </>
      )}
    </div>
  );
}
