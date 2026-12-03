import { useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import type { ApiError, RecentVault } from "../ipc-types.ts";
import { cloudSyncedFolder, formatDate } from "../lib/format.ts";
import { passphraseStrength } from "../lib/strength.ts";
import { BrandMark, ErrorBox, SecretField, TextField, useFocusHeading } from "../components/ui.tsx";

type Mode = { kind: "list" } | { kind: "unlock"; path: string; name: string } | { kind: "new" };

/** Screen 2: recent cases, unlock one, or start a new case. */
export function OpenCaseScreen() {
  const { model, dispatch, settings } = useApp();
  const recents = model.app?.recent_vaults ?? [];
  const [mode, setMode] = useState<Mode>(recents.length ? { kind: "list" } : { kind: "new" });
  useFocusHeading(mode.kind);

  const unlock = (r: RecentVault) => setMode({ kind: "unlock", path: r.path, name: r.case_name });
  const chooseFolder = async () => {
    const path = await api.pickFolder("Open a case folder");
    if (path) setMode({ kind: "unlock", path, name: path.split(/[\\/]/).pop() ?? path });
  };

  return (
    <div className="center-page">
      <main className="center-col">
        <div className="brand" aria-hidden="true">
          <BrandMark discreet={settings.discreet_mode} />
          {settings.discreet_mode ? "Notes" : "Evidence Vault"}
        </div>
        {model.notice && (
          <div className="msg msg-ok" role="status">
            {model.notice}
          </div>
        )}
        {mode.kind === "list" && (
          <>
            <header className="page-head" style={{ marginBottom: 0 }}>
              <h1 tabIndex={-1} data-autofocus-heading>
                Open your case
              </h1>
              <p className="lede">Each case is locked with its own passphrase and kept only on this computer.</p>
            </header>
            <ul className="list" aria-label="Recent cases">
              {recents.map((r, i) => (
                <li key={r.path} className="recent">
                  <div className="option-body" style={{ flex: 1 }}>
                    <span className="option-title">{settings.discreet_mode ? `Notebook ${i + 1}` : r.case_name}</span>
                    <span className="meta">Last opened {formatDate(r.last_opened_utc, settings.default_timezone)}</span>
                  </div>
                  <button className="btn" onClick={() => unlock(r)} aria-label={settings.discreet_mode ? `Unlock notebook ${i + 1}` : `Unlock ${r.case_name}`}>
                    Unlock
                  </button>
                </li>
              ))}
            </ul>
            <div className="row">
              <button className="btn btn-primary btn-lg" onClick={() => setMode({ kind: "new" })}>
                Start a new case
              </button>
              <button className="btn btn-quiet" onClick={() => void chooseFolder()}>
                Open a case folder…
              </button>
            </div>
          </>
        )}
        {mode.kind === "unlock" && (
          <UnlockForm
            path={mode.path}
            name={settings.discreet_mode ? "this notebook" : mode.name}
            onBack={() => setMode({ kind: "list" })}
            onDone={(c) => dispatch({ type: "unlocked", case: c })}
          />
        )}
        {mode.kind === "new" && (
          <NewCaseForm
            onBack={recents.length ? () => setMode({ kind: "list" }) : null}
            onDone={(c) => dispatch({ type: "unlocked", case: c })}
            onOpenFolder={() => void chooseFolder()}
          />
        )}
      </main>
    </div>
  );
}

function UnlockForm(props: {
  path: string;
  name: string;
  onBack: () => void;
  onDone: (c: { path: string; case_name: string }) => void;
}) {
  const [pass, setPass] = useState("");
  const [error, setError] = useState<ApiError | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!pass) return;
    setBusy(true);
    setError(null);
    try {
      props.onDone(await api.vaultOpen(props.path, pass));
    } catch (err) {
      setError(err as ApiError);
      setBusy(false);
    }
  };
  return (
    <form className="stack" onSubmit={(e) => void submit(e)}>
      <header className="page-head" style={{ marginBottom: 0 }}>
        <h1 tabIndex={-1} data-autofocus-heading>
          Unlock {props.name}
        </h1>
        <p className="lede">Enter the passphrase you chose when you started this case.</p>
      </header>
      <SecretField label="Passphrase" value={pass} onChange={setPass} autoFocus invalid={!!error} autoComplete="current-password" />
      <ErrorBox error={error} />
      {busy && <p className="meta" role="status">Unlocking… this takes a few seconds on purpose, to slow down guessing.</p>}
      <div className="row">
        <button className="btn btn-primary btn-lg" type="submit" disabled={busy || !pass}>
          Unlock
        </button>
        <button className="btn btn-quiet" type="button" onClick={props.onBack}>
          Back
        </button>
      </div>
    </form>
  );
}

