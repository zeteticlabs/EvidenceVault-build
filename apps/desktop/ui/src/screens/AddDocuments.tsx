import { useEffect, useRef, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, Document, DocsDone, DocsProgress } from "../ipc-types.ts";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import { formatBytes, formatDate, localToUtc, plural, shortHash } from "../lib/format.ts";
import { dateSourceLabel, documentKindLabel, isOcr } from "../lib/words.ts";
import { ErrorBox, PageHead, useFocusHeading } from "../components/ui.tsx";
import { JobCard, type JobNeed } from "../components/JobCard.tsx";
import { Details } from "../components/Fold.tsx";
import { useTimeLeft } from "../lib/jobSteps.ts";
import { refreshCaseHome, screenForStep, stepAction, useCaseHome } from "../state/path.ts";

/** The heading while reading: "Reading 40 files from 1 folder", once the folders are walked. */
export function readingHeading(chosen: string[], progress: DocsProgress | null): string {
  const looksLikeFolder = (p: string) => !/\.[A-Za-z0-9]{1,8}$/.test(p.split(/[\\/]/).pop() ?? "");
  const folders = chosen.filter(looksLikeFolder).length;
  if (!progress || progress.total === 0) {
    return folders > 0 ? `Looking inside ${plural(folders, "folder")}…` : `Reading ${plural(chosen.length, "file")}`;
  }
  const files = chosen.length - folders;
  const from =
    folders === 0 ? "" : files === 0 ? ` from ${plural(folders, "folder")}` : ` from ${plural(folders, "folder")} and ${plural(files, "file")} chosen`;
  return `Reading ${plural(progress.total, "file")}${from}`;
}

/** "What it needs" on a Before card for a job that keeps the laptop busy (no keep-awake). */
export function plugInNeeds(onAcPower: boolean | null | undefined, appOpen: string): JobNeed[] {
  return [
    {
      id: "Power",
      label: "Plugged in to power",
      state: onAcPower === true ? "ok" : onAcPower === false ? "not_yet" : "unknown",
      hint: onAcPower === false ? "Plug in the charger" : null,
    },
    { id: "AppOpen", label: appOpen, state: "unknown", hint: null },
  ];
}

/** The hint for a skipped file she can fix herself. */
export function skippedFix(path: string): string | null {
  return /\.zip$/i.test(path) ? "Right-click it, choose Extract All, then add the folder." : null;
}

