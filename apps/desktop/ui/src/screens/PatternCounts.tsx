/**
 * Patterns, counted (docs/OVERNIGHT.md section 4.3): simple bars per month for her and each
 * other person, side by side, with the numbers written out. Counts only, no AI.
 */
import { useEffect, useMemo, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, PatternCategoryId, PatternMetrics, PatternMetricsQuery, PersonMonth } from "../ipc-types.ts";
import { hourLabel, monthShort } from "../lib/format.ts";
import { PATTERN_CATEGORIES, PATTERN_WORDS, categoryOf } from "../lib/patterns.ts";
import { ErrorBox, PageHead, radioGroupKeys, radioTabIndex, useFocusHeading } from "../components/ui.tsx";
import { SafetyBox } from "./Ask.tsx";

type Metric = "messages" | "late_night" | "bursts" | "pressure_runs" | "patterns";

/** The defaults of section 4.3 (late-night hours come from Settings). */
export const METRIC_DEFAULTS = { burst_min_messages: 5, burst_window_minutes: 10, pressure_min_run: 3 } as const;

/** Months shown before "Show every month". */
const FIRST_MONTHS = 6;

/** "Late night here means 11 PM to 5 AM." */
export function lateNightSentence(start: number, end: number): string {
  return `Late night here means ${hourLabel(start)} to ${hourLabel(end)}.`;
}

/** What one bar counts for a person in a month. */
export function metricValue(row: PersonMonth, metric: Metric, category: PatternCategoryId): { solid: number; outline: number } {
  if (metric === "patterns") return { solid: row.kept[category], outline: row.candidates[category] };
  return { solid: row[metric], outline: 0 };
}

