/**
 * "Make an exhibit": the Recordings list (docs/RECORDINGS.md section 7, item 8). At first it
 * holds the recordings inside the chosen dates; "Include the audio files" is on and shows the
 * size; a line says transcripts and speaker labels are machine-made; and whenever a recording
 * is chosen, the consent note sits under the list (small, not blocking, no checkbox).
 * A recording whose time is not checked says so, with Edit right there.
 */
import { useState } from "react";
import type { RecordingSummary } from "../ipc-types.ts";
import { formatDate } from "../lib/format.ts";
import { CONSENT_NOTE, NOT_HER_VOICE_LINE, audioSizeWords, formatLength } from "../lib/recordings.ts";
import { RecordingTime } from "./RecordingTime.tsx";

/** The line about machine-made transcripts, under the list. */
export const EXHIBIT_MACHINE_LINE =
  "Each recording's transcript and speaker labels are made by the computer. The exhibit says so beside each one: check them against the audio.";

/** Under "Print the recordings' titles and file names" (off unless she turns it on). */
export const RECORDING_TITLES_HINT =
  "Off, each one is called \"Recorded conversation\" and its file R-1, R-2. Voice Memos may name a recording after the place it was made, and a file name may be your own words. Ask your lawyer before you turn this on.";

/** True while a recording's time still needs her check (section 1.5). */
export function timeNotChecked(r: RecordingSummary): boolean {
  return r.needs_time_check && !r.time_confirmed && !r.time_set_by_user;
}

export function ExhibitRecordings(props: {
  recs: RecordingSummary[];
  chosen: string[];
  onToggle: (id: string) => void;
  includeAudio: boolean;
  onAudio: (on: boolean) => void;
  /** Print each recording's own title and file name (off unless she turns it on). */
  printTitles: boolean;
  onPrintTitles: (on: boolean) => void;
  tz: string;
  onChanged: (r: RecordingSummary) => void;
}) {
  const { recs, chosen, tz } = props;
  const [editing, setEditing] = useState<string | null>(null);
  if (recs.length === 0) return null;
  const picked = recs.filter((r) => chosen.includes(r.id));
  const bytes = picked.reduce((a, r) => a + r.size_bytes, 0);
  return (
    <details className="section" open>
      <summary>
        <strong>Recordings</strong> <span className="meta">({picked.length} chosen)</span>
      </summary>
      <div className="stack-sm" style={{ marginTop: 10 }}>
        <ul className="ex-recs" aria-label="Recordings to include">
          {recs.map((r) => (
            <li key={r.id} className="ex-rec">
              <label className="check">
                <input type="checkbox" checked={chosen.includes(r.id)} onChange={() => props.onToggle(r.id)} />
                <span>
                  {r.title}{" "}
                  <span className="meta">
                    · {r.recorded_utc ? formatDate(r.recorded_utc, tz) : "no recorded time"} · {formatLength(r.duration_ms)}
                  </span>
                </span>
              </label>
              {r.not_her_voice && <p className="ex-rec-time consent-note">{NOT_HER_VOICE_LINE}</p>}
              {timeNotChecked(r) && editing !== r.id && (
                <p className="ex-rec-time text-caution">
                  Time not checked.{" "}
                  <button type="button" className="btn btn-link btn-sm" onClick={() => setEditing(r.id)}>
                    Edit<span className="sr-only"> the time of {r.title}</span>
                  </button>
                </p>
              )}
              {editing === r.id && (
                <div className="ex-rec-time">
                  <RecordingTime
                    rec={r}
                    tz={tz}
                    startEditing
                    showTime={false}
                    onChanged={(n) => {
                      props.onChanged(n);
                      setEditing(null);
                    }}
                  />
                </div>
              )}
            </li>
          ))}
        </ul>
        <label className="check">
          <input type="checkbox" checked={props.includeAudio} onChange={(e) => props.onAudio(e.target.checked)} />
          <span>
            Include the audio files
            <span className="hint" style={{ display: "block" }}>
              {picked.length === 0
                ? "Copies of the chosen recordings, exactly as they came in."
                : `Copies of the chosen recordings, exactly as they came in (${audioSizeWords(bytes)}).`}
            </span>
          </span>
        </label>
        <label className="check">
          <input type="checkbox" checked={props.printTitles} onChange={(e) => props.onPrintTitles(e.target.checked)} />
          <span>
            Print the recordings' titles and file names
            <span className="hint" style={{ display: "block" }}>{RECORDING_TITLES_HINT}</span>
          </span>
        </label>
        <p className="meta">{EXHIBIT_MACHINE_LINE}</p>
        {picked.length > 0 && <p className="consent-note">{CONSENT_NOTE}</p>}
      </div>
    </details>
  );
}
