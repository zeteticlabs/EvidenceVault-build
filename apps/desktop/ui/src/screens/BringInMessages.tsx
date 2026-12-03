import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, ChatExportInfo, DateOrder, FoundBackup, ImportStage, SourceSpec, ThreadSummary } from "../ipc-types.ts";
import { JobCard } from "../components/JobCard.tsx";
import { orderedSteps, stagedFraction, useTimeLeft } from "../lib/jobSteps.ts";
import { allTimeZones, formatCount, formatDate, formatPhone, isWindowsPlatform, localEndOfDayUtc, localToUtc, plural } from "../lib/format.ts";
import { CheckIcon } from "../components/icons.tsx";
import { deviceModelName, importStageLabel, serviceLabel } from "../lib/words.ts";
import { cancelJob, clearJob, trackJob, useJob } from "../state/jobs.ts";
import { filterThreads, importReducer, initialImport } from "../state/importWizard.ts";
import { ErrorBox, PageHead, SecretField, Steps, useFocusHeading } from "../components/ui.tsx";
import { Details } from "../components/Fold.tsx";
import { plugInNeeds } from "./AddDocuments.tsx";
import { screenForStep, stepAction, useCaseHome } from "../state/path.ts";
import type { SourceRecordings } from "../ipc-types.ts";
import { RecordingsCard, VoiceMemosChecklist, defaultMemoKeys } from "../components/RecordingsCard.tsx";
import { AddRecordingsJob } from "../components/RecordingJobs.tsx";
import { CONSENT_NOTE, RECORDING_EXTENSIONS, STEP1_LABEL, VOICE_MEMOS_HOW_TO, listedNotInBackup } from "../lib/recordings.ts";

/** The wizard's steps. "Password" shows only for a backup that needs one. */
export function importSteps(needsPassword: boolean): string[] {
  return needsPassword
    ? ["Choose where", "Password", "Conversations", "Bringing in", "Done"]
    : ["Choose where", "Conversations", "Bringing in", "Done"];
}
const VIEW_STEP = { source: "Choose where", password: "Password", threads: "Conversations", export: "Which name is you", progress: "Bringing in", done: "Done" } as const;
/** The steps when adding a WhatsApp chat export file. */
const EXPORT_STEPS = ["Choose where", "Which name is you", "Bringing in", "Done"];
/** The "I'm not in this chat" choice. */
const NOT_ME = "\u0000not-me";

/** The source chosen on the first step. */
type Picked = { spec: SourceSpec; label: string; encrypted: boolean; device?: FoundBackup["device"]; chosenFolder?: boolean } | "mac" | null;

