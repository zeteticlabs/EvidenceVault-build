import { useCallback, useEffect, useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, AssistantStatus, Look, ModelOption, Settings, VerifyReport } from "../ipc-types.ts";
import { allTimeZones, formatBytes, hourLabel, plural } from "../lib/format.ts";
import { LOOKS, LOOK_IDS } from "../theme/tokens.ts";
import { Dialog, ErrorBox, PageHead, SecretField, radioGroupKeys, useFocusHeading, useWholeNumber } from "../components/ui.tsx";
import { verifySentence } from "./verifyWords.ts";
import { clearChat } from "../state/assistant.ts";
import { gb } from "./Ask.tsx";
import { TranscribeSection } from "./TranscribeSettings.tsx";

const LOCK_CHOICES = [1, 5, 10, 15, 30, 60, 0];

/** Screen 8: look, auto-lock, discreet mode, time zone, context size, verify, delete. */
export function SettingsScreen() {
  const { settings, saveSettings, openCase, dispatch } = useApp();
  const [error, setError] = useState<ApiError | null>(null);
  const [verify, setVerify] = useState<VerifyReport | "running" | null>(null);
  const [wipeOpen, setWipeOpen] = useState(false);
  useFocusHeading("settings");
  const ctxField = useWholeNumber(settings.context_messages, 0, 200);
  const saveContext = () => {
    const v = ctxField.settle();
    if (v !== settings.context_messages) set({ context_messages: v });
  };

  const set = (patch: Partial<Settings>) => {
    setError(null);
    saveSettings({ ...settings, ...patch }).catch((e: ApiError) => setError(e));
  };

  const runVerify = async () => {
    setVerify("running");
    try {
      setVerify(await api.vaultVerify());
    } catch (e) {
      setError(e as ApiError);
      setVerify(null);
    }
  };

  return (
    <div className="page">
      <PageHead title="Settings" lede="How the app looks and how it protects your case on this computer." />
      <ErrorBox error={error} />

      <section aria-labelledby="look-h" className="stack-sm">
        <h2 id="look-h">Look</h2>
        <div className="looks" role="radiogroup" aria-labelledby="look-h" onKeyDown={radioGroupKeys}>
          {LOOK_IDS.map((id: Look) => {
            const t = LOOKS[id];
            return (
              <button
                key={id}
                className="option"
                role="radio"
                aria-checked={settings.look === id}
                tabIndex={settings.look === id ? 0 : -1}
                onClick={() => set({ look: id })}
                style={{ flexDirection: "column", gap: 10 }}
              >
                <LookPreview id={id} />
                <span className="option-body">
                  <span className="option-title">{t.name}</span>
                  <span className="meta">{t.blurb}</span>
                </span>
              </button>
            );
          })}
        </div>
      </section>

      <section className="section stack" aria-labelledby="privacy-h">
        <h2 id="privacy-h" style={{ marginBottom: 0 }}>
          Privacy on this computer
        </h2>
        <div className="field">
          <label htmlFor="autolock">Lock the case after the computer is idle for</label>
          <select id="autolock" style={{ width: "auto", minWidth: 220, alignSelf: "flex-start" }} value={settings.auto_lock_minutes} onChange={(e) => set({ auto_lock_minutes: Number(e.target.value) })}>
            {LOCK_CHOICES.map((m) => (
              <option key={m} value={m}>
                {m === 0 ? "Never lock by itself" : plural(m, "minute")}
              </option>
            ))}
          </select>
          <span className="hint">
            After locking, the passphrase is needed again. Locking stops anything still running (bringing in messages, adding documents,
            making an exhibit); nothing half-done is kept, so start it again after unlocking. The overnight review is different: the case
            doesn't lock by itself while it runs, it locks when the review finishes, and if you lock it early it pauses and carries on
            when you press Continue.
          </span>
        </div>
        <label className="toggle-row">
          <span>
            <span className="toggle-title">Discreet mode</span>
            <span className="hint" style={{ display: "block" }} id="discreet-hint">
              The window is titled “Notes” and the case name is hidden in the sidebar and title bar. It can't hide the app's icon in the Dock or
              taskbar, its name in menus and app lists, or files you've saved, such as exported PDFs. Someone who opens the app still sees
              the lock screen, not your case.
            </span>
          </span>
          <input
            type="checkbox"
            className="switch"
            role="switch"
            checked={settings.discreet_mode}
            onChange={(e) => set({ discreet_mode: e.target.checked })}
            aria-describedby="discreet-hint"
          />
        </label>
      </section>

      <section className="section stack" aria-labelledby="exhibits-h">
        <h2 id="exhibits-h" style={{ marginBottom: 0 }}>
          Dates and exhibits
        </h2>
        <div className="grid-2">
          <div className="field">
            <label htmlFor="tz">Time zone</label>
            <select id="tz" value={settings.default_timezone} onChange={(e) => set({ default_timezone: e.target.value })}>
              {allTimeZones().map((z) => (
                <option key={z} value={z}>
                  {z.replace(/_/g, " ")}
                </option>
              ))}
            </select>
            <span className="hint">Times in the timeline and new exhibits use this zone.</span>
          </div>
          <div className="field">
            <label htmlFor="ctx">Context messages</label>
            <input
              id="ctx"
              type="number"
              min={0}
              max={200}
              value={ctxField.text}
              onChange={(e) => ctxField.change(e.target.value)}
              onBlur={saveContext}
              onKeyDown={(e) => {
                if (e.key === "Enter") saveContext();
              }}
              aria-invalid={ctxField.message ? true : undefined}
              aria-describedby="ctx-hint"
            />
            <span className={ctxField.message ? "hint text-critical" : "hint"} id="ctx-hint">
              {ctxField.message ?? "Messages shown before and after each one you mark (default 10)."}
            </span>
          </div>
        </div>
        <fieldset className="plain-fieldset stack-sm">
          <legend className="field-label">Late night, for the pattern counts</legend>
          <div className="row">
            <label className="field-inline">
              From
              <select value={settings.late_night_start_hour} onChange={(e) => set({ late_night_start_hour: Number(e.target.value) })}>
                {Array.from({ length: 24 }, (_, h) => (
                  <option key={h} value={h}>
                    {hourLabel(h)}
                  </option>
                ))}
              </select>
            </label>
            <label className="field-inline">
              to
              <select value={settings.late_night_end_hour} onChange={(e) => set({ late_night_end_hour: Number(e.target.value) })}>
                {Array.from({ length: 24 }, (_, h) => (
                  <option key={h} value={h}>
                    {hourLabel(h)}
                  </option>
                ))}
              </select>
            </label>
          </div>
          <span className="hint">Messages sent in these hours are counted as late at night in Patterns (default 11 PM to 5 AM).</span>
        </fieldset>
      </section>

      <AssistantSection />

      <TranscribeSection />

      <section className="section stack-sm" aria-labelledby="verify-h">
        <h2 id="verify-h">Check this case</h2>
        <p className="meta">Re-checks the fingerprint of every stored file and message and the history of every change. Nothing is altered.</p>
        <div>
          <button className="btn" onClick={() => void runVerify()} disabled={verify === "running"}>
            {verify === "running" ? "Checking…" : "Confirm your files are untouched"}
          </button>
        </div>
        {verify && verify !== "running" && (
          <div className={`msg ${verifySentence(verify).ok ? "msg-ok" : "msg-error"}`} role="status">
            {verifySentence(verify).text}
          </div>
        )}
      </section>

      {openCase && (
        <section className="danger-zone stack-sm" aria-labelledby="wipe-h">
          <h2 id="wipe-h">Permanently delete this case</h2>
          <p className="meta">
            Removes the case folder and everything in it from this computer. Your iPhone, its backups and your original documents are not
            touched. Exhibits you saved elsewhere are not touched either.
          </p>
          <div>
            <button className="btn" onClick={() => setWipeOpen(true)}>
              Delete this case…
            </button>
          </div>
        </section>
      )}

      {wipeOpen && openCase && (
        <WipeDialog
          path={openCase.path}
          caseName={openCase.case_name}
          onClose={() => setWipeOpen(false)}
          onWiped={() => {
            clearChat();
            dispatch({ type: "wiped", path: openCase.path });
          }}
        />
      )}
    </div>
  );
}

