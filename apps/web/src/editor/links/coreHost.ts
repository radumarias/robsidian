// The editor's `LinkHost` over the core's worker protocol: `resolveLinks` and `suggestLinks` for
// links, `readText` and `readBytes` for embeds, `createNote` for a link to a note that is not
// there. Paths become ids with `idForPath`.
import type { CoreClient } from "../../core/client.ts";
import { CoreRequestError } from "../../core/client.ts";
import type { Event as CoreEvent, FileId } from "../../core/protocol.gen.ts";
import { requestReveal, type LinkHost, type OpenOptions, type VaultChange } from "./host.ts";
import { titleOf } from "./parse.ts";

export interface CoreHostDeps {
  client: Pick<CoreClient, "request" | "onEvent">;
  /** Show a note in the workspace (a tab). */
  openNote(path: string, title: string): void;
  /** Make an empty note, as the file tree does, so the tree shows it too. */
  createNote(path: string): Promise<void>;
}

export function coreLinkHost(deps: CoreHostDeps): LinkHost {
  const { client } = deps;
  const ids = new Map<string, FileId>();

  const idFor = async (path: string, signal?: AbortSignal): Promise<FileId> => {
    const known = ids.get(path);
    if (known !== undefined) return known;
    const found = (await client.request<"idForPath">({ type: "idForPath", path }, { signal })).value;
    if (found === null) throw new Error(`"${path}" is not in the vault`);
    ids.set(path, found);
    return found;
  };

  const change = (event: CoreEvent): VaultChange | null => {
    switch (event.type) {
      case "entryCreated":
      case "entryRenamed":
      case "entryDeleted":
      case "fileIdReplaced":
        ids.clear();
        return { structure: true, ids: [], all: false };
      case "folderRenamed":
      case "folderDeleted":
        ids.clear();
        return { structure: true, ids: [], all: false };
      case "indexUpdated":
        return { structure: false, ids: event.ids, all: event.all };
      default:
        return null;
    }
  };

  return {
    async resolve(from, targets, signal) {
      const id = await idFor(from, signal);
      return (await client.request<"resolveLinks">({ type: "resolveLinks", from: id, targets }, { signal })).value;
    },
    async suggest(from, query, limit, signal) {
      const id = await idFor(from, signal);
      return (await client.request<"suggestLinks">({ type: "suggestLinks", from: id, query, limit }, { signal })).value;
    },
    async readText(id) {
      return (await client.request<"readText">({ type: "readText", id })).value;
    },
    async readBytes(id) {
      return (await client.request<"readBytes">({ type: "readBytes", id })).value;
    },
    async query(request, signal) {
      return (await client.request<"query">({ type: "query", request }, { signal })).value;
    },
    open(path: string, options: OpenOptions = {}) {
      if (options.heading || options.block) requestReveal({ path, heading: options.heading ?? null, block: options.block ?? null });
      deps.openNote(path, titleOf(path));
    },
    async create(path) {
      try {
        await deps.createNote(path);
      } catch (e) {
        // Made in the meantime (another link, another tab): open what is there.
        const exists = (e as { code?: unknown }).code === "nameCollision" || (e instanceof CoreRequestError && e.kind === "alreadyExists");
        if (!exists) throw e;
      }
      deps.openNote(path, titleOf(path));
      return path;
    },
    subscribe(listener) {
      return client.onEvent((_sub, event) => {
        const c = change(event);
        if (c) listener(c);
      });
    },
  };
}