function NewCaseForm(props: {
  onBack: (() => void) | null;
  onDone: (c: { path: string; case_name: string }) => void;
  onOpenFolder: () => void;
}) {
  const [name, setName] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  const [p1, setP1] = useState("");
  const [p2, setP2] = useState("");
  const [understood, setUnderstood] = useState(false);
  const [error, setError] = useState<ApiError | string | null>(null);
  const [busy, setBusy] = useState(false);
  const mismatch = p2.length > 0 && p1 !== p2;
  const tooShort = p1.length > 0 && p1.length < 8;
  const ready = name.trim() && folder && p1.length >= 8 && p1 === p2 && understood;
  const synced = folder ? cloudSyncedFolder(folder) : null;

  const choose = async () => {
    const f = await api.pickFolder("Choose where to keep the case");
    if (f) setFolder(f);
  };
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!ready || !folder) return;
    setBusy(true);
    setError(null);
    try {
      props.onDone(await api.vaultCreate(folder, name.trim(), p1));
    } catch (err) {
      setError(err as ApiError);
      setBusy(false);
    }
  };
  const strength = passphraseStrength(p1);
  const missing = [
    !name.trim() && "a case name",
    !folder && "a folder",
    p1.length < 8 && "a passphrase of 8 or more characters",
    p1.length >= 8 && p1 !== p2 && "the same passphrase typed twice",
    !understood && "the checkbox ticked",
  ].filter((x): x is string => typeof x === "string");

  return (
    <form className="stack" onSubmit={(e) => void submit(e)} noValidate>
      <header className="page-head" style={{ marginBottom: 0 }}>
        <h1 tabIndex={-1} data-autofocus-heading>
          Start a new case
        </h1>
        <p className="lede">A case is a locked folder on this computer that holds everything you bring in.</p>
      </header>
      <TextField
        label="Case name"
        value={name}
        onChange={setName}
        hint="Only you see this. Something short, like “Custody 2026”."
        autoFocus
      />
      <div className="field">
        <span className="field-label" id="folder-label">
          Where to keep it
        </span>
        <div className="row">
          <button type="button" className="btn" onClick={() => void choose()} aria-describedby="folder-label folder-value">
            Choose folder…
          </button>
          <span className="meta mono" id="folder-value">
            {folder ?? "No folder chosen yet"}
          </span>
        </div>
        <div className="hint">A new folder named after the case is made inside it. Avoid folders that sync to a cloud others can see.</div>
        {synced && (
          <div className="msg msg-warn" role="note">
            <strong>This folder is in {synced.service}.</strong> The locked case would be copied to the internet, and{" "}
            {synced.service} can lock or move its files while the app uses them, which can stop the app or leave a damaged copy.
            Choose a folder that doesn't sync{synced.suggestion ? <>, for example <span className="mono">{synced.suggestion}</span></> : null}.
          </div>
        )}
      </div>
      <SecretField
        label="Passphrase"
        value={p1}
        onChange={setP1}
        showStrength
        invalid={tooShort}
        hint="At least 8 characters. A few unrelated words work well."
        autoComplete="new-password"
      />
      <SecretField
        label="Type the passphrase again"
        value={p2}
        onChange={setP2}
        invalid={mismatch}
        hint={mismatch ? "The two passphrases don't match yet." : "So a typo can't lock you out."}
        autoComplete="new-password"
      />
      <div className="msg msg-warn">
        <strong>There is no way to recover a lost passphrase.</strong> Not by us, not by anyone. Write it down and keep
        it somewhere only you can reach.
      </div>
      <label className="check">
        <input type="checkbox" checked={understood} onChange={(e) => setUnderstood(e.target.checked)} />
        <span>I've written my passphrase down somewhere safe.</span>
      </label>
      <ErrorBox error={error} />
      {busy && <p className="meta" role="status">Creating your case… this takes a few seconds.</p>}
      <div className="row">
        <button className="btn btn-primary btn-lg" type="submit" disabled={busy || !ready} aria-describedby="new-why">
          Start the case
        </button>
        {props.onBack && (
          <button className="btn btn-quiet" type="button" onClick={props.onBack}>
            Back
          </button>
        )}
        {!props.onBack && (
          <button className="btn btn-quiet" type="button" onClick={props.onOpenFolder}>
            Open an existing case folder…
          </button>
        )}
      </div>
      <p className="hint" id="new-why">
        {missing.length > 0 && `Still needed: ${joinWords(missing)}.`}
        {strength.level === "weak" && <span className="sr-only"> The passphrase is weak.</span>}
      </p>
    </form>
  );
}

/** "a", "a and b", "a, b and c". */
function joinWords(items: string[]): string {
  if (items.length <= 1) return items.join("");
  return `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}
