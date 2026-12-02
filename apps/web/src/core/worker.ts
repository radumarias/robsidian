/** The dedicated module worker: loads the Wasm core and speaks the protocol with the page. */
import { createHost, randomClientId } from "./host.ts";
import { createVaultHost } from "./vaultHost.ts";

// The app compiles against the DOM lib, which has no `DedicatedWorkerGlobalScope`.
const scope = self as unknown as {
  postMessage(message: unknown, transfer: Transferable[]): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
};

const host = createHost({
  clientId: randomClientId(),
  toUi: (message, transfer) => scope.postMessage(message, transfer),
  load: async (post) => {
    // Loaded here, in the worker, so the page itself never fetches the module.
    const { default: init, CoreWorker } = await import("./pkg/core.js");
    const wasm = await init();
    // For the performance script (e2e/perf-5000.mjs): the Wasm memory's size is read here.
    (self as unknown as { robsidianWasmMemory?: WebAssembly.Memory }).robsidianWasmMemory = wasm.memory;
    // The registry and the vault locks are browser APIs the glue owns (vaultHost.ts).
    return new CoreWorker(post, createVaultHost());
  },
});

scope.addEventListener("message", (event) => host.onMessage(event.data));
