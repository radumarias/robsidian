import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App.tsx";
import { getCore } from "./core/index.ts";
import { useShell } from "./state/index.ts";
import { applyAppearance } from "./state/appearance.ts";
import { installErrorReporting } from "./errors/report.ts";
import { vaultSession } from "./vault/index.ts";
import "./styles/theme.css";
import "./styles/shell.css";

// Test hook: `?e2e` hands the page's core client to end-to-end scripts (e2e/lib/fixture-vault.mjs
// loads the sample vault through it). Without the parameter nothing is exposed.
if (new URLSearchParams(location.search).has("e2e")) {
  const w = window as unknown as Record<string, unknown>;
  w["__robsidianCore"] = getCore();
  // P1-18's e2e check that the passkey and the phrase unwrap the same vault key: a fingerprint
  // (truncated SHA-256 with a prefix) of the open vault's key, `null` while no unlocked vault is
  // open. It never reads the lock record. Remove or re-review it in P4-05a, when the key encrypts.
  w["__robsidianLockFingerprint"] = () => vaultSession.fingerprint();
}

// Uncaught errors become reports kept in memory (no note content, never sent).
installErrorReporting();

// Theme, palette and font size go on the page before React renders, so a reload does not flash
// the default colours first.
applyAppearance(document.documentElement, useShell.getState().settings);

const root = document.getElementById("root");
if (!root) throw new Error("missing #root element");

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