function WipeDialog(props: { path: string; caseName: string; onClose: () => void; onWiped: () => void }) {
  const [typed, setTyped] = useState("");
  const [pass, setPass] = useState("");
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const nameOk = typed.trim() === props.caseName;
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!nameOk || !pass) return;
    setBusy(true);
    setError(null);
    try {
      const r = await api.caseWipe(props.path, pass);
      setDone(`Deleted ${plural(r.files_removed, "file")} (${formatBytes(r.bytes_removed)}).`);
      setTimeout(props.onWiped, 1200);
    } catch (err) {
      setError(err as ApiError);
      setBusy(false);
    }
  };
  return (
    <Dialog title="Permanently delete this case?" onClose={props.onClose}>
      {done ? (
        <p role="status">{done}</p>
      ) : (
        <form className="stack" onSubmit={(e) => void submit(e)}>
          <p>
            This deletes <strong>{props.caseName}</strong> and every message, document, tag and note in it. It cannot be undone, and there
            is no copy anywhere else unless you made one.
          </p>
          <p className="meta">
            On modern drives, deleted files can't be guaranteed to be unrecoverable by specialist tools. The case was encrypted the whole
            time, so without your passphrase its contents stay unreadable.
          </p>
          <div className="field">
            <label htmlFor="wipe-name">
              Type the case name, <strong>{props.caseName}</strong>, to confirm
            </label>
            <input id="wipe-name" type="text" value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" spellCheck={false} />
          </div>
          <SecretField label="Passphrase" value={pass} onChange={setPass} invalid={error?.code === "WrongPassphrase"} autoComplete="current-password" />
          <ErrorBox error={error} />
          <div className="row row-end">
            <button type="button" className="btn" onClick={props.onClose}>
              Keep the case
            </button>
            <button type="submit" className="btn btn-danger" disabled={!nameOk || !pass || busy}>
              {busy ? "Deleting…" : "Delete permanently"}
            </button>
          </div>
        </form>
      )}
    </Dialog>
  );
}

