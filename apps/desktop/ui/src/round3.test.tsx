/** Round 3 findings: the rules each fix depends on (fictional data only). */
import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { SyncedFolderDialog, syncedFolderLines, syncedPick } from "./components/SyncedFolder.tsx";
import { EXHIBIT_FOLDER_NAME, EXHIBIT_SYNC_WHAT } from "./screens/MakeExhibit.tsx";
import { REVIEW_SYNC_WHAT, nextStepLine } from "./screens/MorningReview.tsx";

describe("unlocked files in a cloud folder", () => {
  it("spots OneDrive Documents, where the Windows folder picker opens, and suggests a folder that stays on the laptop", () => {
    const pick = syncedPick("C:\\Users\\alex\\OneDrive\\Documents", EXHIBIT_FOLDER_NAME);
    expect(pick).toEqual({
      folder: "C:\\Users\\alex\\OneDrive\\Documents",
      service: "OneDrive",
      suggestion: "C:\\Users\\alex\\Evidence Vault exhibits",
      parent: "C:\\Users\\alex",
    });
    expect(syncedPick("C:\\Users\\alex\\OneDrive - Example Co\\Desktop\\Exhibit A", EXHIBIT_FOLDER_NAME)?.service).toBe("OneDrive");
    expect(syncedPick("C:\\Users\\alex\\Dropbox\\Lawyer", EXHIBIT_FOLDER_NAME)?.service).toBe("Dropbox");
  });

  it("says nothing for a folder that stays on this computer", () => {
    expect(syncedPick("C:\\Users\\alex\\Evidence Vault exhibits", EXHIBIT_FOLDER_NAME)).toBeNull();
    expect(syncedPick("D:\\Case", EXHIBIT_FOLDER_NAME)).toBeNull();
  });

  it("names what would be uploaded, that it is not locked, and where to save instead", () => {
    const pick = syncedPick("C:\\Users\\alex\\OneDrive\\Desktop", "Evidence Vault copies");
    expect(pick).not.toBeNull();
    if (!pick) return;
    const lines = syncedFolderLines(pick, REVIEW_SYNC_WHAT);
    expect(lines[0]).toMatch(/copied to the internet/);
    expect(lines[0]).toMatch(/This AI draft of your case would be copied too/);
    expect(lines[0]).toMatch(/OneDrive account/);
    expect(lines[1]).toMatch(/not locked with your passphrase/);
    expect(lines[2]).toMatch(/C:\\Users\\alex\\Evidence Vault copies/);
  });

  it("has one primary button, Choose another folder", () => {
    const pick = syncedPick("C:\\Users\\alex\\OneDrive\\Documents", EXHIBIT_FOLDER_NAME);
    if (!pick) throw new Error("expected a synced folder");
    const html = renderToStaticMarkup(
      <SyncedFolderDialog pick={pick} what={EXHIBIT_SYNC_WHAT} onChooseAnother={() => {}} onUseAnyway={() => {}} onCancel={() => {}} />,
    );
    expect(html).toContain("This folder is in OneDrive");
    expect(html.match(/btn-primary/g)?.length).toBe(1);
    expect(html).toMatch(/btn btn-primary[^>]*>Choose another folder/);
    expect(html).toContain("Save it there anyway");
  });
});

describe("the morning review ends with the next step", () => {
  it("points to the exhibit, counting the messages she kept", () => {
    expect(nextStepLine(3, 0)).toBe("The 3 messages you kept can go into an exhibit for your lawyer.");
    expect(nextStepLine(1, 2)).toBe("The message you kept can go into an exhibit for your lawyer.");
    expect(nextStepLine(0, 2)).toMatch(/messages you tagged/);
    expect(nextStepLine(0, 0)).toMatch(/exhibit for your lawyer/);
  });
});
