/**
 * "Who is speaking?" (docs/RECORDINGS.md section 1.4): one card per recording, one row per voice
 * with a short clip, how much it speaks, and four choices: Me, a person in the case, Someone
 * else, Not sure. "A person in the case..." always offers a name field (a case with recordings
 * but no messages from the other parent has nobody to pick yet): "Add Alex Example" puts them in
 * the case for every later card, someone already in the case is offered instead of a twin (and
 * a name sharing a word with theirs is asked about: "Is this Alex Example?"), and a typed name
 * can be fixed ("Fix the name", which says how many recordings it changes). Undo right after
 * "Add" also takes the person out again when nothing else names them, so a misspelled name is
 * not left on every card. A suggestion from earlier choices ("Looks like you. Right?") is never
 * chosen for her: its Yes stays "Play to check" until that voice's clip has played in this card.
 * Every choice has Undo until she leaves the card, and can be changed later on the recording's page.
 */
import { useEffect, useId, useState } from "react";
import { api } from "../api.ts";
import type { ApiError, PersonChoice, SpeakerCard, SpeakerChoiceInput, SpeakerChoiceView, VoiceView } from "../ipc-types.ts";
import type { RecordingPlayerCore } from "../lib/player.ts";
import {
  LABELS_DONE_LINE,
  NOT_HER_VOICE_LINE,
  PERSON_ADD_NOTE,
  addPersonLabel,
  fixNameNote,
  nearPerson,
  peopleOnCard,
  personButtonLabel,
  personNameProblem,
  personNamed,
  tidyPersonName,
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
import { ErrorBox } from "./ui.tsx";
import { PlayGlyph, useRecordingPlayer } from "./RecordingPlayer.tsx";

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
  /** "A person in the case..." open for this voice with this name typed (tests; normally closed). */
  initialAdding?: { voice: number; name: string };
  /** "Fix the name" open for this voice (tests; normally closed). */
  initialFixing?: { voice: number; name: string };
}

/** The name field of "A person in the case..." or "Fix the name" for one voice. */
interface NameDraft {
  voice: number;
  name: string;
  /** Her words when the name cannot be used. */
  error: string | null;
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
  const [adding, setAdding] = useState<NameDraft | null>(() => (props.initialAdding ? { ...props.initialAdding, error: null } : null));
  const [fixing, setFixing] = useState<NameDraft | null>(() => (props.initialFixing ? { ...props.initialFixing, error: null } : null));
  /** Voices decided by "Add <name>" on this card, with the person it added (Undo takes them out again). */
  const [added, setAdded] = useState<ReadonlyMap<number, string>>(new Map());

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

  /** After a choice for `v`: Undo remembers what it had, the choices close. */
  const chosen = (v: VoiceView, next: SpeakerCard, isUndo: boolean) => {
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
    setAdding((a) => (a?.voice === v.voice ? null : a));
    props.onCard(next);
  };

  const decide = async (v: VoiceView, choice: SpeakerChoiceInput | null, via: boolean, isUndo = false) => {
    setBusy(v.voice);
    setError(null);
    try {
      chosen(v, await api.speakerDecide(card.recording.id, v.voice, choice, via), isUndo);
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(null);
    }
  };

  /** "Add Alex Example" (or "Use Alex Example" for someone already in the case). */
  const addPerson = async (v: VoiceView, typed: string) => {
    const problem = personNameProblem(typed);
    if (problem) {
      setAdding({ voice: v.voice, name: typed, error: problem });
      return;
    }
    const same = personNamed(card.people, typed);
    if (same) {
      await decide(v, { Person: { handle_key: same.handle_key } }, false);
      return;
    }
    setBusy(v.voice);
    setError(null);
    try {
      const r = await api.speakerNamePerson(card.recording.id, v.voice, tidyPersonName(typed));
      if (r.existing) {
        // Someone with that name is already in the case: offer them, never a twin.
        props.onCard(r.card);
        setAdding({ voice: v.voice, name: r.existing.name, error: null });
      } else {
        const d = r.card.voices.find((x) => x.voice === v.voice)?.decision ?? null;
        const key = d !== null && typeof d === "object" && "Person" in d ? d.Person.handle_key : null;
        if (key) setAdded((m) => new Map(m).set(v.voice, key));
        chosen(v, r.card, false);
      }
    } catch (e) {
      const err = e as ApiError;
      if (err.code === "InvalidInput") setAdding({ voice: v.voice, name: typed, error: err.message });
      else setError(err);
    } finally {
      setBusy(null);
    }
  };

