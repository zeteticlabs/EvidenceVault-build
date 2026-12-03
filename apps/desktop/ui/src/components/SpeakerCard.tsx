/**
 * "Who is speaking?" (docs/RECORDINGS.md section 1.4): one card per recording, one row per voice
 * with a short clip, how much it speaks, and four choices: Me, a person in the case, Someone
 * else, Not sure. A suggestion from earlier choices ("Looks like you. Right?") is never chosen
 * for her: its Yes stays "Play to check" until that voice's clip has played in this card. Every
 * choice has Undo until she leaves the card, and can be changed later on the recording's page.
 */
import { useEffect, useId, useState } from "react";
import { api } from "../api.ts";
import type { ApiError, SpeakerCard, SpeakerChoiceInput, SpeakerChoiceView, VoiceView } from "../ipc-types.ts";
import type { RecordingPlayerCore } from "../lib/player.ts";
import {
  LABELS_DONE_LINE,
  NOT_HER_VOICE_LINE,
  notHerVoice,
  choiceInput,
  choiceLabel,
  formatLength,
  speakerCardLede,
  speakerCardTitle,
  suggestionYes,
  voicesShown,
} from "../lib/recordings.ts";
import { CheckIcon } from "./icons.tsx";
import { MoreOptions } from "./Fold.tsx";
import { ErrorBox } from "./ui.tsx";
import { PlayGlyph, useRecordingPlayer } from "./RecordingPlayer.tsx";

/** People shown as their own buttons; the rest sit behind "Someone else in the case...". */
const PEOPLE_SHOWN = 3;

export interface SpeakerCardProps {
  card: SpeakerCard;
  tz: string;
  player: RecordingPlayerCore | null;
  /** The card after each choice (the parent keeps it). */
  onCard: (c: SpeakerCard) => void;
  /** Heading level of the card title (default 2). */
  level?: 2 | 3;
  /** Voices whose clip already played (tests; normally empty). */
  initialHeard?: number[];
  /** Shown under the "Done" line when every voice has a choice (e.g. "Next recording"). */
  after?: React.ReactNode;
}

/** The card with its own player (Case home, the morning review). */
export function StandaloneSpeakerCard(props: Omit<SpeakerCardProps, "player">) {
  const player = useRecordingPlayer(props.card.recording.id);
  return <SpeakerCardView {...props} player={player} />;
}

