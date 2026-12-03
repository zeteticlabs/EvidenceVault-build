import { useEffect, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, CaseHome, VerifyReport } from "../ipc-types.ts";
import { formatCount, formatDate, formatRange, plural } from "../lib/format.ts";
import { DocIcon, PhoneIcon } from "../components/icons.tsx";
import { ErrorBox, PageHead, useFocusHeading } from "../components/ui.tsx";
import { MoreOptions } from "../components/Fold.tsx";
import { homeSentence, needsContinue, refreshCaseHome, screenForStep, setCaseHome, stepAction, useCaseHome } from "../state/path.ts";
import { trackJob, useJob } from "../state/jobs.ts";
import { verifySentence } from "./verifyWords.ts";
import { MicIcon } from "../components/RecordingPlayer.tsx";
import { namesNeededLine } from "../lib/recordings.ts";
import { openRecording } from "../state/recordingNav.ts";

/**
 * Case home (docs/OVERNIGHT.md section 1.3): the case name, one sentence about where she is, a
 * Continue card when the overnight review stopped, one big Next button, and the counts below.
 */
export function CaseHomeScreen() {
  const { go, settings, openCase } = useApp();
  const home = useCaseHome();
  const overnightJob = useJob("overnight");
  const [error, setError] = useState<ApiError | null>(null);
  const [verify, setVerify] = useState<VerifyReport | "running" | null>(null);
  const [starting, setStarting] = useState(false);
  useFocusHeading(home ? "home" : "loading");

  useEffect(() => {
    api.caseOverview().then(setCaseHome, (e: ApiError) => setError(e));
  }, []);

  const runVerify = async () => {
    setVerify("running");
    try {
      setVerify(await api.vaultVerify());
    } catch (e) {
      setError(e as ApiError);
      setVerify(null);
    }
  };

  const startOvernight = async (fresh: boolean) => {
    setStarting(true);
    setError(null);
    try {
      await trackJob("overnight", () => api.overnightStart(fresh), { fresh });
      go("overnight");
    } catch (e) {
      setError(e as ApiError);
    } finally {
      setStarting(false);
    }
  };

  // "Who is speaking?" (RECORDINGS.md 1.4): the first recording that needs her opens at its card.
  const nameVoices = async () => {
    try {
      const pending = await api.speakersPending();
      const first = pending[0];
      if (first) openRecording(go, "home", first.recording.id);
      else await refreshCaseHome();
    } catch (e) {
      setError(e as ApiError);
    }
  };

  const skipDocuments = async () => {
    try {
      await api.pathSkipDocuments(true);
      await refreshCaseHome();
    } catch (e) {
      setError(e as ApiError);
    }
  };

  if (!home) {
    return (
      <div className="page" aria-busy={!error}>
        {error ? <ErrorBox error={error} /> : <p className="meta">Loading your case…</p>}
      </div>
    );
  }

  const o = home.overview;
  const tz = settings.default_timezone;
  const docs = plural(o.document_count, "document");
  const live = overnightJob?.running ?? false;
  const run = home.overnight;
  const stopped = run !== null && needsContinue(run, live);
  const next = home.path.next;
  const nextStep = next ? home.path.steps.find((s) => s.id === next) : undefined;
  const showNext = !(stopped && next === "Overnight") && !live;
  const recs = o.recordings ?? 0;
  const awaiting = o.recordings_awaiting_names ?? 0;
  const title = settings.discreet_mode ? "Notebook" : (openCase?.case_name ?? o.case_name);

  return (
    <div className="page">
      <PageHead title={title} lede={homeSentence(home)} />
      <ErrorBox error={error} />

      {live && (
        <section className="card card-status" aria-labelledby="live-title">
          <h2 id="live-title" className="card-title">
            Your overnight review is running
          </h2>
          <p role="status">{overnightJob?.progress?.activity ?? "Getting started…"}</p>
          <div className="row">
            <button className="btn btn-primary btn-lg" onClick={() => go("overnight")}>
              See how it is going
            </button>
          </div>
        </section>
      )}

      {stopped && !live && run && (
        <section className="card card-status" aria-labelledby="continue-title">
          <h2 id="continue-title" className="card-title">
            Your overnight review stopped at step {run.stage_number} of 6 ({run.stage_label}).
          </h2>
          <p className="meta">
            {run.stop_reason ? `${run.stop_reason} ` : ""}Everything it finished is kept, so it carries on from there.
          </p>
          <div className="row">
            <button className="btn btn-primary btn-lg" onClick={() => void startOvernight(false)} disabled={starting}>
              {starting ? "Starting…" : "Continue"}
            </button>
            <MoreOptions actions={[{ label: "Start over", onPress: () => void startOvernight(true) }]} />
          </div>
        </section>
      )}

      {awaiting > 0 && !live && (
        <section className="card card-status" aria-labelledby="names-title">
          <h2 id="names-title" className="card-title">
            {namesNeededLine(awaiting)}
          </h2>
          <p className="meta">Play each voice and say who it is. It takes a minute or two for each recording.</p>
          <div className="row">
            <button className="btn btn-lg" onClick={() => void nameVoices()}>
              Name the voices
            </button>
          </div>
        </section>
      )}

      {showNext && (
        <div className="row home-next">
          <button className={`btn btn-lg${stopped ? "" : " btn-primary"}`} onClick={() => go(next ? screenForStep(next) : "timeline")}>
            {next ? `Next: ${stepAction(next)}` : "See your timeline"}
          </button>
          {next === "Documents" && (
            <button className="btn" onClick={() => void skipDocuments()}>
              I have no documents
            </button>
          )}
          <MoreOptions
            actions={[
              { label: "Bring in more messages or recordings", onPress: () => go("import") },
              {
                label: verify === "running" ? "Checking your files…" : "Confirm your files are untouched",
                onPress: () => void runVerify(),
                disabled: verify === "running",
              },
            ]}
          />
        </div>
      )}
      {showNext && nextStep?.detail && next !== "Documents" && <p className="meta home-next-note">{nextStep.detail}</p>}

      {verify === "running" && (
        <p className="meta" role="status">
          Checking every fingerprint in your case file. This takes under a minute and changes nothing.
        </p>
      )}
      {verify && verify !== "running" && (
        <div className={`msg ${verifySentence(verify).ok ? "msg-ok" : "msg-error"}`} role="status" style={{ marginTop: 16 }}>
          {verifySentence(verify).text}
        </div>
      )}

      {(o.message_count > 0 || o.document_count > 0 || recs > 0) && (
        <section className="section stack" aria-labelledby="facts-title">
          <h2 id="facts-title" style={{ marginBottom: 0 }}>
            In this case
          </h2>
          <p className="meta">
            {plural(o.message_count, "message")} with {plural(o.handle_count, "person", "people")}, {recs > 0 ? `${plural(recs, "recording")} ` : ""}and {docs},{" "}
            {formatRange(o.first_utc, o.last_utc, tz)}.
          </p>
          <dl className="stats">
            <div className="stat">
              <dt>{o.message_count === 1 ? "message" : "messages"} in {plural(o.chat_count, "conversation")}</dt>
              <dd>{formatCount(o.message_count)}</dd>
            </div>
            <div className="stat">
              <dt>{o.document_count === 1 ? "document" : "documents"}</dt>
              <dd className={o.document_count === 0 ? "stat-empty" : undefined}>{o.document_count === 0 ? "None yet" : formatCount(o.document_count)}</dd>
            </div>
            {recs > 0 && (
              <div className="stat">
                <dt>{recs === 1 ? "recording" : "recordings"}, {formatCount(o.recordings_listened ?? 0)} listened to</dt>
                <dd>{formatCount(recs)}</dd>
              </div>
            )}
            <div className="stat">
              <dt>pictures and files</dt>
              <dd>{formatCount(o.attachment_count)}</dd>
            </div>
            <div className="stat">
              <dt>exhibits made</dt>
              <dd className={home.exhibits_made === 0 ? "stat-empty" : undefined}>{home.exhibits_made === 0 ? "None yet" : formatCount(home.exhibits_made)}</dd>
            </div>
          </dl>
          <div className="stack-sm">
            <h3>Tagged</h3>
            {o.tags.length === 0 ? (
              <p className="meta">Nothing tagged yet.</p>
            ) : (
              <ul className="chips">
                {o.tags.map((t) => (
                  <li key={t.tag} className="chip">
                    {t.tag}
                    <span className="chip-count" aria-label={plural(t.count, "item")}>
                      {formatCount(t.count)}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </section>
      )}

      {o.records.length > 0 && (
        <section className="section" aria-labelledby="sources-title">
          <h2 id="sources-title">Where it came from</h2>
          {o.records.map((r) => (
            <div key={r.id} className="source-row">
              <span className="promise-icon" aria-hidden="true">
                {r.source_kind === "ImportedFiles" ? <DocIcon /> : r.source_kind === "RecordingFiles" ? <MicIcon /> : <PhoneIcon />}
              </span>
              <span>
                <span className="promise-title">{sourceWords(r.source_kind)}</span>
                <span className="meta">
                  Brought in {formatDate(r.extracted_at_utc, tz)}
                  {r.device?.device_name ? ` from ${r.device.device_name}` : ""}
                </span>
              </span>
            </div>
          ))}
        </section>
      )}
    </div>
  );
}

function sourceWords(k: CaseHome["overview"]["records"][number]["source_kind"]): string {
  if (k === "MacMessagesDb") return "Messages on this Mac";
  if (k === "RawMessagesDb") return "A messages file you chose";
  if (k === "ImportedFiles") return "Documents you added";
  if (k === "WhatsAppChatExport") return "WhatsApp chat export (weaker: it can be edited)";
  if (k === "RecordingFiles") return "Recordings you added";
  // A kind this version does not know yet is named plainly, never a crash.
  if (typeof k !== "object" || !("IosBackup" in k)) return "Something you brought in";
  return k.IosBackup.encrypted ? "iPhone backup (encrypted)" : "iPhone backup";
}
