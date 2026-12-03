/**
 * A recording's time and where it came from (docs/RECORDINGS.md section 1.5): the line under
 * the time ("Time from Voice Memos", "...: check it" with Edit), and the editor ("When was
 * this recorded?", "This time is right"). Every change is her decision: the backend audits it
 * and keeps the time as read.
 */
import { useId, useState } from "react";
import { api } from "../api.ts";
import type { ApiError, RecordingSummary } from "../ipc-types.ts";
import { localToUtc, utcToLocalDate } from "../lib/format.ts";
import { formatRecordedTime, timeSourceLine } from "../lib/recordings.ts";
import { ErrorBox } from "./ui.tsx";

/** `HH:MM` of an instant in `tz` (for the time field). */
export function utcToLocalTime(utc: string, tz: string): string {
  const p = new Intl.DateTimeFormat("en-GB", { timeZone: tz, hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).formatToParts(new Date(utc));
  const h = p.find((x) => x.type === "hour")?.value ?? "00";
  const m = p.find((x) => x.type === "minute")?.value ?? "00";
  return `${h}:${m}`;
}

export function RecordingTime(props: {
  rec: RecordingSummary;
  tz: string;
  onChanged: (r: RecordingSummary) => void;
  /** Starts with the editor open (from an Edit link elsewhere). */
  startEditing?: boolean;
  /** Shows the time itself above the line (default true). */
  showTime?: boolean;
}) {
  const { rec, tz } = props;
  const id = useId();
  const [editing, setEditing] = useState(props.startEditing ?? false);
  const start = rec.recorded_utc ?? rec.as_read_utc;
  const [date, setDate] = useState(start ? utcToLocalDate(start, tz) : "");
  const [time, setTime] = useState(start ? utcToLocalTime(start, tz) : "12:00");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const line = timeSourceLine(rec, tz);

  const save = async (utc: string | null, confirm = false) => {
    setBusy(true);
    setError(null);
    try {
      props.onChanged(await api.recordingSetTime(rec.id, utc, confirm));
      setEditing(false);
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(false);
    }
  };
  const typed = localToUtc(date, time || "00:00", tz);

  return (
    <div className="rec-time">
      {(props.showTime ?? true) && <p className="rec-time-when">{rec.recorded_utc ? formatRecordedTime(rec.recorded_utc, tz) : "No recorded time"}</p>}
      <p className={line.check ? "rec-time-line text-caution" : "rec-time-line meta"}>
        {line.text}{" "}
        {!editing && (
          <button type="button" className="btn btn-link btn-sm" onClick={() => setEditing(true)}>
            Edit<span className="sr-only"> the time of {rec.title}</span>
          </button>
        )}
      </p>
      {editing && (
        <form
          className="rec-time-editor stack-sm"
          onSubmit={(e) => {
            e.preventDefault();
            if (typed) void save(typed);
          }}
        >
          <fieldset className="plain-fieldset stack-sm">
            <legend className="field-label">When was this recorded?</legend>
            <div className="row">
              <div className="field">
                <label htmlFor={`${id}-d`}>Date</label>
                <input id={`${id}-d`} type="date" value={date} onChange={(e) => setDate(e.target.value)} />
              </div>
              <div className="field">
                <label htmlFor={`${id}-t`}>Time</label>
                <input id={`${id}-t`} type="time" value={time} onChange={(e) => setTime(e.target.value)} />
              </div>
            </div>
            <p className="hint">In {tz.replace(/_/g, " ")} time. The time the file said is kept as well.</p>
          </fieldset>
          <ErrorBox error={error} />
          <div className="row">
            <button type="submit" className="btn btn-primary btn-sm" disabled={!typed || busy}>
              Save this time
            </button>
            {rec.needs_time_check && rec.as_read_utc && (
              <button type="button" className="btn btn-sm" disabled={busy} onClick={() => void save(null, true)}>
                This time is right
              </button>
            )}
            {rec.time_set_by_user && (
              <button type="button" className="btn btn-quiet btn-sm" disabled={busy} onClick={() => void save(null)}>
                Use the file's time again
              </button>
            )}
            <button type="button" className="btn btn-quiet btn-sm" onClick={() => setEditing(false)}>
              Cancel
            </button>
          </div>
        </form>
      )}
    </div>
  );
}