export function SpeakerCardView(props: SpeakerCardProps) {
  const { card, tz, player } = props;
  const titleId = useId();
  const [heard, setHeard] = useState<ReadonlySet<number>>(() => new Set(props.initialHeard ?? []));
  const [rejected, setRejected] = useState<ReadonlySet<number>>(new Set());
  /** Her choices on this card, with what each voice had before (for Undo). */
  const [undo, setUndo] = useState<ReadonlyMap<number, SpeakerChoiceView | null>>(new Map());
  const [changing, setChanging] = useState<ReadonlySet<number>>(new Set());
  const [showAll, setShowAll] = useState(false);
  const [busy, setBusy] = useState<number | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [clipAt, setClipAt] = useState<ReadonlyMap<number, number>>(new Map());
  const [naming, setNaming] = useState<{ voice: number; name: string } | null>(null);

  useEffect(() => {
    if (!player) return;
    player.onHeard = (tag) => setHeard((s) => new Set(s).add(Number(tag)));
    return () => {
      player.onHeard = null;
    };
  }, [player]);

  const play = (v: VoiceView, next = false) => {
    if (v.clips.length === 0) return;
    const at = next ? ((clipAt.get(v.voice) ?? 0) + 1) % v.clips.length : (clipAt.get(v.voice) ?? 0);
    setClipAt((m) => new Map(m).set(v.voice, at));
    const c = v.clips[at];
    if (c) void player?.playClip(String(v.voice), c.start_ms, c.end_ms);
  };

  const decide = async (v: VoiceView, choice: SpeakerChoiceInput | null, via: boolean, isUndo = false) => {
    setBusy(v.voice);
    setError(null);
    try {
      const next = await api.speakerDecide(card.recording.id, v.voice, choice, via);
      setUndo((m) => {
        const n = new Map(m);
        if (isUndo) n.delete(v.voice);
        else if (!n.has(v.voice)) n.set(v.voice, v.decision);
        return n;
      });
      setChanging((s) => {
        const n = new Set(s);
        n.delete(v.voice);
        return n;
      });
      props.onCard(next);
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(null);
    }
  };

  const { shown, hidden } = voicesShown(card.voices, showAll);
  const H = (props.level ?? 2) === 2 ? "h2" : "h3";
  const people = card.people;
  const first = people.slice(0, PEOPLE_SHOWN);
  const more = people.slice(PEOPLE_SHOWN);

  return (
    <section className="card speaker-card" aria-labelledby={titleId}>
      <H id={titleId} className="card-title">
        {speakerCardTitle(card.recording, tz)}
      </H>
      <p className="meta">{speakerCardLede(card.voices.length)}</p>
      <ul className="voice-rows">
        {shown.map((v) => {
          const decided = v.decision !== null && !changing.has(v.voice);
          const yes = suggestionYes(v, heard);
          const showSuggestion = !decided && v.suggestion !== null && !rejected.has(v.voice);
          const isBusy = busy === v.voice;
          return (
            <li key={v.voice} className="voice-row" data-decided={decided || undefined}>
              <div className="voice-head">
                <button
                  type="button"
                  className="btn btn-sm voice-play"
                  onClick={() => play(v)}
                  disabled={!player || v.clips.length === 0}
                  aria-label={`Play Voice ${v.voice}`}
                >
                  <PlayGlyph /> Voice {v.voice}
                </button>
                <span className="meta">speaks for {formatLength(v.speech_ms)}</span>
                {v.clips.length > 1 && (
                  <button type="button" className="btn btn-link btn-sm" onClick={() => play(v, true)} disabled={!player}>
                    Play another bit<span className="sr-only"> of Voice {v.voice}</span>
                  </button>
                )}
              </div>
              {decided && v.decision !== null && (
                <p className="voice-decided" role="status">
                  <span className="voice-choice">
                    <CheckIcon size={12} /> {choiceLabel(v.decision)}
                  </span>
                  {undo.has(v.voice) ? (
                    <button
                      type="button"
                      className="btn btn-link btn-sm"
                      disabled={isBusy}
                      onClick={() => {
                        const prev = undo.get(v.voice) ?? null;
                        void decide(v, prev ? choiceInput(prev) : null, false, true);
                      }}
                    >
                      Undo<span className="sr-only"> for Voice {v.voice}</span>
                    </button>
                  ) : (
                    <button type="button" className="btn btn-link btn-sm" onClick={() => setChanging((s) => new Set(s).add(v.voice))}>
                      Change<span className="sr-only"> who Voice {v.voice} is</span>
                    </button>
                  )}
                  {typeof v.decision === "object" && "SomeoneElse" in v.decision && !v.decision.SomeoneElse.name && naming?.voice !== v.voice && (
                    <button type="button" className="btn btn-link btn-sm" onClick={() => setNaming({ voice: v.voice, name: "" })}>
                      Add a name
                    </button>
                  )}
                </p>
              )}
              {naming?.voice === v.voice && (
                <form
                  className="row voice-name"
                  onSubmit={(e) => {
                    e.preventDefault();
                    const name = naming.name.trim();
                    setNaming(null);
                    void decide(v, { SomeoneElse: { name: name || null } }, false);
                  }}
                >
                  <label className="sr-only" htmlFor={`name-${titleId}-${v.voice}`}>
                    Name of Voice {v.voice} (optional)
                  </label>
                  <input
                    id={`name-${titleId}-${v.voice}`}
                    type="text"
                    placeholder="Name (optional)"
                    value={naming.name}
                    onChange={(e) => setNaming({ voice: v.voice, name: e.target.value })}
                    autoFocus
                  />
                  <button type="submit" className="btn btn-sm">
                    Save
                  </button>
                  <button type="button" className="btn btn-quiet btn-sm" onClick={() => setNaming(null)}>
                    Cancel
                  </button>
                </form>
              )}
              {showSuggestion && v.suggestion && (
                <div className="voice-suggest">
                  <span className="voice-suggest-words">{v.suggestion.words}</span>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    disabled={isBusy || (!yes.confirms && !player)}
                    onClick={() => (yes.confirms && v.suggestion ? void decide(v, choiceInput(v.suggestion.choice), true) : play(v))}
                    aria-describedby={yes.confirms ? undefined : `why-${titleId}-${v.voice}`}
                  >
                    {yes.label}
                  </button>
                  <button type="button" className="btn btn-sm" onClick={() => setRejected((s) => new Set(s).add(v.voice))} disabled={isBusy}>
                    No
                  </button>
                  {!yes.confirms && (
                    <span className="meta" id={`why-${titleId}-${v.voice}`}>
                      Listen first, then say yes.
                    </span>
                  )}
                </div>
              )}
              {!decided && !showSuggestion && (
                <div className="voice-choices" role="group" aria-label={`Who is Voice ${v.voice}?`}>
                  <button type="button" className="btn btn-sm" disabled={isBusy} onClick={() => void decide(v, "Me", false)}>
                    Me
                  </button>
                  {first.map((p) => (
                    <button key={p.handle_key} type="button" className="btn btn-sm" disabled={isBusy} onClick={() => void decide(v, { Person: { handle_key: p.handle_key } }, false)}>
                      {p.name}
                    </button>
                  ))}
                  {more.length > 0 && (
                    <MoreOptions
                      label="Someone else in the case…"
                      actions={more.map((p) => ({ label: p.name, onPress: () => void decide(v, { Person: { handle_key: p.handle_key } }, false) }))}
                    />
                  )}
                  <button type="button" className="btn btn-sm" disabled={isBusy} onClick={() => void decide(v, { SomeoneElse: { name: null } }, false)}>
                    Someone else
                  </button>
                  <button type="button" className="btn btn-sm btn-quiet" disabled={isBusy} onClick={() => void decide(v, "NotSure", false)}>
                    Not sure
                  </button>
                </div>
              )}
            </li>
          );
        })}
      </ul>
      {hidden > 0 && (
        <button type="button" className="btn btn-quiet show-more" onClick={() => setShowAll(true)}>
          Show {hidden} more {hidden === 1 ? "voice" : "voices"}
        </button>
      )}
      <ErrorBox error={error} />
      {card.all_decided && (
        <div className="speaker-done" role="status">
          <p>
            <CheckIcon size={12} /> {LABELS_DONE_LINE}
          </p>
          {notHerVoice(card.voices) && <p className="consent-note">{NOT_HER_VOICE_LINE}</p>}
          {props.after}
        </div>
      )}
    </section>
  );
}