export function PatternCounts({ onBack, safety }: { onBack: () => void; safety: boolean }) {
  const { settings, saveSettings } = useApp();
  const [metrics, setMetrics] = useState<PatternMetrics | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [metric, setMetric] = useState<Metric>("messages");
  const [category, setCategory] = useState<PatternCategoryId>("Controlling");
  const [allMonths, setAllMonths] = useState(false);
  const [editing, setEditing] = useState(false);
  const [start, setStart] = useState(settings.late_night_start_hour);
  const [end, setEnd] = useState(settings.late_night_end_hour);
  useFocusHeading("counts");

  const query: PatternMetricsQuery = useMemo(
    () => ({ late_start_hour: settings.late_night_start_hour, late_end_hour: settings.late_night_end_hour, ...METRIC_DEFAULTS }),
    [settings.late_night_start_hour, settings.late_night_end_hour],
  );
  useEffect(() => {
    let alive = true;
    api.patternsMetrics(query).then(
      (m) => alive && setMetrics(m),
      (e: ApiError) => alive && setError(e),
    );
    return () => {
      alive = false;
    };
  }, [query]);

  const saveHours = async () => {
    try {
      await saveSettings({ ...settings, late_night_start_hour: start, late_night_end_hour: end });
      setEditing(false);
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const metricWords: Record<Metric, { label: string; what: string }> = {
    messages: { label: "Messages", what: "How many messages each of you sent." },
    late_night: { label: "Late at night", what: "Messages sent late at night." },
    bursts: {
      label: "Many at once",
      what: `Times someone sent ${METRIC_DEFAULTS.burst_min_messages} or more messages within ${METRIC_DEFAULTS.burst_window_minutes} minutes.`,
    },
    pressure_runs: {
      label: "No reply yet",
      what: `Times someone sent ${METRIC_DEFAULTS.pressure_min_run} or more messages in a row before the other replied.`,
    },
    patterns: { label: "Patterns", what: categoryOf(category).description },
  };
  const order: Metric[] = ["messages", "late_night", "bursts", "pressure_runs", "patterns"];

  const months = metrics ? [...metrics.months].reverse() : [];
  const shownMonths = allMonths ? months : months.slice(0, FIRST_MONTHS);
  const rowsFor = (month: string) => metrics?.rows.filter((r) => r.month === month) ?? [];
  const max = Math.max(
    1,
    ...(metrics?.rows ?? []).map((r) => {
      const v = metricValue(r, metric, category);
      return v.solid + v.outline;
    }),
  );
  const totalMax = Math.max(
    1,
    ...(metrics?.totals ?? []).map((r) => {
      const v = metricValue(r, metric, category);
      return v.solid + v.outline;
    }),
  );
  const nameOf = (key: string) => metrics?.people.find((p) => p.key === key)?.name ?? key;

  return (
    <div className="page page-counts">
      <div className="row">
        <button className="btn btn-quiet back-btn" onClick={onBack}>
          ← Back to your review
        </button>
      </div>
      <PageHead title="Patterns, counted by month" lede="How often each of you wrote, month by month, side by side." />
      {safety && <SafetyBox />}
      <p className="meta counted-by">{PATTERN_WORDS.counted}</p>
      <ErrorBox error={error} />

      <div className="late-line">
        <span>{lateNightSentence(settings.late_night_start_hour, settings.late_night_end_hour)}</span>{" "}
        {!editing && (
          <button className="btn btn-link btn-sm" onClick={() => setEditing(true)}>
            Change
          </button>
        )}
      </div>
      {editing && (
        <div className="row late-edit">
          <label className="field-inline">
            From
            <select value={start} onChange={(e) => setStart(Number(e.target.value))}>
              {Array.from({ length: 24 }, (_, h) => (
                <option key={h} value={h}>
                  {hourLabel(h)}
                </option>
              ))}
            </select>
          </label>
          <label className="field-inline">
            to
            <select value={end} onChange={(e) => setEnd(Number(e.target.value))}>
              {Array.from({ length: 24 }, (_, h) => (
                <option key={h} value={h}>
                  {hourLabel(h)}
                </option>
              ))}
            </select>
          </label>
          <button className="btn btn-primary btn-sm" onClick={() => void saveHours()} disabled={start === end}>
            Save
          </button>
          <button className="btn btn-sm" onClick={() => setEditing(false)}>
            Cancel
          </button>
        </div>
      )}

      <div className="segmented" role="radiogroup" aria-label="What to count" onKeyDown={radioGroupKeys}>
        {order.map((m, i) => (
          <button
            key={m}
            role="radio"
            aria-checked={metric === m}
            tabIndex={radioTabIndex(metric === m, i, true)}
            className="seg-btn"
            onClick={() => setMetric(m)}
          >
            {metricWords[m].label}
          </button>
        ))}
      </div>
      {metric === "patterns" && (
        <label className="field-inline">
          Kind
          <select value={category} onChange={(e) => setCategory(e.target.value as PatternCategoryId)}>
            {PATTERN_CATEGORIES.map((c) => (
              <option key={c.id} value={c.id}>
                {c.name}
              </option>
            ))}
          </select>
        </label>
      )}
      <p className="meta">{metricWords[metric].what}</p>
      {metric === "patterns" && (
        <p className="bar-legend">
          <span className="legend-swatch legend-solid" aria-hidden="true" /> you kept
          <span className="legend-swatch legend-outline" aria-hidden="true" /> worth a look
        </p>
      )}

      {!metrics ? (
        <p className="meta" aria-busy="true">
          Counting…
        </p>
      ) : (
        <div className="bars">
          <section className="bar-month" aria-label="All months">
            <h2 className="bar-month-title">All months</h2>
            {metrics.totals.map((r) => (
              <Bar key={r.person} name={nameOf(r.person)} v={metricValue(r, metric, category)} max={totalMax} patterns={metric === "patterns"} />
            ))}
          </section>
          {shownMonths.map((m) => (
            <section key={m} className="bar-month" aria-label={monthShort(m)}>
              <h2 className="bar-month-title">{monthShort(m)}</h2>
              {rowsFor(m).map((r) => (
                <Bar key={r.person} name={nameOf(r.person)} v={metricValue(r, metric, category)} max={max} patterns={metric === "patterns"} />
              ))}
            </section>
          ))}
          {months.length > FIRST_MONTHS && (
            <button className="btn btn-quiet show-more" onClick={() => setAllMonths((x) => !x)} aria-expanded={allMonths}>
              {allMonths ? "Show fewer months" : `Show every month (${months.length})`}
            </button>
          )}
        </div>
      )}
      <p className="soft-note">{PATTERN_WORDS.people}</p>
    </div>
  );
}

function Bar({ name, v, max, patterns }: { name: string; v: { solid: number; outline: number }; max: number; patterns: boolean }) {
  const solid = (v.solid / max) * 100;
  const outline = (v.outline / max) * 100;
  const words = patterns ? `${v.solid} kept, ${v.outline} worth a look` : v.solid.toLocaleString("en-US");
  return (
    <div className="bar-row">
      <span className="bar-name">{name}</span>
      <span className="bar-track" aria-hidden="true">
        {v.solid > 0 && <span className="bar-fill" style={{ width: `${solid}%` }} />}
        {v.outline > 0 && <span className="bar-outline" style={{ width: `${outline}%` }} />}
      </span>
      <span className="bar-num">{words}</span>
    </div>
  );
}
