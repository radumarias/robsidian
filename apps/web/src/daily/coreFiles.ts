import { CoreRequestError, type CoreClient } from "../core/client.ts";
import type { FileId } from "../core/protocol.gen.ts";
import type { VaultFiles } from "./notes.ts";

type Client = Pick<CoreClient, "request">;

const parent = (path: string): string => path.slice(0, Math.max(0, path.lastIndexOf("/")));

/** `VaultFiles` over the core's worker protocol. The vault must be open. */
export function coreVaultFiles(client: Client): VaultFiles {
  const idFor = async (path: string): Promise<FileId | null> => (await client.request<"idForPath">({ type: "idForPath", path })).value;
  const isNotFound = (e: unknown) => e instanceof CoreRequestError && e.kind === "notFound";

  const list = async (dir: string | null) => {
    try {
      return (await client.request<"list">({ type: "list", dir })).value;
    } catch (e) {
      if (isNotFound(e)) return null;
      throw e;
    }
  };

  /** Make the folder and the ones above it that are missing. */
  const ensureFolder = async (folder: string): Promise<void> => {
    if (!folder) return;
    const parts = folder.split("/");
    for (let i = 1; i <= parts.length; i++) {
      const dir = parts.slice(0, i).join("/");
      const siblings = await list(parent(dir) || null);
      const lower = dir.toLowerCase();
      if (siblings?.folders.some((f) => f.toLowerCase() === lower)) continue;
      await client.request<"createFolder">({ type: "createFolder", path: dir });
    }
  };

  const files: VaultFiles = {
    async readText(path) {
      const id = await idFor(path);
      if (id === null) return null;
      const bytes = (await client.request<"readBytes">({ type: "readBytes", id })).value;
      return new TextDecoder().decode(bytes);
    },
    async writeText(path, text) {
      await ensureFolder(parent(path));
      await client.request<"writeFile">({ type: "writeFile", path, bytes: new TextEncoder().encode(text), overwrite: true, modified: null });
    },
    async createNote(path, text) {
      await ensureFolder(parent(path));
      await client.request<"createNote">({ type: "createNote", path, text });
    },
    async exists(path) {
      return (await idFor(path)) !== null;
    },
    async listNotes(folder) {
      const out: string[] = [];
      const walk = async (dir: string | null) => {
        const listing = await list(dir);
        if (!listing) return;
        for (const f of listing.files) if (f.kind === "note") out.push(f.path);
        for (const sub of listing.folders) if (!sub.split("/").some((s) => s.startsWith("."))) await walk(sub);
      };
      await walk(folder || null);
      return out;
    },
  };
  return files;
}
