import { CoreClient, type WorkerLike } from "./client.ts";

let client: CoreClient | null = null;

/** The page's one core client. The worker starts on first use. */
export function getCore(): CoreClient {
  client ??= new CoreClient(new Worker(new URL("./worker.ts", import.meta.url), { type: "module", name: "robsidian-core" }) as unknown as WorkerLike);
  return client;
}

export { CoreClient, CoreRequestError } from "./client.ts";
export type { CoreStatus } from "./client.ts";
