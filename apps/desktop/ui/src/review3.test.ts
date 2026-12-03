/** Regression tests for the unslop review fixes (fictional data only). */
import { describe, expect, it } from "vitest";
import { toApiError } from "./api.ts";
import { importSteps } from "./screens/BringInMessages.tsx";

describe("unslop review fixes", () => {
  it("lists the Password step only for a backup that needs one", () => {
    expect(importSteps(false)).not.toContain("Password");
    expect(importSteps(true)).toEqual(["Choose where", "Password", "Conversations", "Bringing in", "Done"]);
  });

  it("gives a cause and a next step when an error has no message", () => {
    const e = toApiError({ nothing: true });
    expect(e.message).toContain("Try again");
    expect(e.message).toContain("Your case is unchanged");
  });
});
