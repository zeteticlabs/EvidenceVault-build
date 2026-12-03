import { describe, expect, it } from "vitest";
import type { VerifyReport } from "../ipc-types.ts";
import { verifySentence } from "./verifyWords.ts";

/** The exact shape `vault_verify` sends (UiVerifyReport). */
const clean: VerifyReport = {
  ok: true,
  blobs_checked: 12,
  blobs_ok: 12,
  blobs_bad: [],
  blobs_missing: [],
  audit_entries: 40,
  audit_chain_ok: true,
  audit_first_bad_seq: null,
  messages_checked: 300,
  messages_altered: [],
  attachments_without_bytes: [],
  documents_checked: 4,
  documents_altered: [],
  documents_without_bytes: [],
  raw_digest_matches: true,
};

describe("verify sentence", () => {
  it("says everything checks out only when it does, counting documents", () => {
    const s = verifySentence(clean);
    expect(s.ok).toBe(true);
    expect(s.text).toMatch(/300 messages, 4 documents and 12 stored files/);
  });

  it("reports an altered document and a document without its stored copy", () => {
    const s = verifySentence({ ...clean, ok: false, documents_altered: ["doc-3"], documents_without_bytes: ["doc-4"] });
    expect(s.ok).toBe(false);
    expect(s.text).toMatch(/1 document changed since it came in/);
    expect(s.text).toMatch(/1 document has no stored copy/);
  });

  it("names a changed voice-note transcript and a changed part of the overnight review", () => {
    const s = verifySentence({ ...clean, ok: false, transcripts_altered: ["ab12/whisper"], review_rows_altered: ["review_answers/q:timeline", "review_notes/2024-03"] });
    expect(s.ok).toBe(false);
    expect(s.text).toMatch(/1 voice-note transcript changed since it was made/);
    expect(s.text).toMatch(/2 parts of the overnight review changed since they were written/);
    const d = verifySentence({ ...clean, ok: false, review_digest_matches: false });
    expect(d.text).toMatch(/overnight review doesn't match/);
  });

  it("trusts the backend's verdict even when no field it knows explains it", () => {
    const s = verifySentence({ ...clean, ok: false });
    expect(s.ok).toBe(false);
    expect(s.text).toMatch(/didn't pass its own check/);
  });

  it("never calls a report with problems fine, whatever ok says", () => {
    expect(verifySentence({ ...clean, ok: true, documents_altered: ["doc-1"] }).ok).toBe(false);
  });
});
