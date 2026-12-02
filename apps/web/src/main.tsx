import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App.tsx";
import { getCore } from "./core/index.ts";
import "./styles/theme.css";
import "./styles/shell.css";

// Test hook: `?e2e` hands the page's core client to end-to-end scripts (e2e/lib/fixture-vault.mjs
// loads the sample vault through it). Without the parameter nothing is exposed.
if (new URLSearchParams(location.search).has("e2e")) (window as unknown as Record<string, unknown>)["__robsidianCore"] = getCore();

const root = document.getElementById("root");
if (!root) throw new Error("missing #root element");

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
