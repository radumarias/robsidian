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
  /** TEMPORARY (see `DevRequest`). */
  openScratchVault?(notes: [string, string][]): Promise<unknown>;
}

/**
 * TEMPORARY, for development and the end-to-end tests: requests that are not part of the
 * worker protocol and that only this tab's worker answers, with a `devReply`. The one there is
 * opens an in-memory vault with some notes in it, until `openVault` with the `memory` spec and
 * `createNote` are wired (P1-01c); then the tests use those and this goes.
 */
export interface DevRequest {
  type: "dev";
  id: number;
  op: "openScratchVault";
  notes: [string, string][];
}

export interface DevReply {
  type: "devReply";
  id: number;
  ok: boolean;
  value: unknown;
}

export function isDevRequest(message: unknown): message is DevRequest {
  return typeof message === "object" && message !== null && (message as { type?: unknown }).type === "dev";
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

  const dev = async (request: DevRequest): Promise<DevReply> => {
    await loading;
    try {
      if (!core?.openScratchVault) throw new Error("this core has no scratch vault");
      return { type: "devReply", id: request.id, ok: true, value: await core.openScratchVault(request.notes) };
    } catch (error) {
      return { type: "devReply", id: request.id, ok: false, value: error instanceof Error ? error.message : String(error) };
    }
  };

  return {
    onMessage(message) {
      if (isDevRequest(message)) {
        void dev(message).then((reply) => toUi(reply as unknown as ServerMessage, []));
        return;
      }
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