/** Screen 5: drop or choose files; progress over every file found; results with dates and OCR. */
export function AddDocuments() {
  const { settings, go, isMock } = useApp();
  const tz = settings.default_timezone;
  const [over, setOver] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const [edited, setEdited] = useState<Map<string, Document>>(new Map());
  /** Files and folders she chose, waiting for "Start adding them" on the Before card. */
  const [pending, setPending] = useState<string[] | null>(null);
  const [onAc, setOnAc] = useState<boolean | null>(null);
  const job = useJob("documents");
  const running = job?.running ?? false;
  const progress = job?.progress ?? null;
  const done: DocsDone | null = job && !job.running && job.done && !job.done.error ? job.done : null;
  const result: DocsDone | null = done ? { ...done, documents: done.documents.map((d) => edited.get(d.id) ?? d) } : null;
  const shownDoneRef = useRef(false);
  useFocusHeading(result ? "done" : "start");

  // A failed or stopped run shows why, once.
  useEffect(() => {
    if (job && !job.running && job.done?.error) {
      setError(job.done.error);
      clearJob("documents");
    }
    if (result) shownDoneRef.current = true;
  }, [job]);

  const start = async (paths: string[]) => {
    if (paths.length === 0 || running) return;
    setPending(null);
    setError(null);
    setEdited(new Map());
    try {
      await trackJob("documents", () => api.documentsImport(paths), { paths });
    } catch (e) {
      setError(e as ApiError);
    }
  };
  const startRef = useRef(start);
  startRef.current = start;

  useEffect(() => {
    let off: (() => void) | null = null;
    void api
      .onFileDrop((e) => {
        if (e.type === "over") setOver(true);
        else if (e.type === "leave") setOver(false);
        else {
          setOver(false);
          if (e.paths.length > 0) setPending(e.paths);
        }
      })
      .then((f) => {
        off = f;
      });
    return () => {
      off?.();
      if (shownDoneRef.current) clearJob("documents");
    };
  }, []);

  const choose = async () => {
    const paths = await api.pickFiles("Choose documents to add");
    if (paths.length > 0) setPending(paths);
  };

  // The Before card ticks "Plugged in" itself when it can tell.
  useEffect(() => {
    if (!pending) return;
    void api.powerStatus().then((p) => setOnAc(p.on_ac_power), () => setOnAc(null));
  }, [pending]);

  // In a plain browser (mock) there are no real paths; use the names under a fictional folder.
  const onDomDrop = (e: React.DragEvent) => {
    e.preventDefault();
    setOver(false);
    if (!isMock) return;
    const names = [...e.dataTransfer.files].map((f) => `/Users/example/Desktop/${f.name}`);
    if (names.length > 0) setPending(names);
  };

  const replace = (d: Document) => setEdited((m) => new Map(m).set(d.id, d));
  const chosen = job?.info.paths ?? [];
  const fraction = progress && progress.total > 0 ? progress.done / progress.total : null;
  const timeLeft = useTimeLeft(running, fraction);
  const home = useCaseHome();
  const docStep = home?.path.steps.find((s) => s.id === "Documents");
  const after = home?.path.next && home.path.next !== "Documents" && home.path.next !== "Messages" ? home.path.next : "Overnight";

  const skip = async () => {
    setError(null);
    try {
      await api.pathSkipDocuments(true);
      await refreshCaseHome();
      go(screenForStep(after));
    } catch (e) {
      setError(e as ApiError);
    }
  };

  return (
    <div className="page">
      <PageHead
        title="Add your documents"
        lede="Letters, court papers, school notices, emails or screenshots. This step is optional: skip it if you have none. Your originals are never changed."
      />

      {!running && !result && pending && (
        <JobCard
          title="Before you add them"
          phase="before"
          before={{
            willDo: [
              `Copy ${plural(pending.length, "file or folder", "files and folders")} you chose into your case file (everything inside a folder too)`,
              "Give each one a fingerprint, so anyone can check later that it wasn't changed",
              "Read the date in each file, and read text from pictures and scans on this computer",
            ],
            duration: null,
            durationNote:
              "Long scans and many pictures take longer; if reading their text can't finish now, the overnight review does it.",
            needs: plugInNeeds(onAc, "Keep this app open until it finishes"),
            willNot: ["Nothing leaves this computer.", "Your original files are never changed, moved or deleted."],
            start: { label: "Start adding them", onPress: () => void start(pending) },
            more: [{ label: "Choose different files", onPress: () => setPending(null) }],
          }}
        />
      )}

      {!running && !result && !pending && (
        <>
          <div
            className="dropzone"
            data-over={over}
            onDragOver={(e) => {
              e.preventDefault();
              setOver(true);
            }}
            onDragLeave={() => setOver(false)}
            onDrop={onDomDrop}
          >
            <p>
              <strong>Drop files or folders here</strong>
            </p>
            <p className="meta">PDF, email (.eml, .mbox), pictures and screenshots, Word (.docx), text and CSV</p>
            <div className="row row-center">
              <button className="btn btn-primary btn-lg" onClick={() => void choose()}>
                Choose files…
              </button>
              {docStep?.state === "Todo" && (home?.overview.document_count ?? 0) === 0 && (
                <button className="btn btn-lg" onClick={() => void skip()}>
                  I have no documents
                </button>
              )}
            </div>
          </div>
          {docStep?.state === "Skipped" && (
            <p className="meta">You said you have no documents. You can still add some at any time.</p>
          )}
          <Details summary="How this works">
            <p className="meta">
              Each file is copied into your case file and given a fingerprint, so anyone can check later that it wasn't changed. Dates are
              read from the file itself. Text in pictures and scans is read on this computer (reading text from pictures); if that isn't
              possible now, the overnight review does it.
            </p>
          </Details>
        </>
      )}

      <ErrorBox error={error} />

      {running && (
        <JobCard
          title={readingHeading(chosen, progress)}
          phase="running"
          running={{
            activity:
              progress && progress.total > 0
                ? `${progress.message ?? "Reading"}${progress.current ? `: ${progress.current}` : ""} (${progress.done + (progress.current ? 1 : 0)} of ${progress.total})`
                : "Starting…",
            steps: [],
            timeLeft,
            fraction,
            meanwhile: "You can go to other screens while this runs; the results wait here.",
            lockNote: null,
            warning: null,
            stop: { label: "Stop", onPress: () => cancelJob("documents"), disabled: !job?.job },
          }}
        />
      )}

      {result && (
        <JobCard
          title={result.summary && result.summary.documents_added > 0 ? `${plural(result.summary.documents_added, "document")} added` : "No new documents"}
          phase="done"
          done={{
            changes: [
              ...(result.summary && result.summary.documents_added > 0
                ? [`${plural(result.summary.documents_added, "document")} copied into your case file, each with a fingerprint`]
                : []),
              ...(result.summary && result.summary.documents_already_present > 0
                ? [`${plural(result.summary.documents_already_present, "file was", "files were")} already in this case, so they were kept once`]
                : []),
            ],
            needsYou: result.documents
              .filter((d) => d.document_date_utc === null)
              .slice(0, 3)
              .map((d) => ({
                label: `No date found in “${d.title}”: set one below`,
                onPress: () => document.getElementById(`date-${d.id}`)?.focus(),
              })),
            next: {
              label: `Next: ${stepAction(after)}`,
              onPress: () => {
                clearJob("documents");
                go(screenForStep(after));
              },
            },
            more: [
              {
                label: "See them in the timeline",
                onPress: () => {
                  clearJob("documents");
                  go("timeline");
                },
              },
              { label: "Add more documents", onPress: () => clearJob("documents") },
            ],
            extra: (
              <ul className="list">
                {result.documents.map((d) => (
                  <DocumentResult key={d.id} doc={d} tz={tz} onUpdated={replace} />
                ))}
                {result.skipped.map((s) => (
                  <li key={s.path}>
                    <div style={{ overflowWrap: "anywhere" }}>
                      <strong>{s.path.split(/[\\/]/).pop()}</strong>
                    </div>
                    <div className="text-caution">
                      {s.reason}
                      {skippedFix(s.path) ? ` ${skippedFix(s.path)}` : ""}
                    </div>
                  </li>
                ))}
              </ul>
            ),
          }}
        />
      )}
    </div>
  );
}