/** Screen 4: the Bring in messages wizard. */
export function BringInMessages() {
  const { settings, go } = useApp();
  const [s, dispatch] = useReducer(importReducer, initialImport);
  const [picked, setPicked] = useState<Picked>(null);
  const [owned, setOwned] = useState(false);
  const [password, setPassword] = useState("");
  const [hadPassword, setHadPassword] = useState(false);
  const [exportInfo, setExportInfo] = useState<ChatExportInfo | null>(null);
  const [owner, setOwner] = useState<string | null>(null);
  const [exportTz, setExportTz] = useState("UTC");
  const [exportOrder, setExportOrder] = useState<DateOrder>("MonthFirst");
  const sessionRef = useRef<string | null>(null);
  // Voice Memos in the open backup (RECORDINGS.md 1.1): all ticked, joining the same import.
  const [memos, setMemos] = useState<SourceRecordings | null>(null);
  const [memoKeys, setMemoKeys] = useState<string[]>([]);
  // Recording files picked from the conversations part ("Add recording files").
  const [filesPicked, setFilesPicked] = useState<string[] | null>(null);
  const addJob = useJob("recordingsAdd");
  // False once this screen is gone: a source that finishes opening after that is closed at
  // once, so its decrypted copy is never left behind.
  const aliveRef = useRef(true);
  const job = useJob("import");
  const shownDoneRef = useRef(false);
  const tz = settings.default_timezone;
  const view = job?.running ? "progress" : job?.done?.summary ? "done" : exportInfo ? "export" : s.step;
  // The step after this one on her path (documents, unless they are done or skipped).
  const pathNext = useCaseHome()?.path.next ?? null;
  const nextStep = pathNext && pathNext !== "Messages" ? pathNext : "Documents";
  useFocusHeading(view);
  useEffect(() => {
    if (view === "password") setHadPassword(true);
  }, [view]);

  useEffect(() => {
    aliveRef.current = true;
    dispatch({ type: "busy" });
    api.sourcesDiscover().then(
      (sources) => dispatch({ type: "sources", sources }),
      (e: ApiError) => dispatch({ type: "error", error: e }),
    );
    return () => {
      aliveRef.current = false;
      if (sessionRef.current) void api.sourceClose(sessionRef.current).catch(() => undefined);
      sessionRef.current = null;
      // A result the person has seen here is done with; one that arrived while they were
      // elsewhere stays until they come back.
      if (shownDoneRef.current) clearJob("import");
    };
  }, []);

  // No backup yet: she is probably making one now (30 minutes to 2 hours). Look again when the
  // window comes back to the front and every 15 seconds while the list is empty, so the backup
  // shows up without her having to find a button.
  const [looking, setLooking] = useState(false);
  const lookAgain = useCallback(() => {
    setLooking(true);
    api.sourcesDiscover().then(
      (sources) => {
        if (!aliveRef.current) return;
        dispatch({ type: "sources", sources });
        setLooking(false);
      },
      () => {
        if (aliveRef.current) setLooking(false);
      },
    );
  }, [dispatch]);
  const emptyList = view === "source" && !!s.sources && s.sources.backups.length === 0 && !s.sources.backups_need_full_disk_access;
  useEffect(() => {
    if (!emptyList) return;
    const t = setInterval(lookAgain, LOOK_AGAIN_MS);
    window.addEventListener("focus", lookAgain);
    return () => {
      clearInterval(t);
      window.removeEventListener("focus", lookAgain);
    };
  }, [emptyList, lookAgain]);

  // A failed or stopped run goes back to the picker with the reason.
  useEffect(() => {
    if (job && !job.running && job.done && !job.done.summary) {
      dispatch({ type: "failed", error: job.done.error ?? { code: "Internal", message: "The import stopped." } });
      clearJob("import");
    }
    if (job && !job.running && job.done?.summary) shownDoneRef.current = true;
  }, [job]);

  const open = async (spec: SourceSpec, label: string, pw: string | null) => {
    dispatch({ type: "choose", spec, label });
    try {
      const session = await api.sourceOpen(spec, pw);
      if (!aliveRef.current) {
        void api.sourceClose(session.session).catch(() => undefined);
        return;
      }
      sessionRef.current = session.session;
      setPassword("");
      dispatch({ type: "opened", session });
      setMemos(null);
      setMemoKeys([]);
      const threads = await api.sourceThreads(session.session);
      if (aliveRef.current) dispatch({ type: "threads", threads });
      // A backup's Voice Memos (Messages on this Mac has none).
      if (spec !== "MacMessages") {
        const found = await api.sourceRecordings(session.session).catch(() => ({ found: [], listed_not_in_backup: 0, empty_note: null }));
        if (aliveRef.current) {
          setMemos(found);
          setMemoKeys(defaultMemoKeys(found));
        }
      }
    } catch (e) {
      if (!aliveRef.current) return;
      const err = e as ApiError;
      if (err.code === "PasswordRequired") dispatch({ type: "need-password" });
      else dispatch({ type: "error", error: err });
    }
  };

  const continueFromSource = () => {
    if (picked === "mac") void open("MacMessages", "Messages on this Mac", null);
    else if (picked) {
      if (picked.encrypted) {
        dispatch({ type: "choose", spec: picked.spec, label: picked.label });
        dispatch({ type: "need-password" });
      } else void open(picked.spec, picked.label, null);
    }
  };

  // A chosen folder is picked like a found backup, so it gets the same "my own iPhone" check.
  const chooseFolder = async () => {
    const path = await api.pickFolder("Choose a backup folder");
    if (path) {
      setPicked({ spec: { Backup: { path } }, label: path.split(/[\\/]/).pop() ?? "Chosen backup", encrypted: false, chosenFolder: true });
      setOwned(false);
    }
  };

  // A WhatsApp "Export chat" file: read what it holds, then ask which name is hers.
  const chooseExport = async () => {
    const path = await api.pickFile("Choose a WhatsApp chat export", "WhatsApp chat export", ["zip", "txt"]);
    if (!path) return;
    dispatch({ type: "busy" });
    try {
      const info = await api.chatExportPreview(path);
      if (!aliveRef.current) return;
      setOwner(null);
      setExportTz(info.time_zone);
      setExportOrder(info.preview.date_order);
      setExportInfo(info);
      dispatch({ type: "back-to-idle" });
    } catch (e) {
      if (aliveRef.current) dispatch({ type: "error", error: e as ApiError });
    }
  };

  const startExport = async () => {
    if (!exportInfo || owner === null) return;
    const info = exportInfo;
    dispatch({ type: "busy" });
    try {
      await trackJob("import", () => api.chatExportImport(info.path, owner === NOT_ME ? null : owner, exportTz, exportOrder), {
        label: `the WhatsApp chat export “${info.file_name}”`,
      });
      dispatch({ type: "back-to-idle" });
    } catch (e) {
      dispatch({ type: "error", error: e as ApiError });
    }
  };

  const start = async () => {
    if (!s.session) return;
    const session = s.session;
    dispatch({ type: "busy" });
    try {
      await trackJob(
        "import",
        () =>
          api.importStart(session.session, {
            chat_guids: s.chosen,
            handle_keys: [],
            since: s.since ? localToUtc(s.since, null, tz) : null,
            until: s.until ? localEndOfDayUtc(s.until, tz) : null,
            ...(memoKeys.length > 0 ? { recordings: memoKeys } : {}),
          }),
        { label: session.label, memos: memoKeys.length },
      );
      dispatch({ type: "back-to-idle" });
    } catch (e) {
      dispatch({ type: "error", error: e as ApiError });
    }
  };

  // A backup is known to need a password once it is picked as encrypted or asks for one.
  const needsPassword = view === "password" || hadPassword || (picked !== null && picked !== "mac" && picked.encrypted);
  const stepNames = exportInfo ? EXPORT_STEPS : importSteps(needsPassword);
  const stepIndex = stepNames.indexOf(VIEW_STEP[view]);
  const summary = job?.done?.summary ?? null;
  const progress = job?.progress ?? null;
  // A WhatsApp file has no contacts or attachments to copy.
  const stageOrder: ImportStage[] = /WhatsApp chat export/.test(job?.info.label ?? "")
    ? ["Opening", "ReadingMessages", "Saving", "Checking"]
    : (job?.info.memos ?? 0) > 0
      ? ["Opening", "ReadingContacts", "ReadingMessages", "CopyingAttachments", "CopyingRecordings", "Saving", "Checking"]
      : ["Opening", "ReadingContacts", "ReadingMessages", "CopyingAttachments", "Saving", "Checking"];
  const recDone = job?.done?.recordings ?? null;
  const onlyRecordings =
    !!summary && summary.messages_added === 0 && summary.messages_already_present === 0 && (recDone?.added ?? 0) + (recDone?.already_present ?? 0) > 0;
  const pickRecordingFiles = async () => {
    const paths = await api.pickFiles("Choose recordings", { name: "Recordings", extensions: [...RECORDING_EXTENSIONS] });
    if (paths.length > 0) setFilesPicked(paths);
  };
  const fraction = stagedFraction(stageOrder, progress?.stage ?? null, progress?.done ?? 0, progress?.total ?? 0);
  const timeLeft = useTimeLeft(view === "progress", fraction);

  return (
    <div className="page">
      {/* "Part" (not "Step"): these are the parts of step 1 on her path in the sidebar. */}
      <Steps steps={stepNames} current={stepIndex} word="Part" />
      {view === "source" && (
        <SourceStep
          sources={s.sources}
          busy={s.busy}
          error={s.error}
          picked={picked}
          setPicked={(p) => {
            setPicked(p);
            setOwned(false);
            setHadPassword(false);
          }}
          owned={owned}
          setOwned={setOwned}
          onContinue={continueFromSource}
          onChooseFolder={() => void chooseFolder()}
          onChooseExport={() => void chooseExport()}
          onLookAgain={lookAgain}
          looking={looking}
          tz={tz}
        />
      )}
      {view === "export" && exportInfo && (
        <ExportStep
          info={exportInfo}
          owner={owner}
          setOwner={setOwner}
          tz={exportTz}
          setTz={setExportTz}
          order={exportOrder}
          setOrder={setExportOrder}
          busy={s.busy}
          error={s.error}
          onStart={() => void startExport()}
          onBack={() => {
            setExportInfo(null);
            setOwner(null);
            dispatch({ type: "back-to-idle" });
          }}
        />
      )}
      {view === "password" && (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            if (s.spec && password) void open(s.spec, s.specLabel, password);
          }}
        >
          <PageHead
            title="Enter the backup password"
            lede={`${s.specLabel} is an encrypted backup. Its password is needed to read the messages inside.`}
          />
          <SecretField
            label="Backup password"
            value={password}
            onChange={setPassword}
            autoFocus
            invalid={s.error?.code === "WrongPassword"}
            hint={`This is the password you chose when you turned on “Encrypt local backup” in ${isWindowsPlatform() ? "Apple Devices or iTunes" : "Finder"}. It's not your iPhone passcode. It's used only to read this backup and is never saved.`}
          />
          <Details summary="Forgot the backup password?">
            <div className="stack-sm">
              <p>Nobody can recover it, but you can remove it and make a new backup:</p>
              <ol style={{ margin: 0, paddingLeft: 20 }}>
                <li>On your iPhone, open Settings, then General, then Transfer or Reset iPhone, then Reset.</li>
                <li>Tap Reset All Settings. This removes the backup password. Your messages and photos are not deleted; settings like Wi-Fi networks and privacy choices go back to their defaults.</li>
                <li>Make a new encrypted backup with a password you write down, then come back here and choose it.</li>
              </ol>
            </div>
          </Details>
          <ErrorBox error={s.error} />
          {s.busy && <p className="meta" role="status">Opening the backup… this can take up to a minute.</p>}
          <div className="row">
            <button className="btn btn-primary btn-lg" type="submit" disabled={!password || s.busy}>
              Open backup
            </button>
            <button className="btn btn-quiet" type="button" onClick={() => dispatch({ type: "back" })}>
              Back
            </button>
          </div>
        </form>
      )}
      {view === "threads" && (
        <ThreadsStep
          threads={s.threads}
          chosen={s.chosen}
          search={s.search}
          since={s.since}
          until={s.until}
          busy={s.busy}
          error={s.error}
          label={s.session?.label ?? s.specLabel}
          whatsapp={s.session?.whatsapp ?? []}
          tz={tz}
          onToggle={(chat) => dispatch({ type: "toggle", chat })}
          onToggleAll={(chats, on) => dispatch({ type: "toggle-all", chats, on })}
          onSearch={(text) => dispatch({ type: "search", text })}
          onDates={(since, until) => dispatch({ type: "dates", since, until })}
          onStart={() => void start()}
          onBack={() => {
            if (sessionRef.current) void api.sourceClose(sessionRef.current).catch(() => undefined);
            sessionRef.current = null;
            dispatch({ type: "back" });
          }}
          memos={s.spec === "MacMessages" ? undefined : memos}
          memoKeys={memoKeys}
          onMemoToggle={(k) => setMemoKeys((ks) => (ks.includes(k) ? ks.filter((x) => x !== k) : [...ks, k]))}
          onMemoToggleAll={(on) => setMemoKeys(on ? defaultMemoKeys(memos) : [])}
          onAddFiles={() => void pickRecordingFiles()}
        />
      )}
      {view === "threads" && (filesPicked || addJob) && (
        <AddRecordingsJob picked={addJob ? null : filesPicked} onCancelPick={() => setFilesPicked(null)} onAddMore={() => void pickRecordingFiles()} back="import" />
      )}
      {view === "progress" && (
        <JobCard
          title="Bringing in your messages"
          phase="running"
          level={1}
          running={{
            activity: progress
              ? `${importStageLabel(progress.stage)}${progress.total > 1 ? `: ${formatCount(progress.done)} of ${formatCount(progress.total)}` : ""}`
              : `Opening ${job?.info.label ?? "your backup"}…`,
            steps: orderedSteps(stageOrder, progress?.stage ?? null, importStageLabel),
            timeLeft,
            fraction,
            meanwhile: `You can go to other screens while this runs; its result waits here. ${exportInfo ? "The file" : "Your backup"} is only read, never changed.`,
            lockNote: null,
            warning: null,
            stop: { label: "Stop", onPress: () => cancelJob("import"), disabled: !job?.job },
          }}
        />
      )}
      {view === "done" && summary && (
        <JobCard
          title={onlyRecordings ? "Your recordings are in" : "Your messages are in"}
          phase="done"
          level={1}
          done={{
            changes: [
              ...(recDone && (recDone.added > 0 || recDone.already_present > 0)
                ? [
                    `${plural(recDone.added, "recording")} came in from Voice Memos${recDone.already_present > 0 ? ` (${recDone.already_present} ${recDone.already_present === 1 ? "was" : "were"} already in your case)` : ""}`,
                  ]
                : []),
              // A Voice Memos only import has no message lines.
              ...(onlyRecordings
                ? []
                : [
                    summary.messages_added > 0
                      ? `${plural(summary.messages_added, "message")} came in, with ${plural(summary.attachments_added, "picture or file", "pictures and files")}`
                      : "Nothing new came in: every message chosen was already in this case",
                    ...(summary.messages_already_present > 0
                      ? [`${plural(summary.messages_already_present, "message")} were already in the case (kept once, not doubled)`]
                      : []),
                    summary.attachments_missing === 0
                      ? "Every picture and file listed was found"
                      : `${plural(summary.attachments_missing, "picture or file", "pictures and files")} were listed but weren't in the backup. Exhibits say so where each one belongs.`,
                  ]),
            ],
            needsYou: [],
            next: {
              label: `Next: ${stepAction(nextStep)}`,
              onPress: () => {
                clearJob("import");
                go(screenForStep(nextStep));
              },
            },
            more: [
              {
                label: "See your timeline",
                onPress: () => {
                  clearJob("import");
                  go("timeline");
                },
              },
              {
                label: "Bring in more messages",
                onPress: () => {
                  clearJob("import");
                  shownDoneRef.current = false;
                },
              },
            ],
            extra: (
              <>
                {recDone && recDone.listed_not_in_backup > 0 && (
                  <div className="stack-sm">
                    <p className="meta">
                      {listedNotInBackup(recDone.listed_not_in_backup, "Everything else came in.").what}{" "}
                      {listedNotInBackup(recDone.listed_not_in_backup, "Everything else came in.").safe}
                    </p>
                    <div>
                      <button type="button" className="btn btn-sm" onClick={() => void pickRecordingFiles()}>
                        Add recording files
                      </button>
                    </div>
                    <Details summary="How to get them from your iPhone">
                      <ol className="plain-ol">
                        {VOICE_MEMOS_HOW_TO.map((t) => (
                          <li key={t}>{t}</li>
                        ))}
                      </ol>
                    </Details>
                  </div>
                )}
                {recDone && recDone.added > 0 && (
                  <p className="meta">They will be listened to in the overnight review, or open one from your timeline.</p>
                )}
                {recDone && recDone.added > 0 && <p className="consent-note">{CONSENT_NOTE}</p>}
                {summary.hash_mismatches > 0 && (
                  <p className="msg msg-warn">{plural(summary.hash_mismatches, "file")} didn't match their fingerprint and were not stored.</p>
                )}
                {summary.notes.length > 0 && (
                  <ul className="list" aria-label="Notes from this import">
                    {summary.notes.map((n) => (
                      <li key={n} className="meta">
                        {n}
                      </li>
                    ))}
                  </ul>
                )}
              </>
            ),
          }}
        />
      )}
    </div>
  );
}

