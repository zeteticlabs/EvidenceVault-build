/**
 * Step 1's second card, "Recordings of conversations" (docs/RECORDINGS.md section 1.1): the
 * two ways in (the phone backup's Voice Memos, recording files) and the consent note, always
 * shown, small, never blocking. Also the Voice Memos checklist that joins the backup import.
 */
import { useEffect, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { FoundRecording, RecordingSummary, SourceRecordings } from "../ipc-types.ts";
import { formatDateTime } from "../lib/format.ts";
import {
  CONSENT_NOTE,
  NO_VOICE_MEMOS,
  RECORDING_EXTENSIONS,
  VOICE_MEMOS_HOW_TO,
  VOICE_MEMOS_UNREADABLE,
  formatLength,
  listedNotInBackup,
  namesNeededLine,
} from "../lib/recordings.ts";
import { clearJob, useJob } from "../state/jobs.ts";
import { openRecording } from "../state/recordingNav.ts";
import { Details } from "./Fold.tsx";
import { MicIcon } from "./RecordingPlayer.tsx";
import { AddRecordingsJob, ListenJob } from "./RecordingJobs.tsx";

/** The one sentence under the card title. */
export const RECORDINGS_LEDE = "Bring in talks you recorded, for example with Voice Memos on your iPhone.";
/** How the backup way works, before a backup is open. */
export const FROM_BACKUP_LINE = "From your phone backup: choose your iPhone backup above, and its Voice Memos are listed with your conversations.";

/** The card's words and buttons, with no state (tests render this). */
export function RecordingsCardView(props: {
  onAddFiles: () => void;
  onAddFolder: () => void;
  /** A file drop is over the window. */
  over?: boolean;
  /** The add or listen card, shown under the two ways. */
  children?: React.ReactNode;
}) {
  return (
    <section className="section stack-sm rec-card" aria-labelledby="rec-card-h" data-over={props.over || undefined}>
      <h2 id="rec-card-h" className="field-label rec-card-title">
        <MicIcon size={16} /> Recordings of conversations
      </h2>
      <p className="meta">{RECORDINGS_LEDE}</p>
      <p className="meta">{FROM_BACKUP_LINE}</p>
      <div className="row">
        <button type="button" className="btn" onClick={props.onAddFiles}>
          Add recording files…
        </button>
        <button type="button" className="btn btn-link" onClick={props.onAddFolder}>
          Choose a folder
        </button>
        <span className="meta">or drop them on this window</span>
      </div>
      <p className="consent-note">{CONSENT_NOTE}</p>
      {props.children}
    </section>
  );
}

/** The card on the first part of step 1, with its own add and listen cards. */
export function RecordingsCard() {
  const add = useJob("recordingsAdd");
  const listen = useJob("recordingsListen");
  const [picked, setPicked] = useState<string[] | null>(null);
  const [toListen, setToListen] = useState<RecordingSummary[] | null>(null);
  const [over, setOver] = useState(false);

  const addFiles = async () => {
    const paths = await api.pickFiles("Choose recordings", { name: "Recordings", extensions: [...RECORDING_EXTENSIONS] });
    if (paths.length > 0) setPicked(paths);
  };
  const addFolder = async () => {
    const path = await api.pickFolder("Choose a folder of recordings");
    if (path) setPicked([path]);
  };

  // Files or folders dropped on the window while this card shows.
  useEffect(() => {
    let off: (() => void) | null = null;
    void api
      .onFileDrop((e) => {
        if (e.type === "over") setOver(true);
        else if (e.type === "leave") setOver(false);
        else {
          setOver(false);
          if (e.paths.length > 0) setPicked(e.paths);
        }
      })
      .then((f) => {
        off = f;
      });
    return () => off?.();
  }, []);

  // "Listen to them now" from the add card's after state: the recordings it added.
  const added = add?.done?.added ?? [];
  const showListen = listen !== null || toListen !== null;
  // Recordings whose voices still need her: the count stays on step 1 until none is left, so
  // coming back from one recording always shows the next step.
  const { go } = useApp();
  const [pending, setPending] = useState<string[]>([]);
  useEffect(() => {
    if (showListen) return;
    let live = true;
    void api
      .speakersPending()
      .then((cards) => {
        if (live) setPending(cards.map((c) => c.recording.id));
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [showListen]);

  return (
    <RecordingsCardView onAddFiles={() => void addFiles()} onAddFolder={() => void addFolder()} over={over}>
      {!showListen && (
        <AddRecordingsJob
          picked={add ? null : picked}
          onCancelPick={() => setPicked(null)}
          onAddMore={() => void addFiles()}
          back="import"
          onListen={added.length > 0 ? () => {
            setToListen(added);
            clearJob("recordingsAdd");
          } : undefined}
        />
      )}
      {!showListen && pending.length > 0 && (
        <p className="rec-names-needed" role="status">
          <strong>{namesNeededLine(pending.length)}</strong>{" "}
          <button type="button" className="btn btn-sm btn-primary" onClick={() => pending[0] && openRecording(go, "import", pending[0])}>
            Who is speaking?
          </button>
        </p>
      )}
      {showListen && (
        <ListenJob
          recordings={toListen ?? []}
          offer={toListen !== null}
          back="import"
          onClose={() => setToListen(null)}
        />
      )}
    </RecordingsCardView>
  );
}

/** "Voice Memos in this backup: 6 recordings", all ticked; joins the backup import. */
export function VoiceMemosChecklist(props: {
  found: SourceRecordings | null;
  chosen: string[];
  tz: string;
  onToggle: (key: string) => void;
  onToggleAll: (on: boolean) => void;
  onAddFiles: () => void;
}) {
  const f = props.found;
  if (!f) return <p className="meta" role="status">Looking for Voice Memos in this backup…</p>;
  if (f.read_error) {
    const t = VOICE_MEMOS_UNREADABLE;
    return (
      <section className="section stack-sm" aria-labelledby="memos-h">
        <h2 id="memos-h" className="field-label">
          Voice Memos
        </h2>
        <div className="msg msg-warn" role="note">
          <p>
            <strong>{t.what}</strong> {t.safe}
          </p>
          <p>{t.next}</p>
        </div>
        <div>
          <button type="button" className="btn" onClick={props.onAddFiles}>
            {t.button}
          </button>
        </div>
        <Details summary="How to get them from your iPhone">
          <ol className="plain-ol">
            {VOICE_MEMOS_HOW_TO.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ol>
        </Details>
      </section>
    );
  }
  if (f.found.length === 0) {
    const t = f.listed_not_in_backup > 0 ? listedNotInBackup(f.listed_not_in_backup) : NO_VOICE_MEMOS;
    return (
      <section className="section stack-sm" aria-labelledby="memos-h">
        <h2 id="memos-h" className="field-label">
          Voice Memos
        </h2>
        <p>
          <strong>{t.what}</strong> {t.safe}
        </p>
        <div>
          <button type="button" className="btn" onClick={props.onAddFiles}>
            {t.button}
          </button>
        </div>
        <Details summary="How to get them from your iPhone">
          <ol className="plain-ol">
            {VOICE_MEMOS_HOW_TO.map((s) => (
              <li key={s}>{s}</li>
            ))}
          </ol>
        </Details>
        <p className="consent-note">{CONSENT_NOTE}</p>
      </section>
    );
  }
  const offered = f.found.filter((m) => !m.already_in_case);
  const allOn = offered.length > 0 && offered.every((m) => props.chosen.includes(m.key));
  return (
    <section className="section stack-sm" aria-labelledby="memos-h">
      <h2 id="memos-h" className="field-label">
        Voice Memos in this backup: {f.found.length === 1 ? "1 recording" : `${f.found.length} recordings`}
      </h2>
      {offered.length > 1 && (
        <label className="check">
          <input type="checkbox" checked={allOn} onChange={(e) => props.onToggleAll(e.target.checked)} />
          <span>Select all ({offered.length})</span>
        </label>
      )}
      <ul className="thread-list" aria-label="Voice Memos recordings, newest first">
        {f.found.map((m) => (
          <MemoRow key={m.key} m={m} on={props.chosen.includes(m.key)} tz={props.tz} onToggle={() => props.onToggle(m.key)} />
        ))}
      </ul>
      {f.listed_not_in_backup > 0 && (
        <p className="meta">
          {listedNotInBackup(f.listed_not_in_backup, "Everything else is listed above.").what}{" "}
          {listedNotInBackup(f.listed_not_in_backup, "Everything else is listed above.").safe}{" "}
          <button type="button" className="btn btn-link btn-sm" onClick={props.onAddFiles}>
            Add recording files
          </button>
        </p>
      )}
      <p className="consent-note">{CONSENT_NOTE}</p>
    </section>
  );
}

function MemoRow({ m, on, tz, onToggle }: { m: FoundRecording; on: boolean; tz: string; onToggle: () => void }) {
  const id = `memo-${m.key}`;
  return (
    <li>
      <label className="thread" htmlFor={id}>
        <input id={id} type="checkbox" checked={on && !m.already_in_case} disabled={m.already_in_case} onChange={onToggle} />
        <span className="option-body">
          <span className="option-title">{m.title}</span>
          <span className="meta">
            {[m.recorded_utc ? formatDateTime(m.recorded_utc, tz) : "No recorded time", m.already_in_case ? "Already in your case" : null].filter(Boolean).join(" · ")}
          </span>
          {m.recently_deleted && <span className="meta">In Recently Deleted on the phone. Still offered.</span>}
        </span>
        <span className="thread-count">
          <strong>{formatLength(m.duration_ms)}</strong>
        </span>
      </label>
    </li>
  );
}

/** The keys ticked at first: every Voice Memo not already in the case. */
export function defaultMemoKeys(found: SourceRecordings | null): string[] {
  return (found?.found ?? []).filter((m) => !m.already_in_case).map((m) => m.key);
}