function DocumentResult(props: { doc: Document; tz: string; onUpdated: (d: Document) => void }) {
  const { doc, tz } = props;
  const [editing, setEditing] = useState(doc.document_date_utc === null);
  const [date, setDate] = useState("");
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const save = async () => {
    const utc = localToUtc(date, "12:00", tz);
    if (!utc) {
      setError({ code: "InvalidInput", message: "Choose a date first." });
      return;
    }
    setBusy(true);
    try {
      props.onUpdated(await api.documentSetDate(doc.id, utc));
      setEditing(false);
      setError(null);
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(false);
    }
  };
  const inputId = `date-${doc.id}`;
  return (
    <li className="stack-sm">
      <div className="row" style={{ alignItems: "baseline" }}>
        <strong style={{ overflowWrap: "anywhere" }}>{doc.title}</strong>
        <span className="pill">{documentKindLabel(doc.kind)}</span>
        {isOcr(doc.text_method) && <span className="pill">Text read from picture</span>}
        {doc.text_method === "None" && <span className="pill">No text found</span>}
      </div>
      <div className="meta">
        {doc.original_name} · {formatBytes(doc.size_bytes)}
        {doc.page_count ? ` · ${plural(doc.page_count, "page")}` : ""} · fingerprint {shortHash(doc.sha256)}
      </div>
      <div>
        {doc.document_date_utc ? (
          <span>
            Dated {formatDate(doc.document_date_utc, tz)} <span className="meta">({dateSourceLabel(doc.date_source)})</span>
          </span>
        ) : (
          <span className="text-caution">No date was found in this file.</span>
        )}
        {!editing && (
          <button
            className="btn btn-quiet btn-sm"
            onClick={() => setEditing(true)}
            aria-label={`${doc.document_date_utc ? "Change date" : "Set a date"} for ${doc.title}`}
          >
            {doc.document_date_utc ? "Change date" : "Set a date"}
          </button>
        )}
      </div>
      {editing && (
        <div className="row">
          <label htmlFor={inputId} className="sr-only">
            Date for {doc.title}
          </label>
          <input id={inputId} type="date" value={date} onChange={(e) => setDate(e.target.value)} style={{ width: "auto" }} />
          <button className="btn btn-sm" onClick={() => void save()} disabled={!date || busy}>
            Save date
          </button>
          {doc.document_date_utc && (
            <button className="btn btn-quiet btn-sm" onClick={() => setEditing(false)}>
              Cancel
            </button>
          )}
          <span className="hint">The original date stays on record; yours is shown as “set by you”.</span>
        </div>
      )}
      <ErrorBox error={error} />
    </li>
  );
}
