import { useEffect, useMemo, useRef, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, Document, ExportFileKind, ExportPreview, ExportSpec, People, TagInfo } from "../ipc-types.ts";
import { allTimeZones, formatBytes, formatCount, formatDate, localEndOfDayUtc, localToUtc, plural, revealLabel } from "../lib/format.ts";
import { DocIcon, FolderIcon } from "../components/icons.tsx";
import { EXHIBIT_TAG, chatLabel, documentKindLabel, exportStageLabel, tagName } from "../lib/words.ts";
import { PATTERN_TAGS } from "../lib/patterns.ts";
import { ErrorBox, PageHead, Steps, radioGroupKeys, useFocusHeading, useWholeNumber } from "../components/ui.tsx";
import { JobCard } from "../components/JobCard.tsx";
import { SyncedFolderDialog, syncedPick, type SyncedPick } from "../components/SyncedFolder.tsx";
import { Details } from "../components/Fold.tsx";
import { orderedSteps, stagedFraction, useTimeLeft } from "../lib/jobSteps.ts";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import type { RecordingSummary } from "../ipc-types.ts";
import { ExhibitRecordings } from "../components/ExhibitRecordings.tsx";
import { audioSizeWords, recordingsInDates } from "../lib/recordings.ts";

/** What each exported file is, in words. */
export const FILE_WORDS: Record<ExportFileKind, string> = {
  Pdf: "The exhibit",
  CustodyJson: "Where everything came from (chain-of-custody record)",
  Csv: "Spreadsheet of the messages",
  Document: "Copy of a document listed on the cover",
  DocumentCopy: "Copy of a document with the page numbers the court uses",
  ChronologyDocx: "List of events, for Word",
  ChronologyXlsx: "List of events, for Excel",
  RecordingAudio: "Copy of a recording, exactly as it came in",
  Checksums: "Fingerprints of every file above",
};

/** Nothing to make: no messages, documents or recordings match. */
export function previewEmpty(p: ExportPreview): boolean {
  return p.selected_messages + p.documents + (p.recordings ?? 0) === 0;
}

/** What an exhibit folder holds, for the cloud-folder warning. */
export const EXHIBIT_SYNC_WHAT = "The exhibit's messages, full-size pictures and lists";
/** The folder suggested when the picked one syncs to a cloud. */
export const EXHIBIT_FOLDER_NAME = "Evidence Vault exhibits";

/** Words for the private-notes choice (docs/OVERNIGHT.md section 6.2). */
export const PRIVATE_NOTES_WARNING =
  "The other side will see these notes if the list is shared with them. Include them only if your lawyer says so.";

const EXPORT_STAGES = ["Gathering", "Rendering", "Writing", "Hashing"] as const;

/** Tags worth offering: the ones on at least one item. */
export function usableTags(tags: TagInfo[]): TagInfo[] {
  return tags.filter((t) => t.count > 0);
}

/** The tags "Keep this" added in the morning review that are on at least one item. */
export function keptTags(tags: TagInfo[]): TagInfo[] {
  return usableTags(tags).filter((t) => PATTERN_TAGS.includes(t.tag));
}

/** Words beside the "print tag names" choice. */
export const TAG_NAMES_WARNING =
  "Off unless you choose it. A tag is your own label, and the court and the other side would read it next to the message. Ask your lawyer first.";

/** Adds the kept tags to what is already ticked; nothing she chose is unticked. */
export function addKeptTags(chosen: string[], tags: TagInfo[]): { chosen: string[]; added: number } {
  const kept = keptTags(tags);
  const fresh = kept.filter((t) => !chosen.includes(t.tag));
  return {
    chosen: [...chosen, ...fresh.map((t) => t.tag)],
    added: fresh.reduce((a, t) => a + t.count, 0),
  };
}

/** Where "Make an exhibit" starts: tagged items when something is tagged, else whole conversations. */
export function startingChoice(tags: TagInfo[]): { mode: "tagged" | "conversations"; chosenTags: string[] } {
  const usable = usableTags(tags);
  if (usable.length === 0) return { mode: "conversations", chosenTags: [] };
  const exhibit = usable.find((t) => t.tag === EXHIBIT_TAG);
  return { mode: "tagged", chosenTags: exhibit ? [EXHIBIT_TAG] : [] };
}