/** A small picture of a look: its sidebar, a page with one message each way, and the primary button. */
function LookPreview({ id }: { id: Look }) {
  const t = LOOKS[id];
  const c = t.colors;
  const side = t.sidebar?.surface ?? c.surface;
  const sideInk = t.sidebar?.ink3 ?? c.ink3;
  const sideWash = t.sidebar?.accentWash ?? c.accentWash;
  return (
    <span className="look-preview" style={{ background: c.bg, borderColor: c.line }} aria-hidden="true">
      <span className="look-preview-side" style={{ background: side, borderRight: `1px solid ${t.sidebar?.line ?? c.line}` }}>
        <span style={{ background: sideWash, width: "90%" }} />
        <span style={{ background: sideInk, width: "70%", opacity: 0.5 }} />
        <span style={{ background: sideInk, width: "80%", opacity: 0.5 }} />
        <span style={{ background: sideInk, width: "60%", opacity: 0.5 }} />
      </span>
      <span className="look-preview-main">
        <span style={{ background: c.bubbleThem, width: "62%", border: `1px solid ${c.line}` }} />
        <span style={{ background: c.bubbleMe, width: "54%", alignSelf: "flex-end" }} />
        <span style={{ background: c.bubbleThem, width: "44%", border: `1px solid ${c.line}` }} />
        <span style={{ background: c.accentFill, width: 44, height: 14, borderRadius: 4, marginTop: "auto" }} />
      </span>
    </span>
  );
}

/** Settings: the optional AI helper (its files on this computer, remove, change, turn off). */
function AssistantSection() {
  const { go } = useApp();
  const [st, setSt] = useState<AssistantStatus | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [removing, setRemoving] = useState<ModelOption | null>(null);
  const reload = useCallback(() => {
    api.assistantStatus().then(setSt, (e: ApiError) => setError(e));
  }, []);
  useEffect(reload, [reload]);
  const run = async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(e as ApiError);
    }
    reload();
  };
  const installed = st?.options.filter((o) => o.installed) ?? [];
  return (
    <section className="section stack-sm" aria-labelledby="assistant-h">
      <h2 id="assistant-h">AI helper</h2>
      {st === null ? (
        <p className="meta">{error ? error.message : "Checking…"}</p>
      ) : !st.available ? (
        <p className="meta">Not available on this computer. {st.unavailable_reason}</p>
      ) : installed.length === 0 ? (
        <>
          <p className="meta">Not set up. The optional AI helper answers questions about your records and writes your morning review, all on this computer.</p>
          <div>
            <button className="btn" onClick={() => go("ask")}>
              Set it up…
            </button>
          </div>
        </>
      ) : (
        <>
          <p className="meta">
            {st.enabled && st.active_model ? "On. Answers are never saved." : "Off. Its files stay on this computer until you remove them."}
          </p>
          <ul className="list">
            {installed.map((o) => (
              <li key={o.id} className="row" style={{ justifyContent: "space-between", padding: "6px 0" }}>
                <span>
                  <strong>{o.name}</strong>{" "}
                  <span className="meta">
                    {gb(o.download_bytes)}
                    {st.active_model === o.id && st.enabled ? " · in use" : ""}
                  </span>
                </span>
                <button className="btn btn-sm" onClick={() => setRemoving(o)}>
                  Remove<span className="sr-only"> {o.name}</span>
                </button>
              </li>
            ))}
          </ul>
          <div className="row">
            <button
              className="btn"
              onClick={() =>
                void run(async () => {
                  clearChat();
                  await api.assistantDisable();
                  go("ask");
                })
              }
            >
              Choose other AI helper files…
            </button>
            {st.enabled && (
              <button
                className="btn btn-quiet"
                onClick={() =>
                  void run(async () => {
                    clearChat();
                    await api.assistantDisable();
                  })
                }
              >
                Turn off the AI helper
              </button>
            )}
          </div>
        </>
      )}
      <ErrorBox error={error} />
      {removing && (
        <Dialog title="Remove these AI helper files?" onClose={() => setRemoving(null)}>
          <div className="stack">
            <p>
              This deletes {removing.name} ({gb(removing.download_bytes)}) from this computer. Your case is not touched. You can
              download it again later.
            </p>
            <div className="row row-end">
              <button className="btn" onClick={() => setRemoving(null)}>
                Keep it
              </button>
              <button
                className="btn btn-danger"
                onClick={() => {
                  const m = removing;
                  setRemoving(null);
                  void run(async () => {
                    if (st?.active_model === m.id) clearChat();
                    await api.assistantRemoveModel(m.id);
                  });
                }}
              >
                Remove
              </button>
            </div>
          </div>
        </Dialog>
      )}
    </section>
  );
}