function backupLabel(b: FoundBackup, tz: string): string {
  const name = b.device.device_name ?? "iPhone";
  return b.last_backup_utc ? `${name}, backed up ${formatDate(b.last_backup_utc, tz)}` : name;
}

/** How often the empty list is read again while she makes a backup. */
const LOOK_AGAIN_MS = 15_000;

/** Under the empty list of backups (Round 2: say that it keeps looking). */
export const NO_BACKUP_WORDS =
  "No iPhone backups were found on this computer yet. You can make one; the steps are below. When it finishes, come back to this window: the app looks again by itself.";

function SourceStep(props: {
  sources: import("../ipc-types.ts").DiscoveredSources | null;
  busy: boolean;
  error: ApiError | null;
  picked: Picked;
  setPicked: (p: Picked) => void;
  owned: boolean;
  setOwned: (on: boolean) => void;
  onContinue: () => void;
  onChooseFolder: () => void;
  onChooseExport: () => void;
  onLookAgain: () => void;
  looking: boolean;
  tz: string;
}) {
  const { sources, picked, tz } = props;
  const mac = sources?.mac_messages;
  const blocked = sources?.backups_need_full_disk_access ?? false;
  const noBackups = !!sources && sources.backups.length === 0;
  return (
    <div className="stack">
      <PageHead
        title={STEP1_LABEL}
        lede="Choose where your messages are. A backup of your iPhone on this computer works best. Recordings are further down."
      />
      {!sources && props.busy && <p className="meta" role="status">Looking for iPhone backups on this computer…</p>}
      {sources && (
        <div className="options" role="group" aria-label="Where your messages are">
          {sources.backups.map((b) => {
            const label = backupLabel(b, tz);
            const on = picked !== null && picked !== "mac" && "Backup" in (picked.spec as object) && (picked.spec as { Backup: { path: string } }).Backup.path === b.path;
            return (
              <button
                key={b.path}
                className="option"
                aria-pressed={on}
                onClick={() => props.setPicked({ spec: { Backup: { path: b.path } }, label, encrypted: b.encrypted, device: b.device })}
              >
                <span className="glyph" aria-hidden="true"><PhoneIcon /></span>
                <span className="option-body">
                  <span className="option-title">{label}</span>
                  <span className="meta">
                    {[deviceModelName(b.device.product_type), b.device.ios_version ? `iOS ${b.device.ios_version}` : null].filter(Boolean).join(" · ")}
                  </span>
                  {b.problem && <span className="text-caution">{b.problem}</span>}
                </span>
                <span className="spacer" />
                {b.encrypted ? (
                  <span className="option-aside">
                    <span className="pill badge-good">
                      <CheckIcon size={12} /> Encrypted
                    </span>
                  </span>
                ) : (
                  <span className="option-aside">
                    <span className="pill">Not encrypted</span>
                    <span className="badge-note">Holds fewer details</span>
                  </span>
                )}
              </button>
            );
          })}
          {mac && mac.state !== "NotFound" && (
            <button className="option" aria-pressed={picked === "mac"} onClick={() => props.setPicked("mac")}>
              <span className="glyph" aria-hidden="true"><LaptopIcon /></span>
              <span className="option-body">
                <span className="option-title">Messages on this Mac</span>
                <span className="meta">
                  {mac.state === "Readable" ? "Ready to read" : "Needs permission first (Full Disk Access)"}
                </span>
              </span>
            </button>
          )}
          {picked !== null && picked !== "mac" && picked.chosenFolder && (
            <button className="option" aria-pressed={true} onClick={() => undefined}>
              <span className="glyph" aria-hidden="true"><PhoneIcon /></span>
              <span className="option-body">
                <span className="option-title">{picked.label}</span>
                <span className="meta">A backup folder you chose</span>
              </span>
            </button>
          )}
          {noBackups && !blocked && (
            <div className="stack-sm">
              <p className="meta">{NO_BACKUP_WORDS}</p>
              <div className="row">
                <button className="btn" onClick={props.onLookAgain} disabled={props.looking}>
                  Look for my backup again
                </button>
                <span className="meta" role="status">
                  {props.looking ? "Looking for iPhone backups…" : ""}
                </span>
              </div>
            </div>
          )}
        </div>
      )}
      {blocked && sources && (
        <div className="msg msg-warn" role="status">
          <strong>Your Mac needs to allow this first.</strong> macOS keeps iPhone backups private, so the app can't see
          whether you have any until you allow it:
          <ol style={{ margin: "8px 0 0", paddingLeft: 20 }}>
            {sources.backup_help_steps.map((h) => (
              <li key={h}>{h}</li>
            ))}
          </ol>
        </div>
      )}
      {picked === "mac" && mac && mac.state === "NeedsFullDiskAccess" && (
        <div className="msg msg-warn">
          <strong>Your Mac needs to allow this first.</strong>
          <ol style={{ margin: "8px 0 0", paddingLeft: 20 }}>
            {mac.help_steps.map((h) => (
              <li key={h}>{h}</li>
            ))}
          </ol>
        </div>
      )}
      {picked !== null && (
        <label className="check">
          <input type="checkbox" checked={props.owned} onChange={(e) => props.setOwned(e.target.checked)} />
          <span>
            {picked === "mac" ? "These are my own messages, on my own account on this Mac." : "This is a backup of my own iPhone, and I'm allowed to use it."}
            {picked !== "mac" && picked.device && (
              <span className="check-detail">{ownershipDetails(picked.device)}</span>
            )}
          </span>
        </label>
      )}
      <ErrorBox error={props.error} />
      <div className="row">
        <button className="btn btn-primary btn-lg" onClick={props.onContinue} disabled={!picked || !props.owned || props.busy}>
          Continue
        </button>
        <button className="btn btn-quiet" onClick={props.onChooseFolder}>
          Choose a backup folder…
        </button>
      </div>
      <RecordingsCard />
      <section className="section stack-sm" aria-labelledby="wa-export-h">
        <h2 id="wa-export-h" className="field-label">WhatsApp</h2>
        <p className="meta">
          If WhatsApp is on your iPhone, its chats come in with the backup above: they're listed next to your Messages
          conversations. If you only have a chat WhatsApp exported (a .zip or .txt file), you can add that file instead.
        </p>
        <div>
          <button className="btn" onClick={props.onChooseExport} disabled={props.busy}>
            Add a WhatsApp chat export…
          </button>
        </div>
      </section>
      <details className="section" open={noBackups && !blocked}>
        <summary>
          <strong>How to make an encrypted backup of your iPhone</strong>
        </summary>
        <div className="stack-sm" style={{ marginTop: 12 }}>
          <p>An encrypted backup includes more of your messages' details. It stays on this computer.</p>
          {isWindowsPlatform() ? (
            <ol style={{ margin: 0, paddingLeft: 20 }}>
              <li>Open the Apple Devices app. If you don't have it, get it free from the Microsoft Store (iTunes also works).</li>
              <li>Connect your iPhone to this computer with a cable and unlock it. If your iPhone asks “Trust This Computer?”, tap Trust and enter your passcode.</li>
              <li>Click your iPhone in Apple Devices, then General (in iTunes, click the phone icon, then Summary).</li>
              <li>Choose “Back up all of the data on your iPhone to this computer”.</li>
              <li>Tick “Encrypt local backup” and choose a backup password. Write it down.</li>
              <li>Click “Back Up Now” and wait until it finishes, then come back here.</li>
            </ol>
          ) : (
            <ol style={{ margin: 0, paddingLeft: 20 }}>
              <li>Connect your iPhone to this computer with a cable and unlock it.</li>
              <li>Open Finder and click your iPhone in the sidebar.</li>
              <li>Choose “Back up all of the data on your iPhone to this computer”.</li>
              <li>Tick “Encrypt local backup” and choose a backup password. Write it down.</li>
              <li>Click “Back Up Now” and wait until it finishes, then come back here.</li>
            </ol>
          )}
          {isWindowsPlatform() && (
            <p className="meta">
              Windows keeps the backup in your user folder, under Apple\MobileSync\Backup (Apple Devices or Microsoft Store iTunes) or AppData\Roaming\Apple Computer\MobileSync\Backup (iTunes from Apple's website). This app looks in both.
            </p>
          )}
          <p className="meta">
            The backup needs about as much free space on this computer as your iPhone uses (on the iPhone: Settings, General, iPhone
            Storage), and it can take 30 minutes to 2 hours. Keep the iPhone connected until it finishes.
          </p>
          <p className="meta">If you forget the backup password, Apple can't recover it, and neither can this app.</p>
        </div>
      </details>
    </div>
  );
}

/** "Alex's iPhone · +1 (555) 555-0100 · ID ending 801E": what lets a person recognise their own phone. */
export function ownershipDetails(d: FoundBackup["device"]): string {
  return [
    d.device_name,
    deviceModelName(d.product_type),
    d.phone_number ? formatPhone(d.phone_number) : null,
    d.udid ? `ID ending ${d.udid.slice(-4)}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
}

function ThreadsStep(props: {
  threads: ThreadSummary[];
  chosen: string[];
  search: string;
  since: string;
  until: string;
  busy: boolean;
  error: ApiError | null;
  label: string;
  /** WhatsApp apps in this source; their chats are in `threads` too. */
  whatsapp: string[];
  tz: string;
  onToggle: (chat: string) => void;
  onToggleAll: (chats: string[], on: boolean) => void;
  onSearch: (t: string) => void;
  onDates: (since: string, until: string) => void;
  onStart: () => void;
  onBack: () => void;
  /** Voice Memos in this backup (undefined: not a backup, null: still looking). */
  memos?: SourceRecordings | null;
  memoKeys: string[];
  onMemoToggle: (key: string) => void;
  onMemoToggleAll: (on: boolean) => void;
  onAddFiles: () => void;
}) {
  const [only, setOnly] = useState<"all" | "messages" | "whatsapp">("all");
  // The Before card (GUIDED-FLOW section 3) between choosing and starting.
  const [confirming, setConfirming] = useState(false);
  const [onAc, setOnAc] = useState<boolean | null>(null);
  useEffect(() => {
    if (!confirming) return;
    void api.powerStatus().then((p) => setOnAc(p.on_ac_power), () => setOnAc(null));
  }, [confirming]);
  const waCount = props.threads.filter((t) => t.service === "WhatsApp").length;
  const msgCount = props.threads.length - waCount;
  const both = waCount > 0 && msgCount > 0;
  const shown = filterThreads(props.threads, props.search).filter(
    (t) => !both || only === "all" || (only === "whatsapp") === (t.service === "WhatsApp"),
  );
  const allShownOn = shown.length > 0 && shown.every((t) => props.chosen.includes(t.chat_guid));
  const chosenCount = props.threads.filter((t) => props.chosen.includes(t.chat_guid)).reduce((n, t) => n + t.message_count, 0);
  const datesBad = props.since && props.until && props.since > props.until;
  const memoCount = props.memos ? props.memoKeys.length : 0;
  const nothing = props.chosen.length === 0 && memoCount === 0;
  if (confirming) {
    return (
      <div className="stack">
        <JobCard
          title="Before you bring them in"
          phase="before"
          level={1}
          before={{
            willDo: [
              ...(props.chosen.length > 0
                ? [
                    `Copy ${formatCount(chosenCount)} messages from ${plural(props.chosen.length, "conversation")} into your case file`,
                    "Copy their pictures, videos and voice notes, each with a fingerprint",
                  ]
                : []),
              ...(memoCount > 0 ? [`Copy ${plural(memoCount, "Voice Memos recording")}, each exactly as it is, with a fingerprint`] : []),
            ],
            duration: null,
            durationNote: "Many pictures and videos can make it take up to an hour.",
            needs: plugInNeeds(onAc, "Keep this app open until it finishes"),
            willNot: ["Nothing leaves this computer.", `${props.label} is only read, never changed or deleted.`],
            start: { label: "Start bringing them in", onPress: props.onStart, disabled: props.busy },
            more: [{ label: "Change the conversations", onPress: () => setConfirming(false) }],
          }}
        />
        <ErrorBox error={props.error} />
      </div>
    );
  }
  return (
    <div className="stack">
      <PageHead
        title="Choose the conversations"
        lede={`Tick the people or group chats that matter to your case${props.whatsapp.length > 0 ? ", from Messages and WhatsApp" : ""}. Only these are copied from ${props.label}.`}
      />
      {both && (
        <div>
        <div className="segmented" role="group" aria-label="Which conversations to show">
          {(
            [
              ["all", `All (${props.threads.length})`],
              ["messages", `Messages (${msgCount})`],
              ["whatsapp", `WhatsApp (${waCount})`],
            ] as const
          ).map(([key, text]) => (
            <button key={key} type="button" aria-pressed={only === key} onClick={() => setOnly(key)}>
              {text}
            </button>
          ))}
        </div>
        </div>
      )}
      <div className="row" style={{ flexWrap: "nowrap" }}>
        <div className="field" style={{ flex: 1 }}>
          <label htmlFor="thread-search">Search by name, number or email</label>
          <input id="thread-search" type="search" value={props.search} onChange={(e) => props.onSearch(e.target.value)} />
        </div>
      </div>
      {props.busy && props.threads.length === 0 && <p className="meta" role="status">Reading the list of conversations…</p>}
      {props.threads.length > 0 && (
        <>
          <label className="check">
            <input type="checkbox" checked={allShownOn} onChange={(e) => props.onToggleAll(shown.map((t) => t.chat_guid), e.target.checked)} />
            <span>Select all {props.search ? "shown" : ""} ({shown.length})</span>
          </label>
          <ul className="thread-list" aria-label="Conversations, most messages first">
            {shown.map((t) => {
              const names = t.display_name ?? t.participants.map((p) => p.display_name ?? formatPhone(p.raw)).join(", ");
              const raws = t.participants.map((p) => formatPhone(p.raw)).join(", ");
              // A number with no contact name is already the title; say it once.
              const idLine = raws === names ? null : raws;
              const id = `thread-${t.chat_guid}`;
              return (
                <li key={t.chat_guid}>
                  <label className="thread" htmlFor={id}>
                    <input id={id} type="checkbox" checked={props.chosen.includes(t.chat_guid)} onChange={() => props.onToggle(t.chat_guid)} />
                    <span className="option-body">
                      <span className="option-title">
                        {names || "Unnamed conversation"}
                        {t.service === "WhatsApp" && (
                          <>
                            {" "}
                            <span className="pill badge-good">{t.chat_guid.startsWith("whatsapp:business:") ? "WhatsApp Business" : "WhatsApp"}</span>
                          </>
                        )}
                      </span>
                      <span className="meta truncate" title={idLine ?? undefined}>
                        {[t.is_group ? `Group of ${t.participants.length}` : null, idLine, t.service === "WhatsApp" ? null : serviceLabel(t.service)]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                      <span className="meta">
                        {t.first_utc && t.last_utc ? `${formatDate(t.first_utc, props.tz)} to ${formatDate(t.last_utc, props.tz)}` : "No dates"}
                      </span>
                    </span>
                    <span className="thread-count">
                      <strong>{formatCount(t.message_count)}</strong>
                      <span className="meta"> messages</span>
                    </span>
                  </label>
                </li>
              );
            })}
            {shown.length === 0 && <li className="meta" style={{ padding: 12 }}>No conversations match “{props.search}”.</li>}
          </ul>
        </>
      )}
      <fieldset className="stack-sm" style={{ border: 0, padding: 0, margin: 0 }}>
        <legend className="field-label">Dates (optional)</legend>
        <div className="grid-2">
          <div className="field">
            <label htmlFor="since">From</label>
            <input id="since" type="date" value={props.since} onChange={(e) => props.onDates(e.target.value, props.until)} />
          </div>
          <div className="field">
            <label htmlFor="until">Until (included)</label>
            <input id="until" type="date" value={props.until} onChange={(e) => props.onDates(props.since, e.target.value)} aria-invalid={datesBad || undefined} />
          </div>
        </div>
        <p className="hint">Leave both empty to bring in every message from these conversations. Dates are in {props.tz.replace(/_/g, " ")} time.</p>
        {datesBad && <p className="text-critical">The “from” date is after the “until” date.</p>}
      </fieldset>
      {props.memos !== undefined && (
        <VoiceMemosChecklist
          found={props.memos}
          chosen={props.memoKeys}
          tz={props.tz}
          onToggle={props.onMemoToggle}
          onToggleAll={props.onMemoToggleAll}
          onAddFiles={props.onAddFiles}
        />
      )}
      <ErrorBox error={props.error} />
      <div className="row">
        <button className="btn btn-primary btn-lg" onClick={() => setConfirming(true)} disabled={nothing || props.busy || !!datesBad}>
          {bringInLabel(props.chosen.length, chosenCount, memoCount)}
        </button>
        <button className="btn btn-quiet" onClick={props.onBack}>
          Back
        </button>
      </div>
    </div>
  );
}

/** The start button of the conversations part: conversations, Voice Memos, or both. */
export function bringInLabel(chats: number, messages: number, memos: number): string {
  if (chats === 0 && memos === 0) return "Choose at least one conversation or recording";
  const parts = [
    chats > 0 ? `${plural(chats, "conversation")} (${formatCount(messages)} messages)` : null,
    memos > 0 ? plural(memos, "recording") : null,
  ].filter(Boolean);
  return `Bring in ${parts.join(" and ")}`;
}

/** "Which name is you?" for a WhatsApp chat export, with the weaker-evidence note first. */
function ExportStep(props: {
  info: ChatExportInfo;
  owner: string | null;
  setOwner: (name: string) => void;
  tz: string;
  setTz: (tz: string) => void;
  order: DateOrder;
  setOrder: (order: DateOrder) => void;
  busy: boolean;
  error: ApiError | null;
  onStart: () => void;
  onBack: () => void;
}) {
  const p = props.info.preview;
  const day = (local: string | null) => (local ? formatDate(`${local.slice(0, 19)}Z`, "UTC") : null);
  // The first and last dates were read in the order found; hide them if she picks the other.
  const first = props.order === p.date_order ? day(p.first_local) : null;
  const last = props.order === p.date_order ? day(p.last_local) : null;
  const zones = allTimeZones();
  const zoneList = zones.includes(props.tz) ? zones : [props.tz, ...zones];
  const example = p.date_order_guessed ? p.date_example : null;
  const written = example ? example.written.replace(/^\[|\]$/g, "").split(",")[0] : "";
  return (
    <div className="stack">
      <PageHead
        title="Which name is you?"
        lede={`In “${props.info.file_name}”, WhatsApp wrote each message under the sender's name. Choose yours, so your own messages show as sent by you.`}
      />
      {props.info.same_chat_from_backup && (
        <div className="msg msg-warn" role="alert">
          This looks like the chat with {props.info.same_chat_from_backup} you already brought in from your iPhone backup. The backup
          copy is stronger evidence. Bringing this in too would show every message twice. Bring this in anyway?
        </div>
      )}
      <div className="msg msg-warn" role="note">
        <strong>A chat export is weaker evidence than a phone backup.</strong> It's a text file WhatsApp wrote, and it can be
        changed after it was made. Exhibits made from it say so on the cover. If WhatsApp is on your iPhone, bringing it in
        from an iPhone backup is stronger.
      </div>
      <div className="options" role="radiogroup" aria-label="Which name is you">
        {p.names.map((n) => (
          <label key={n.name} className="option check">
            <input type="radio" name="wa-owner" checked={props.owner === n.name} onChange={() => props.setOwner(n.name)} />
            <span className="option-body">
              <span className="option-title">{n.name}</span>
              <span className="meta">{plural(n.message_count, "message")}</span>
            </span>
          </label>
        ))}
        <label className="option check">
          <input type="radio" name="wa-owner" checked={props.owner === NOT_ME} onChange={() => props.setOwner(NOT_ME)} />
          <span className="option-body">
            <span className="option-title">I'm not in this chat</span>
            <span className="meta">Every message is shown as sent by someone else.</span>
          </span>
        </label>
      </div>
      {p.unrecognized_lines > 0 && (
        <div className="msg msg-warn" role="note">
          {plural(p.unrecognized_lines, "line")} in this file {p.unrecognized_lines === 1 ? "is" : "are"} marked by WhatsApp as a
          photo, call or deleted message in words this app doesn't know. {p.unrecognized_lines === 1 ? "It's" : "They're"} kept
          as text from the sender, exactly as written, and the record lists them by line number.
        </div>
      )}
      <div className="field">
        <label htmlFor="wa-tz">Times in this chat are read as</label>
        <select id="wa-tz" value={props.tz} onChange={(e) => props.setTz(e.target.value)}>
          {zoneList.map((z) => (
            <option key={z} value={z}>
              {z.replace(/_/g, " ")}
            </option>
          ))}
        </select>
        <span className="hint">
          The file has no time zone. Choose the one the phone was in when the messages were sent. This computer is set to{" "}
          {props.info.time_zone.replace(/_/g, " ")}.
        </span>
      </div>
      {example && (
        <fieldset className="stack-sm" style={{ border: 0, padding: 0, margin: 0 }}>
          <legend className="field-label">
            Is {written} {formatDate(`${example.month_first}T12:00:00Z`, "UTC")} or {formatDate(`${example.day_first}T12:00:00Z`, "UTC")}?
          </legend>
          <div className="options" role="radiogroup" aria-label="How dates are written">
            {(
              [
                ["MonthFirst", example.month_first, "Month first, as in the US"],
                ["DayFirst", example.day_first, "Day first, as in most other countries"],
              ] as const
            ).map(([order, date, meta]) => (
              <label key={order} className="option check">
                <input type="radio" name="wa-order" checked={props.order === order} onChange={() => props.setOrder(order)} />
                <span className="option-body">
                  <span className="option-title">{formatDate(`${date}T12:00:00Z`, "UTC")}</span>
                  <span className="meta">{meta}</span>
                </span>
              </label>
            ))}
          </div>
          <p className="hint">Every date in this file could be read either way. Pick the one that matches a date you remember.</p>
        </fieldset>
      )}
      <dl className="facts">
        <dt>In this file</dt>
        <dd>
          {plural(p.message_count, "message")}
          {p.media_files > 0 ? `, ${plural(p.media_files, "picture or file", "pictures and files")}` : ""}
        </dd>
        {first && last && (
          <>
            <dt>Dates</dt>
            <dd>
              {first} to {last}
            </dd>
          </>
        )}
        {!example && (
          <>
            <dt>How dates were read</dt>
            <dd>{p.date_order_note}</dd>
          </>
        )}
      </dl>
      <ErrorBox error={props.error} />
      <div className="row">
        <button className="btn btn-primary btn-lg" onClick={props.onStart} disabled={props.owner === null || props.busy}>
          {props.owner === null
            ? "Choose your name first"
            : `${props.info.same_chat_from_backup ? "Bring it in anyway" : "Bring in this chat"} (${formatCount(p.message_count)} messages)`}
        </button>
        <button className="btn btn-quiet" onClick={props.onBack}>
          Back
        </button>
      </div>
    </div>
  );
}

function PhoneIcon() {
  return (
    <svg width="16" height="18" viewBox="0 0 16 18" fill="none" stroke="currentColor" strokeWidth="1.5">
      <rect x="3.5" y="1" width="9" height="16" rx="2" />
      <line x1="6.5" y1="14" x2="9.5" y2="14" />
    </svg>
  );
}

function LaptopIcon() {
  return (
    <svg width="18" height="16" viewBox="0 0 18 16" fill="none" stroke="currentColor" strokeWidth="1.5">
      <rect x="3" y="2" width="12" height="9" rx="1.2" />
      <path d="M1 14h16" />
    </svg>
  );
}
