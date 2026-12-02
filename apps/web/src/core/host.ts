/**
 * The worker's side of the glue: loads the Wasm core, feeds it the UI's messages and posts
 * what it answers. Kept apart from `worker.ts` so a test can drive it without a Worker.
 *
 * One UI and one core: this tab is its own leader. Locks, the tab channel and followers
 * (worker-protocol.md, "The follower relay") come with the vault rows.
 */
import type { ServerMessage } from "./protocol.gen.ts";

/** The `CoreWorker` class `wasm-bindgen` generates, as far as the host uses it. */
export interface WasmCore {
  receive(client: string, message: unknown): void;
  client_gone(client: string): void;
  free(): void;
}

export type Post = (to: string, message: ServerMessage, transfer: Transferable[]) => void;

export interface HostOptions {
  /** Loads the module and makes the core; its `post` is the one to give `CoreWorker`. */
  load: (post: Post) => Promise<WasmCore>;
  /** Delivers a message to the UI (`self.postMessage`). */
  toUi: (message: ServerMessage, transfer: Transferable[]) => void;
  /** This worker's `ClientId`. */
  clientId: string;
}

export interface Host {
  /** One message from the UI. Messages that arrive while the module loads are kept in order. */
  onMessage(message: unknown): void;
  /** The tab is going away. */
  close(): void;
}

export function randomClientId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function createHost({ load, toUi, clientId }: HostOptions): Host {
  let core: WasmCore | null = null;
  let queue: unknown[] | null = [];

  const loading = load((_to, message, transfer) => toUi(message, transfer)).then(
    (loaded) => {
      core = loaded;
      const early = queue ?? [];
      queue = null;
      for (const message of early) core.receive(clientId, message);
    },
    (error: unknown) => {
      queue = null;
      toUi({ type: "fatal", message: error instanceof Error ? error.message : String(error) }, []);
    },
  );
  void loading;

  return {
    onMessage(message) {
      if (core) core.receive(clientId, message);
      else queue?.push(message);
    },
    close() {
      core?.client_gone(clientId);
      core?.free();
      core = null;
    },
  };
}
