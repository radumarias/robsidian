/** The dedicated module worker: loads the Wasm core and speaks the protocol with the page. */
import { createHost, randomClientId, type MakeCore } from "./host.ts";
import { createVaultHost, type LockManagerLike } from "./vaultHost.ts";

// The app compiles against the DOM lib, which has no `DedicatedWorkerGlobalScope`.
const scope = self as unknown as {
  postMessage(message: unknown, transfer: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
  robsidianWasmMemory?: WebAssembly.Memory;
  robsidianRelay?: unknown;
};

const host = createHost({
  clientId: randomClientId(),
  toUi: (message, transfer) => scope.postMessage(message, transfer),
  load: async (): Promise<MakeCore> => {
    // Loaded here, in the worker, so the page itself never fetches the module.
    const { default: init, CoreWorker } = await import("./pkg/core.js");
    const wasm = await init();
    // For the performance script (e2e/perf-5000.mjs): the Wasm memory's size is read here.
    scope.robsidianWasmMemory = wasm.memory;
    return (post, vaultHost) => new CoreWorker(post, vaultHost);
  },
  // The registry and the vault locks are browser APIs the glue owns (vaultHost.ts).
  vaultHost: createVaultHost(),
  locks: navigator.locks as unknown as LockManagerLike,
  channel: (name) => new BroadcastChannel(name),
});
// For the two-tab test (e2e/two-tabs.mjs): roles and takeover timings.
scope.robsidianRelay = host.stats;

scope.addEventListener("message", (event) => host.onMessage(event.data));