type Step = "what" | "details" | "check" | "making" | "done";
const STEP_NAMES = ["What to include", "Details", "Check", "Making", "Done"];

/** Screen 7: choose what goes in, preview counts, choose a folder, make the PDF. */
export function MakeExhibit() {
  const { settings, go } = useApp();
  const [step, setStep] = useState<Step>("what");
  const [people, setPeople] = useState<People | null>(null);
  const [tags, setTags] = useState<TagInfo[]>([]);
  const [docs, setDocs] = useState<Document[]>([]);
  const [mode, setMode] = useState<"tagged" | "conversations">("tagged");
  const [chats, setChats] = useState<string[]>([]);
  const [chosenTags, setChosenTags] = useState<string[]>([EXHIBIT_TAG]);
  const contextField = useWholeNumber(settings.context_messages, 0, 200);
  const context = contextField.value;
  const [since, setSince] = useState("");
  const [until, setUntil] = useState("");
  const [docIds, setDocIds] = useState<string[]>([]);
  const [label, setLabel] = useState("A");
  const batesField = useWholeNumber(1, 1);
  const bates = batesField.value;
  const [tz, setTz] = useState(settings.default_timezone);
  const [title, setTitle] = useState("");
  const [appendix, setAppendix] = useState(true);
  const [stamped, setStamped] = useState(true);
  const [chronDocx, setChronDocx] = useState(true);
  const [chronXlsx, setChronXlsx] = useState(true);
  const [privateNotes, setPrivateNotes] = useState(false);
  const [printTags, setPrintTags] = useState(false);
  const [keptNote, setKeptNote] = useState("");
  const [preview, setPreview] = useState<ExportPreview | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const [synced, setSynced] = useState<SyncedPick | null>(null);
  // Recordings (RECORDINGS.md 5.3): those inside the dates until she changes the list herself.
  const [recs, setRecs] = useState<RecordingSummary[]>([]);
  const [recPick, setRecPick] = useState<string[] | null>(null);
  const [includeAudio, setIncludeAudio] = useState(true);
  const [printRecTitles, setPrintRecTitles] = useState(false);
  const job = useJob("export");
  const shownDoneRef = useRef(false);
  const view: Step = job?.running ? "making" : job?.done?.result ? "done" : step;
  const result = job?.done?.result ?? null;
  const progress = job?.progress ?? null;
  const fraction = stagedFraction(EXPORT_STAGES, progress?.stage ?? null, progress?.done ?? 0, progress?.total ?? 0);
  const timeLeft = useTimeLeft(view === "making", fraction);
  // The letter of the exhibit being made (or just made), even after leaving this screen.
  const shownLabel = (view === "making" || view === "done") && job ? job.info.label : label.toUpperCase();
  useFocusHeading(view);

  // A failed or stopped run goes back to the check (or the start, if this screen was left).
  useEffect(() => {
    if (job && !job.running && job.done && !job.done.result) {
      setError(job.done.error);
      setStep((st) => (st === "check" && preview ? "check" : "what"));
      clearJob("export");
    }
    if (job && !job.running && job.done?.result) shownDoneRef.current = true;
  }, [job, preview]);

  useEffect(() => {
    api.people().then(setPeople, (e: ApiError) => setError(e));
    api.tagsList().then((t) => {
      const start = startingChoice(t);
      setTags(usableTags(t));
      setMode(start.mode);
      setChosenTags(start.chosenTags);
    }, () => undefined);
    const base = { text: null, chat_guids: [], handle_keys: [], since: null, until: null, cursor: null, direction: "Forward" as const, limit: 1000 };
    api.timeline({ ...base, kinds: ["Document"], tag: null }).then(
      (p) => setDocs(p.items.flatMap((i) => ("Document" in i ? [i.Document] : []))),
      () => undefined,
    );
    api.recordingsList().then(setRecs, () => undefined);
    api.timeline({ ...base, kinds: ["Document"], tag: EXHIBIT_TAG }).then(
      (p) => setDocIds(p.items.flatMap((i) => ("Document" in i ? [i.Document.id] : []))),
      () => undefined,
    );
    return () => {
      if (shownDoneRef.current) clearJob("export");
    };
  }, []);

  const handles = useMemo(() => new Map((people?.handles ?? []).map((h) => [h.key, h])), [people]);
  const datesBad = since && until && since > until;
  const labelOk = /^[A-Za-z0-9]{1,4}$/.test(label);

  const recIds =
    recPick ??
    (datesBad ? [] : recordingsInDates(recs, since ? localToUtc(since, null, tz) : null, until ? localEndOfDayUtc(until, tz) : null));
  const toggleRec = (id: string) => setRecPick(recIds.includes(id) ? recIds.filter((x) => x !== id) : [...recIds, id]);

  const spec = (outDir: string | null): ExportSpec => ({
    selection: {
      chat_guids: mode === "conversations" ? chats : [],
      handle_keys: [],
      since: since ? localToUtc(since, null, tz) : null,
      until: until ? localEndOfDayUtc(until, tz) : null,
      tags: mode === "tagged" ? liveTags : [],
      context: mode === "tagged" ? context : 0,
    },
    document_ids: docIds,
    exhibit_label: label.toUpperCase(),
    bates_start: bates,
    timezone: tz,
    include_image_appendix: appendix,
    title: title.trim() || null,
    out_dir: outDir,
    stamped_copies: stamped,
    chronology_docx: chronDocx,
    chronology_xlsx: chronXlsx,
    chronology_private_notes: (chronDocx || chronXlsx) && privateNotes,
    print_tag_names: printTags,
    recording_ids: recIds,
    include_recording_audio: includeAudio,
    print_recording_titles: printRecTitles,
  });

  const liveTags = chosenTags.filter((t) => tags.some((x) => x.tag === t));
  const whatReady = !datesBad && ((mode === "conversations" ? chats.length > 0 : liveTags.length > 0) || docIds.length > 0 || recIds.length > 0);

  const check = async () => {
    setBusy(true);
    setError(null);
    try {
      setPreview(await api.exportPreview(spec(null)));
      setStep("check");
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setBusy(false);
    }
  };

  const make = async (startAt?: string) => {
    const folder = await api.pickFolder("Choose where to save the exhibit", startAt);
    if (!folder) return;
    // Most new Windows laptops sync Documents and Desktop to OneDrive: say so before anything is written.
    const cloud = syncedPick(folder, EXHIBIT_FOLDER_NAME);
    if (cloud) {
      setSynced(cloud);
      return;
    }
    await makeIn(folder);
  };

  const makeIn = async (folder: string) => {
    setError(null);
    try {
      await trackJob("export", () => api.exportRun(spec(folder)), { label: label.toUpperCase() });
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const stepIndex = STEP_NAMES.indexOf(
    { what: "What to include", details: "Details", check: "Check", making: "Making", done: "Done" }[view],
  );

  return (
    <div className="page">
      <Steps steps={STEP_NAMES} current={stepIndex} />
      {view === "what" && (
        <div className="stack">
          <PageHead title="Make an exhibit" lede="Choose what goes into the PDF your lawyer will file. Every page gets the page numbers the court uses." />
          <fieldset className="stack-sm" style={{ border: 0, padding: 0, margin: 0 }}>
            <legend className="field-label" style={{ marginBottom: 8, padding: 0 }}>
              Messages
            </legend>
            <div className="options" role="radiogroup" aria-label="Which messages" onKeyDown={radioGroupKeys}>
              <button className="option" role="radio" aria-checked={mode === "tagged"} tabIndex={mode === "tagged" ? 0 : -1} onClick={() => setMode("tagged")}>
                <span className="option-body">
                  <span className="option-title">Marked and tagged messages, with context</span>
                  <span className="meta">Each one is shown with the messages around it, so nothing looks cherry-picked.</span>
                </span>
              </button>
              <button
                className="option"
                role="radio"
                aria-checked={mode === "conversations"}
                tabIndex={mode === "conversations" ? 0 : -1}
                onClick={() => setMode("conversations")}
              >
                <span className="option-body">
                  <span className="option-title">Whole conversations</span>
                  <span className="meta">Every message in the conversations you choose, optionally between two dates.</span>
                </span>
              </button>
            </div>
          </fieldset>

          {mode === "tagged" && (
            <div className="stack-sm">
              <span className="field-label">Include messages with these tags</span>
              {tags.length === 0 && (
                <p className="meta">
                  Nothing is tagged yet. Tag messages in the{" "}
                  <button type="button" className="btn-link" onClick={() => go("timeline")}>
                    timeline
                  </button>{" "}
                  first, or choose whole conversations.
                </p>
              )}
              {keptTags(tags).length > 0 && (
                <div>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => {
                      const next = addKeptTags(chosenTags, tags);
                      setChosenTags(next.chosen);
                      setKeptNote(
                        next.added > 0
                          ? `Added ${plural(next.added, "kept message")}. Your other choices stay ticked.`
                          : "Those are already ticked. Your other choices stay ticked.",
                      );
                    }}
                  >
                    Add the messages you kept from your morning review ({formatCount(keptTags(tags).reduce((a, t) => a + t.count, 0))})
                  </button>
                  <p className="meta" role="status" style={{ marginTop: 6 }}>
                    {keptNote}
                  </p>
                </div>
              )}
              {tags.length > 0 && <p className="meta">Tag names stay in your case file. They are not printed on the exhibit unless you choose that on the next page.</p>}
              {tags.length > 0 && (
                <div className="choice-grid">
                  {tags.map((t) => (
                    <label key={t.tag} className="choice">
                      <input
                        type="checkbox"
                        checked={chosenTags.includes(t.tag)}
                        onChange={() => setChosenTags((c) => (c.includes(t.tag) ? c.filter((x) => x !== t.tag) : [...c, t.tag]))}
                      />
                      <span className="choice-label">{tagName(t.tag)}</span>
                      <span className="chip-count">
                        <span aria-hidden="true">{formatCount(t.count)}</span>
                        <span className="sr-only">{plural(t.count, "item")}</span>
                      </span>
                    </label>
                  ))}
                </div>
              )}
              <div className="field field-narrow" style={{ marginTop: 12 }}>
                <label htmlFor="ctx-n">Messages of context before and after each</label>
                <input
                  id="ctx-n"
                  type="number"
                  min={0}
                  max={200}
                  value={contextField.text}
                  onChange={(e) => contextField.change(e.target.value)}
                  onBlur={() => contextField.settle()}
                  aria-invalid={contextField.message ? true : undefined}
                  aria-describedby="ctx-n-hint"
                />
                <span className={contextField.message ? "hint text-critical" : "hint"} id="ctx-n-hint">
                  {contextField.message ?? "10 is a common choice. The rule is printed on the cover page."}
                </span>
              </div>
            </div>
          )}

          {mode === "conversations" && (
            <div className="stack-sm">
              <span className="field-label">Conversations</span>
              <div className="choice-grid">
                {(people?.chats ?? []).map((c) => (
                  <label key={c.guid} className="choice">
                    <input
                      type="checkbox"
                      checked={chats.includes(c.guid)}
                      onChange={() => setChats((x) => (x.includes(c.guid) ? x.filter((y) => y !== c.guid) : [...x, c.guid]))}
                    />
                    <span className="choice-label">{chatLabel(c, handles)}</span>
                  </label>
                ))}
              </div>
            </div>
          )}

          <div className="grid-2">
            <div className="field">
              <label htmlFor="ex-since">From (optional)</label>
              <input id="ex-since" type="date" value={since} onChange={(e) => setSince(e.target.value)} />
            </div>
            <div className="field">
              <label htmlFor="ex-until">Until, included (optional)</label>
              <input id="ex-until" type="date" value={until} onChange={(e) => setUntil(e.target.value)} aria-invalid={datesBad || undefined} />
            </div>
          </div>
          {datesBad && <p className="text-critical">The “from” date is after the “until” date.</p>}

          <details className="section" open={docIds.length > 0}>
            <summary>
              <strong>Documents</strong> <span className="meta">({docIds.length} chosen)</span>
            </summary>
            <div className="stack-sm" style={{ marginTop: 10, maxHeight: 260, overflow: "auto" }}>
              {docs.length === 0 && <p className="meta">No documents in this case yet.</p>}
              {docs.map((d) => (
                <label key={d.id} className="check">
                  <input type="checkbox" checked={docIds.includes(d.id)} onChange={() => setDocIds((x) => (x.includes(d.id) ? x.filter((y) => y !== d.id) : [...x, d.id]))} />
                  <span>
                    {d.title}{" "}
                    <span className="meta">
                      · {documentKindLabel(d.kind)} · {d.document_date_utc ? formatDate(d.document_date_utc, tz) : "no date"}
                    </span>
                  </span>
                </label>
              ))}
            </div>
          </details>

          <ExhibitRecordings
            recs={recs}
            chosen={recIds}
            onToggle={toggleRec}
            includeAudio={includeAudio}
            printTitles={printRecTitles}
            onPrintTitles={setPrintRecTitles}
            onAudio={setIncludeAudio}
            tz={tz}
            onChanged={(r) => setRecs((rs) => rs.map((x) => (x.id === r.id ? r : x)))}
          />

          <ErrorBox error={error} />
          <div className="row">
            <button className="btn btn-primary btn-lg" disabled={!whatReady} onClick={() => setStep("details")} aria-describedby="what-why">
              Continue
            </button>
            <span className="hint" id="what-why">
              {!whatReady && !datesBad
                ? mode === "tagged"
                  ? "Choose at least one tag, document or recording to continue."
                  : "Choose at least one conversation, document or recording to continue."
                : ""}
            </span>
          </div>
        </div>
      )}

      {view === "details" && (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            if (labelOk) void check();
          }}
        >
          <PageHead title="Exhibit details" lede="These appear on every page. Ask your lawyer which letter and starting number to use." />
          <div className="grid-2">
            <div className="field">
              <label htmlFor="ex-label">Exhibit letter</label>
              <input id="ex-label" type="text" value={label} maxLength={4} onChange={(e) => setLabel(e.target.value)} aria-invalid={!labelOk || undefined} aria-describedby="ex-label-hint" />
              <span className={labelOk ? "hint" : "hint text-critical"} id="ex-label-hint">
                {labelOk
                  ? `Pages are numbered EX-${label.toUpperCase()}-0001 and so on.`
                  : "Type 1 to 4 letters or numbers, such as A or 12."}
              </span>
            </div>
            <div className="field">
              <label htmlFor="ex-bates">First page number</label>
              <input
                id="ex-bates"
                type="number"
                min={1}
                value={batesField.text}
                onChange={(e) => batesField.change(e.target.value)}
                onBlur={() => batesField.settle()}
                aria-invalid={batesField.message ? true : undefined}
                aria-describedby="ex-bates-hint"
              />
              <span className={batesField.message ? "hint text-critical" : "hint"} id="ex-bates-hint">
                {batesField.message ?? "Use 1 unless your lawyer says to continue from another exhibit."}
              </span>
            </div>
          </div>
          <div className="field">
            <label htmlFor="ex-tz">Time zone for every printed time</label>
            <select id="ex-tz" value={tz} onChange={(e) => setTz(e.target.value)}>
              {allTimeZones().map((z) => (
                <option key={z} value={z}>
                  {z.replace(/_/g, " ")}
                </option>
              ))}
            </select>
            <span className="hint">UTC is printed beside each time as well.</span>
          </div>
          <div className="field">
            <label htmlFor="ex-title">Title (optional)</label>
            <input id="ex-title" type="text" value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Messages about the holiday schedule" />
          </div>
          <fieldset className="stack-sm plain-fieldset">
            <legend className="field-label">Also make</legend>
            <label className="check">
              <input type="checkbox" checked={appendix} onChange={(e) => setAppendix(e.target.checked)} />
              <span>
                Full-size pictures at the end
                <span className="hint" style={{ display: "block" }}>
                  Small versions always appear beside their messages.
                </span>
              </span>
            </label>
            <label className="check">
              <input type="checkbox" checked={stamped} onChange={(e) => setStamped(e.target.checked)} />
              <span>
                Copies of your documents with the page numbers the court uses
                <span className="hint" style={{ display: "block" }}>
                  The documents you chose, each page numbered like the exhibit. The originals are kept as they are.
                </span>
              </span>
            </label>
            <label className="check">
              <input type="checkbox" checked={chronDocx} onChange={(e) => setChronDocx(e.target.checked)} />
              <span>
                A list of events for Word
                <span className="hint" style={{ display: "block" }}>
                  Date, time, who and what, one line each. Your lawyer can edit it.
                </span>
              </span>
            </label>
            <label className="check">
              <input type="checkbox" checked={chronXlsx} onChange={(e) => setChronXlsx(e.target.checked)} />
              <span>A list of events for Excel</span>
            </label>
            {(chronDocx || chronXlsx) && (
              <label className="check check-indent">
                <input type="checkbox" checked={privateNotes} onChange={(e) => setPrivateNotes(e.target.checked)} aria-describedby="notes-warn" />
                <span>
                  Include my private notes in the list
                  <span className="hint" id="notes-warn" style={{ display: "block" }}>
                    {privateNotes ? "" : "Off unless you choose it."}
                  </span>
                </span>
              </label>
            )}
            <label className="check">
              <input type="checkbox" checked={printTags} onChange={(e) => setPrintTags(e.target.checked)} aria-describedby="tags-warn" />
              <span>
                Print tag names next to each message
                <span className="hint" id="tags-warn" style={{ display: "block" }}>
                  {TAG_NAMES_WARNING}
                </span>
              </span>
            </label>
            {(chronDocx || chronXlsx) && privateNotes && (
              <div className="msg msg-warn" role="alert">
                {PRIVATE_NOTES_WARNING}
              </div>
            )}
          </fieldset>
          <ErrorBox error={error} />
          <div className="row">
            <button className="btn btn-primary btn-lg" type="submit" disabled={!labelOk || busy} aria-describedby="details-why">
              {busy ? "Counting…" : "Check what will be included"}
            </button>
            <button className="btn btn-quiet" type="button" onClick={() => setStep("what")}>
              Back
            </button>
            <span className="hint" id="details-why">
              {labelOk ? "" : "Type an exhibit letter first."}
            </span>
          </div>
        </form>
      )}

      {view === "check" && preview && (
        <div className="stack">
          <PageHead
            title={previewEmpty(preview) ? "Nothing to include yet" : `Exhibit ${label.toUpperCase()} is ready to make`}
            lede={
              previewEmpty(preview)
                ? "Nothing matches these choices. Go back and choose something to include."
                : `${plural(preview.selected_messages, "message")}${preview.context_messages ? ` plus ${plural(preview.context_messages, "message")} of context` : ""}${preview.documents ? `, ${plural(preview.documents, "document")}` : ""}${preview.recordings ? `, ${plural(preview.recordings, "recording")}` : ""}.`
            }
          />
          <dl className="facts">
            <dt>Dates</dt>
            <dd>
              {preview.first_utc && preview.last_utc ? `${formatDate(preview.first_utc, tz)} to ${formatDate(preview.last_utc, tz)}` : "None"}
            </dd>
            <dt>Left out</dt>
            <dd>
              {preview.gaps === 0
                ? "Nothing in between is skipped."
                : `${plural(preview.gaps, "place")} where messages in between are left out. Each is marked in the PDF.`}
            </dd>
            <dt>Pictures and files</dt>
            <dd>{plural(preview.attachments, "attachment")}</dd>
            {(preview.recordings ?? 0) > 0 && (
              <>
                <dt>Recordings</dt>
                <dd>
                  {plural(preview.recordings ?? 0, "recording")} with machine-made transcripts
                  {(preview.recording_audio_bytes ?? 0) > 0 ? `, and the audio files (${audioSizeWords(preview.recording_audio_bytes ?? 0)})` : ", without the audio files"}
                </dd>
              </>
            )}
            <dt>Page numbers</dt>
            <dd>
              Start at {preview.bates_prefix}
              {String(bates).padStart(4, "0")}
            </dd>
            <dt>Times shown in</dt>
            <dd>{tz.replace(/_/g, " ")} (and UTC)</dd>
          </dl>
          {preview.warnings.filter((w) => !(previewEmpty(preview) && /^Nothing matches/.test(w))).map((w) => (
            <div key={w} className="msg msg-warn">
              {w}
            </div>
          ))}
          <ErrorBox error={error} />
          <div className="row">
            <button className="btn btn-primary btn-lg" onClick={() => void make()} disabled={previewEmpty(preview)}>
              Choose a folder and make it
            </button>
            <button className="btn btn-quiet" onClick={() => setStep("details")}>
              Back
            </button>
          </div>
          {synced && (
            <SyncedFolderDialog
              pick={synced}
              what={EXHIBIT_SYNC_WHAT}
              onChooseAnother={() => {
                const startAt = synced.parent ?? undefined;
                setSynced(null);
                void make(startAt);
              }}
              onUseAnyway={() => {
                const folder = synced.folder;
                setSynced(null);
                void makeIn(folder);
              }}
              onCancel={() => setSynced(null)}
            />
          )}
        </div>
      )}

      {view === "making" && (
        <JobCard
          title={`Making Exhibit ${shownLabel}`}
          phase="running"
          level={1}
          running={{
            activity: progress
              ? `${exportStageLabel(progress.stage)}${progress.message ? `: ${progress.message}` : ""}`
              : "Starting…",
            steps: orderedSteps(EXPORT_STAGES, progress?.stage ?? null, exportStageLabel),
            timeLeft,
            fraction,
            meanwhile: "You can go to other screens while this runs. Nothing in your case is changed.",
            lockNote: null,
            warning: null,
            stop: { label: "Stop", onPress: () => cancelJob("export"), disabled: !job?.job },
          }}
        />
      )}

      {view === "done" && result && (
        <JobCard
          title={`Exhibit ${shownLabel} is saved`}
          phase="done"
          level={1}
          done={{
            changes: [
              `${plural(result.page_count, "page")}, numbered ${result.bates_first} to ${result.bates_last}`,
              `${plural(result.files.length, "file")} in the “${folderName(result.out_dir)}” folder. Give your lawyer the whole folder.`,
            ],
            needsYou: [],
            next: { label: revealLabel(), onPress: () => void api.revealInFolder(result.out_dir) },
            more: [
              {
                label: "Make another exhibit",
                onPress: () => {
                  const made = job?.info.label ?? label.toUpperCase();
                  clearJob("export");
                  shownDoneRef.current = false;
                  setPreview(null);
                  setStep("what");
                  setLabel(String.fromCharCode(Math.min(90, made.charCodeAt(0) + 1)));
                },
              },
            ],
            extra: (
              <div className="stack-sm">
                <span className="field-label">Saved in</span>
                <ol className="pathbar" aria-label={`Saved in ${result.out_dir}`}>
                  {pathParts(result.out_dir).map((part, i, all) => (
                    <li key={`${i}-${part}`} aria-hidden="true">
                      {i === all.length - 1 && <FolderIcon size={14} />} {part}
                    </li>
                  ))}
                </ol>
                <ul className="file-rows" aria-label="Files written">
                  {result.files.map((f) => (
                    <li key={f.path} className="file-row">
                      <DocIcon />
                      <span>
                        <span className="file-name">{FILE_WORDS[f.kind]}</span>
                        <span className="meta" style={{ display: "block", overflowWrap: "anywhere" }}>
                          {f.path.split(/[\\/]/).pop()}
                        </span>
                      </span>
                      <span className="meta" style={{ whiteSpace: "nowrap" }}>
                        {formatBytes(f.size_bytes)}
                      </span>
                    </li>
                  ))}
                </ul>
                <Details summary="How this works: fingerprints">
                  <p className="meta">
                    A fingerprint (SHA-256) lets anyone check later that a file wasn't changed. The PDF's own fingerprint is also kept in
                    the chain-of-custody record.
                  </p>
                  <ul className="file-hashes">
                    {result.files.map((f) => (
                      <li key={f.path}>
                        <span className="meta">{f.path.split(/[\\/]/).pop()}</span>
                        <span className="file-hash">{f.sha256}</span>
                      </li>
                    ))}
                  </ul>
                </Details>
              </div>
            ),
          }}
        />
      )}
    </div>
  );
}

/** A folder path split into its parts for the path bar: "/Users/a/Exhibit A" → ["Users", "a", "Exhibit A"]. */
function pathParts(path: string): string[] {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.length ? parts : [path];
}

/** The last part of a folder path. */
function folderName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
