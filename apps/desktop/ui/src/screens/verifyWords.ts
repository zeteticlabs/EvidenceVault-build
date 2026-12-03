/** Turns a `VerifyReport` into one honest sentence. */
import type { VerifyReport } from "../ipc-types.ts";
import { plural } from "../lib/format.ts";

/**
 * `{ ok, text }` for the verify result line. The verdict is the backend's own `ok` (the same
 * check that lets an exhibit be made); the fields only say what went wrong. A report from an
 * older backend without `ok` is judged on the fields alone.
 */
export function verifySentence(r: VerifyReport): { ok: boolean; text: string } {
  const problems: string[] = [];
  const list = (xs: string[] | undefined) => xs ?? [];
  const verb = (n: number, one: string, many: string) => (n === 1 ? one : many);
  if (r.blobs_bad.length) problems.push(`${plural(r.blobs_bad.length, "stored file")} ${verb(r.blobs_bad.length, "no longer matches its", "no longer match their")} fingerprint`);
  if (r.blobs_missing.length) problems.push(`${plural(r.blobs_missing.length, "stored file")} ${verb(r.blobs_missing.length, "is", "are")} missing`);
  if (!r.audit_chain_ok) problems.push("the history of changes has a break in it");
  if (r.messages_altered.length) problems.push(`${plural(r.messages_altered.length, "message")} changed since ${verb(r.messages_altered.length, "it", "they")} came in`);
  if (r.attachments_without_bytes.length) problems.push(`${plural(r.attachments_without_bytes.length, "attachment")} ${verb(r.attachments_without_bytes.length, "has", "have")} no stored copy`);
  const docsAltered = list(r.documents_altered).length;
  if (docsAltered) problems.push(`${plural(docsAltered, "document")} changed since ${verb(docsAltered, "it", "they")} came in`);
  const docsMissing = list(r.documents_without_bytes).length;
  if (docsMissing) problems.push(`${plural(docsMissing, "document")} ${verb(docsMissing, "has", "have")} no stored copy`);
  if (r.raw_digest_matches === false) problems.push("the stored records don't match their last recorded fingerprint");
  const transcripts = list(r.transcripts_altered).length;
  if (transcripts) problems.push(`${plural(transcripts, "voice-note transcript")} changed since ${verb(transcripts, "it was", "they were")} made`);
  else if (r.transcript_digest_matches === false) problems.push("the voice-note transcripts don't match their last recorded fingerprint");
  const reviewRows = list(r.review_rows_altered).length;
  if (reviewRows) problems.push(`${plural(reviewRows, "part")} of the overnight review changed since ${verb(reviewRows, "it was", "they were")} written`);
  else if (r.review_digest_matches === false) problems.push("the overnight review doesn't match its last recorded fingerprint");
  const ok = r.ok === undefined ? problems.length === 0 : r.ok && problems.length === 0;
  if (ok) {
    const docs = r.documents_checked ? `, ${plural(r.documents_checked, "document")}` : "";
    return {
      ok: true,
      text: `Everything checks out: ${plural(r.messages_checked, "message")}${docs} and ${plural(r.blobs_checked, "stored file")} match their fingerprints, and the history of ${plural(r.audit_entries, "change")} is unbroken.`,
    };
  }
  if (problems.length === 0) problems.push("part of the case didn't pass its own check");
  return {
    ok: false,
    text: `Something doesn't match: ${problems.join("; ")}. Don't delete anything. Show this to your lawyer before making an exhibit.`,
  };
}