  /**
   * Undo: what the voice had before. After "Add <name>" it also takes the person out of the case
   * again when nothing else names them (another voice may have picked them since: then they stay).
   */
  const undoVoice = async (v: VoiceView) => {
    const prev = undo.get(v.voice) ?? null;
    const key = added.get(v.voice) ?? null;
    setBusy(v.voice);
    setError(null);
    try {
      let next = await api.speakerDecide(card.recording.id, v.voice, prev ? choiceInput(prev) : null, false);
      if (key) {
        try {
          next = await api.personRemove(card.recording.id, key);
        } catch {
          // Still named on a recording: the person stays, which is right.
        }
        setAdded((m) => {
          const n = new Map(m);
          n.delete(v.voice);
          return n;
        });
        if (fixing?.voice === v.voice) setFixing(null);
      }
      chosen(v, next, true);
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(null);
    }
  };

  /** "Fix the name" of a person she named herself. */
  const fixName = async (v: VoiceView, person: PersonChoice, typed: string) => {
    const problem = personNameProblem(typed);
    if (problem) {
      setFixing({ voice: v.voice, name: typed, error: problem });
      return;
    }
    setBusy(v.voice);
    setError(null);
    try {
      await api.personRename(person.handle_key, tidyPersonName(typed));
      setFixing(null);
      props.onCard(await api.speakerCard(card.recording.id));
    } catch (e) {
      const err = e as ApiError;
      if (err.code === "InvalidInput") setFixing({ voice: v.voice, name: typed, error: err.message });
      else setError(err);
    } finally {
      setBusy(null);
    }
  };

