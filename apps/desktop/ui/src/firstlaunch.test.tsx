import { describe, expect, it } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { AppContext } from "./context.ts";
import { FirstLaunch } from "./screens/FirstLaunch.tsx";

describe("first window at 1366x768", () => {
  const ctx = { dispatch: () => {} } as unknown as Parameters<typeof AppContext.Provider>[0]["value"];
  const html = renderToStaticMarkup(createElement(AppContext.Provider, { value: ctx }, createElement(FirstLaunch)));

  it("keeps the only action in the pinned footer", () => {
    const footer = html.indexOf('class="welcome-actions"');
    expect(footer).toBeGreaterThan(0);
    expect(html.indexOf("I understand")).toBeGreaterThan(footer);
  });

  it("says the stay-on-this-computer promise in two short sentences", () => {
    expect(html).toContain("Your case never leaves this computer: no cloud, no account.");
    expect(html).not.toContain("Evidence Vault never sends your case anywhere");
  });
});
