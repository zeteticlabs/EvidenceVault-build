import { describe, expect, it } from "vitest";
import { passphraseStrength } from "./strength.ts";

describe("passphrase strength", () => {
  it("is empty for nothing and weak for common passwords", () => {
    expect(passphraseStrength("").level).toBe("empty");
    expect(passphraseStrength("password").level).toBe("weak");
    expect(passphraseStrength("aaaaaaaaaaaa").level).toBe("weak");
  });
  it("rewards several unrelated words", () => {
    expect(passphraseStrength("maple river lantern quiet").level).toBe("strong");
    expect(passphraseStrength("Tr0ub4dor&3x").score).toBeGreaterThanOrEqual(2);
  });
});
