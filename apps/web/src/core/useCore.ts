import { useSyncExternalStore } from "react";
import { getCore } from "./index.ts";
import type { CoreStatus } from "./client.ts";

/** The core's handshake state, live. Starts the worker on first use. */
export function useCoreStatus(): CoreStatus {
  const core = getCore();
  return useSyncExternalStore(core.subscribeStatus, () => core.status);
}
