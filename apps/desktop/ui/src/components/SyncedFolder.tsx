/**
 * The warning shown when she picks a folder that syncs to a cloud (OneDrive, which most new
 * Windows laptops turn on for Documents and Desktop, iCloud Drive, Dropbox, Google Drive)
 * for files the app writes WITHOUT the passphrase lock: an exhibit, or a copy of the AI review.
 * The same words as when a case is created, with "Choose another folder" as the one primary
 * button.
 */
import { cloudSyncedFolder } from "../lib/format.ts";
import { Dialog } from "./ui.tsx";

export type SyncedPick = {
  folder: string;
  service: string;
  suggestion: string | null;
  parent: string | null;
};

/** The picked folder's cloud, when it syncs to one; `null` for a folder that stays on this computer. */
export function syncedPick(folder: string, suggestedName: string): SyncedPick | null {
  const hit = cloudSyncedFolder(folder, suggestedName);
  return hit ? { folder, ...hit } : null;
}

/** The warning's lines, in order (tested). `what` names what would be uploaded. */
export function syncedFolderLines(pick: SyncedPick, what: string): string[] {
  return [
    `Everything saved in this folder is copied to the internet. ${what} would be copied too, and anyone who can sign in to that ${pick.service} account could open these files, on any computer or phone.`,
    "These files are not locked with your passphrase.",
    pick.suggestion
      ? `Choose a folder that doesn't sync, for example ${pick.suggestion}. The window that opens has a "New folder" button.`
      : "Choose a folder that doesn't sync.",
  ];
}

export function SyncedFolderDialog(props: {
  pick: SyncedPick;
  /** What would be uploaded, as a sentence start: "The exhibit's messages and pictures". */
  what: string;
  onChooseAnother: () => void;
  onUseAnyway: () => void;
  onCancel: () => void;
}) {
  const lines = syncedFolderLines(props.pick, props.what);
  return (
    <Dialog title={`This folder is in ${props.pick.service}`} onClose={props.onCancel}>
      {lines.map((l) => (
        <p key={l}>{l}</p>
      ))}
      <p className="meta mono" style={{ overflowWrap: "anywhere" }}>
        {props.pick.folder}
      </p>
      <div className="row dialog-actions">
        <button className="btn btn-primary" onClick={props.onChooseAnother}>
          Choose another folder
        </button>
        <button className="btn" onClick={props.onUseAnyway}>
          Save it there anyway
        </button>
      </div>
    </Dialog>
  );
}
