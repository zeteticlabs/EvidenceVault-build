/** A rough, honest passphrase strength hint. It never blocks; it only explains. */

/** Strength levels from weakest to strongest. */
export type Strength = "empty" | "weak" | "fair" | "good" | "strong";

/** Result shown under the passphrase field. */
export interface StrengthHint {
  level: Strength;
  /** 0–4 for a meter. */
  score: number;
  /** One sentence in plain words. */
  hint: string;
}

const COMMON = new Set([
  "password",
  "passphrase",
  "123456",
  "12345678",
  "qwerty",
  "letmein",
  "iloveyou",
  "welcome",
  "admin",
  "abc123",
]);

/** Estimates strength from length, variety and word count. */
export function passphraseStrength(p: string): StrengthHint {
  if (p.length === 0) return { level: "empty", score: 0, hint: "Choose a passphrase only you know." };
  const lower = p.toLowerCase();
  if (COMMON.has(lower) || /^(.)\1+$/.test(p) || /^(0123456789|1234567890)/.test(p)) {
    return { level: "weak", score: 1, hint: "This is easy to guess. Try a few unrelated words." };
  }
  const words = p.trim().split(/[\s\-_.]+/).filter((w) => w.length >= 3).length;
  const classes = [/[a-z]/, /[A-Z]/, /[0-9]/, /[^A-Za-z0-9]/].filter((r) => r.test(p)).length;
  let score = 0;
  if (p.length >= 10) score += 1;
  if (p.length >= 14) score += 1;
  if (p.length >= 20) score += 1;
  if (classes >= 3 || words >= 4) score += 1;
  if (words >= 3 && p.length >= 16) score += 1;
  score = Math.min(4, Math.max(1, score));
  const level: Strength = (["weak", "weak", "fair", "good", "strong"] as const)[score] ?? "weak";
  const hint = {
    weak: "Four or more unrelated words is easy to remember and hard to guess.",
    fair: "Adding another word or two makes it much stronger.",
    good: "Write it down somewhere safe that only you can reach.",
    strong: "Write it down somewhere safe that only you can reach.",
    empty: "",
  }[level];
  return { level, score, hint };
}
