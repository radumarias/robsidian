import { createBrowserStorage } from "../storage/storage.ts";
import { createShellStore } from "./shell.ts";

export const { store: useShell, flush: flushShell } = createShellStore(createBrowserStorage());

if (typeof window !== "undefined") {
  window.addEventListener("pagehide", flushShell);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "hidden") flushShell();
  });
}
