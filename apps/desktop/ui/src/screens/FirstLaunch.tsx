import { useState } from "react";
import { api } from "../api.ts";
import { useApp } from "../context.ts";
import { BrandMark, ErrorBox, useFocusHeading } from "../components/ui.tsx";
import { ComputerIcon, LockIcon, OwnPhoneIcon, ReadIcon } from "../components/icons.tsx";
import { isMacPlatform } from "../lib/format.ts";

/** The first-run line about hiding the case in one press (Round 2: the shortcut said once). */
export function lockShortcutWords(mac: boolean): string {
  return mac
    ? "Press ⌘ Shift L at any time and your case locks at once. \"Lock now\" is also at the bottom left."
    : "Press Ctrl + Shift + L at any time and your case locks at once. \"Lock now\" is also at the bottom left.";
}

/** The first window's headline (docs/RECORDINGS.md 1.1a: it must say the app takes recordings). */
export const FIRST_HEADLINE = "Your messages, recordings and documents, ready for your lawyer";
/** The short line under the lede. */
export const VOICE_MEMOS_LINE = "Voice Memos come from the same iPhone backup, or you can add recording files.";

/** Screen 1: what the app does and never does; not legal advice. */
export function FirstLaunch() {
  const { dispatch } = useApp();
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useFocusHeading("first");

  const accept = async () => {
    setBusy(true);
    try {
      await api.acknowledgeDisclaimer();
      dispatch({ type: "acknowledged" });
    } catch (e) {
      setError((e as { message: string }).message);
      setBusy(false);
    }
  };

  return (
    <div className="center-page">
      <main className="welcome" aria-labelledby="first-title">
        <div className="brand" aria-hidden="true">
          <BrandMark /> Evidence Vault
        </div>
        <h1 id="first-title" tabIndex={-1} data-autofocus-heading>
          {FIRST_HEADLINE}
        </h1>
        <p className="lede" style={{ fontSize: 16 }}>
          This app copies messages and recordings from your own iPhone backup, and the documents and recording files you
          choose, into a locked case on this computer, then turns what you pick into numbered PDF exhibits with a record
          that they weren't changed.
        </p>
        <p className="meta welcome-memos">{VOICE_MEMOS_LINE}</p>

        <section aria-labelledby="never-title">
          <h2 id="never-title" className="sr-only">
            What it never does
          </h2>
          <ul className="promise-list">
            <li>
              <span className="promise-icon" aria-hidden="true">
                <ComputerIcon />
              </span>
              <span>
                <span className="promise-title">Stays on this computer</span>
                <span className="promise-text">
                  Your case never leaves this computer: no cloud, no account. It goes online only when you press Download for an
                  optional helper (the AI helper, or voice-note and recording listening), and only to fetch its files.
                </span>
              </span>
            </li>
            <li>
              <span className="promise-icon" aria-hidden="true">
                <ReadIcon />
              </span>
              <span>
                <span className="promise-title">Only reads your backup</span>
                <span className="promise-text">It never changes your iPhone or your backup.</span>
              </span>
            </li>
            <li>
              <span className="promise-icon" aria-hidden="true">
                <OwnPhoneIcon />
              </span>
              <span>
                <span className="promise-title">Your own phone only</span>
                <span className="promise-text">
                  It isn't for looking into someone else's phone. Use it only with your own iPhone and backups you're allowed
                  to use; it asks you to confirm that each time.
                </span>
              </span>
            </li>
            <li>
              <span className="promise-icon" aria-hidden="true">
                <LockIcon size={18} />
              </span>
              <span>
                <span className="promise-title">Hide it in one press</span>
                <span className="promise-text">{lockShortcutWords(isMacPlatform())}</span>
              </span>
            </li>
          </ul>
        </section>

        <section aria-labelledby="advice-title" className="soft-note">
          <h2 id="advice-title" style={{ fontSize: 14, display: "inline" }}>
            This is not legal advice.
          </h2>{" "}
          The app organizes evidence. It can't tell you what to use or how a court will see it. Talk to your lawyer
          about what to collect and share.
        </section>

        {/* Pinned to the bottom of the window so the next step shows at 768 px height too. */}
        <div className="welcome-actions">
          <ErrorBox error={error} />
          <button className="btn btn-primary btn-lg btn-block" onClick={() => void accept()} disabled={busy}>
            I understand
          </button>
        </div>
      </main>
    </div>
  );
}