  const { shown, hidden } = voicesShown(card.voices, showAll);
  const H = (props.level ?? 2) === 2 ? "h2" : "h3";
  const { buttons: first, more } = peopleOnCard(card.people);
  /** The person she named herself that a decision names, if any (their name can be fixed). */
  const typedPerson = (d: SpeakerChoiceView | null): PersonChoice | null => {
    if (d === null || typeof d !== "object" || !("Person" in d)) return null;
    return card.people.find((p) => p.typed && p.handle_key === d.Person.handle_key) ?? null;
  };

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
                      onClick={() => void undoVoice(v)}
                    >
                      Undo<span className="sr-only"> for Voice {v.voice}</span>
                    </button>
                  ) : (
                    <button type="button" className="btn btn-link btn-sm" onClick={() => setChanging((s) => new Set(s).add(v.voice))}>
                      Change<span className="sr-only"> who Voice {v.voice} is</span>
                    </button>
                  )}
                  {(() => {
                    const p = typedPerson(v.decision);
                    return p && fixing?.voice !== v.voice ? (
                      <button type="button" className="btn btn-link btn-sm" onClick={() => setFixing({ voice: v.voice, name: p.name, error: null })}>
                        Fix the name<span className="sr-only"> {p.name}</span>
                      </button>
                    ) : null;
                  })()}
                  {typeof v.decision === "object" && "SomeoneElse" in v.decision && !v.decision.SomeoneElse.name && naming?.voice !== v.voice && (
                    <button type="button" className="btn btn-link btn-sm" onClick={() => setNaming({ voice: v.voice, name: "" })}>
                      Add a name
                    </button>
                  )}
                </p>
              )}
              {decided && fixing?.voice === v.voice && (() => {
                const p = typedPerson(v.decision);
                if (!p) return null;
                const fieldId = `fix-${titleId}-${v.voice}`;
                const errId = `fix-err-${titleId}-${v.voice}`;
                return (
                  <form
                    className="voice-person"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void fixName(v, p, fixing.name);
                    }}
                  >
                    <label className="voice-person-label" htmlFor={fieldId}>
                      Fix the name
                    </label>
                    <div className="voice-person-row">
                      <input
                        id={fieldId}
                        type="text"
                        value={fixing.name}
                        autoComplete="off"
                        spellCheck={false}
                        aria-invalid={fixing.error ? true : undefined}
                        aria-describedby={fixing.error ? errId : undefined}
                        onChange={(e) => setFixing({ voice: v.voice, name: e.target.value, error: null })}
                        autoFocus
                      />
                      <button type="submit" className="btn btn-sm btn-primary" disabled={isBusy}>
                        Save the name
                      </button>
                      <button type="button" className="btn btn-quiet btn-sm" onClick={() => setFixing(null)}>
                        Cancel
                      </button>
                    </div>
                    {fixing.error && (
                      <p className="text-critical voice-person-error" id={errId} role="alert">
                        {fixing.error}
                      </p>
                    )}
                    <p className="meta">{fixNameNote(p.recordings ?? 1)}</p>
                    <p className="meta">
                      Is this voice someone else?{" "}
                      <button
                        type="button"
                        className="btn btn-link btn-sm"
                        onClick={() => {
                          setFixing(null);
                          setChanging((s) => new Set(s).add(v.voice));
                        }}
                      >
                        Choose who it is instead
                      </button>
                    </p>
                  </form>
                );
              })()}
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
                      {personButtonLabel(p, card.people)}
                    </button>
                  ))}
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={isBusy}
                    aria-expanded={adding?.voice === v.voice}
                    aria-controls={`add-${titleId}-${v.voice}`}
                    onClick={() => setAdding((a) => (a?.voice === v.voice ? null : { voice: v.voice, name: "", error: null }))}
                  >
                    A person in the case…
                  </button>
                  <button type="button" className="btn btn-sm" disabled={isBusy} onClick={() => void decide(v, { SomeoneElse: { name: null } }, false)}>
                    Someone else
                  </button>
                  <button type="button" className="btn btn-sm btn-quiet" disabled={isBusy} onClick={() => void decide(v, "NotSure", false)}>
                    Not sure
                  </button>
                </div>
              )}
              {!decided && !showSuggestion && adding?.voice === v.voice && (() => {
                const fieldId = `add-name-${titleId}-${v.voice}`;
                const errId = `add-err-${titleId}-${v.voice}`;
                const same = personNamed(card.people, adding.name);
                const near = nearPerson(card.people, adding.name);
                return (
                  <form
                    id={`add-${titleId}-${v.voice}`}
                    className="voice-person"
                    onSubmit={(e) => {
                      e.preventDefault();
                      void addPerson(v, adding.name);
                    }}
                  >
                    <label className="voice-person-label" htmlFor={fieldId}>
                      Who is Voice {v.voice}? Type their name.
                    </label>
                    <div className="voice-person-row">
                      <input
                        id={fieldId}
                        type="text"
                        value={adding.name}
                        placeholder="For example, Alex Example"
                        autoComplete="off"
                        spellCheck={false}
                        aria-invalid={adding.error ? true : undefined}
                        aria-describedby={adding.error ? errId : undefined}
                        onChange={(e) => setAdding({ voice: v.voice, name: e.target.value, error: null })}
                        autoFocus
                      />
                      <button type="submit" className="btn btn-sm btn-primary voice-person-add" disabled={isBusy || tidyPersonName(adding.name) === ""}>
                        {addPersonLabel(card.people, adding.name)}
                      </button>
                      <button type="button" className="btn btn-quiet btn-sm" onClick={() => setAdding(null)}>
                        Cancel
                      </button>
                    </div>
                    {adding.error ? (
                      <p className="text-critical voice-person-error" id={errId} role="alert">
                        {adding.error}
                      </p>
                    ) : same ? (
                      <p className="meta" role="status">
                        {same.name} is already in your case.
                      </p>
                    ) : near ? (
                      <p className="voice-person-near" role="status">
                        <span>Is this {personButtonLabel(near, card.people)}?</span>{" "}
                        <button type="button" className="btn btn-sm" disabled={isBusy} onClick={() => void decide(v, { Person: { handle_key: near.handle_key } }, false)}>
                          Use {near.name}
                        </button>{" "}
                        <span className="meta">If not, press Add.</span>
                      </p>
                    ) : (
                      <p className="meta">{PERSON_ADD_NOTE}</p>
                    )}
                    {more.length > 0 && (
                      <div className="voice-person-more" role="group" aria-label="Others in your case">
                        <span className="meta">Or choose:</span>
                        {more.map((p) => (
                          <button key={p.handle_key} type="button" className="btn btn-sm" disabled={isBusy} onClick={() => void decide(v, { Person: { handle_key: p.handle_key } }, false)}>
                            {personButtonLabel(p, card.people)}
                          </button>
                        ))}
                      </div>
                    )}
                  </form>
                );
              })()}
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
