import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App.tsx";
import { applyLook } from "./theme/apply.ts";
import { DEFAULT_LOOK } from "./theme/tokens.ts";
import "./styles.css";
import "./guided.css";
import "./recordings.css";

// Paint the default look before the first frame so there is no flash of unstyled colors.
applyLook(DEFAULT_LOOK);

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
}
