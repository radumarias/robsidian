import { describe, expect, it } from "vitest";
import { MemoryTreeSource } from "./memory.ts";
import type { TreeChange } from "./model.ts";
import { SwitchableTreeSource } from "./switchable.ts";

describe("SwitchableTreeSource", () => {
  it("forwards to its target and reports a switch as one reset", async () => {
    const sample = new MemoryTreeSource([{ path: "a.md", type: "file" }]);
    const vault = new MemoryTreeSource([{ path: "Notes", type: "folder" }]);
    const src = new SwitchableTreeSource(sample);
    const seen: TreeChange[] = [];
    const stop = src.subscribe((c) => seen.push(c));

    await src.createNote("b.md");
    expect(seen).toEqual([{ type: "created", entry: { path: "b.md", type: "file" } }]);

    seen.length = 0;
    expect(await src.setTarget(vault)).toEqual([{ path: "Notes", type: "folder" }]);
    expect(seen).toEqual([{ type: "reset", entries: [{ path: "Notes", type: "folder" }] }]);
    expect(src.current).toBe(vault);

    // Changes now come from the new target only.
    seen.length = 0;
    await src.createFolder("Notes/Sub");
    await sample.createNote("c.md");
    expect(seen).toEqual([{ type: "created", entry: { path: "Notes/Sub", type: "folder" } }]);
    expect((await src.load()).map((e) => e.path)).toEqual(["Notes", "Notes/Sub"]);
    stop();
  });
});
