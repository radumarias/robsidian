import { describe, expect, it, vi } from "vitest";
import { createHost, type Post, type WasmCore } from "./host.ts";
import type { ServerMessage } from "./protocol.gen.ts";

function setup() {
  const received: Array<[string, unknown]> = [];
  const toUi = vi.fn();
  let post!: Post;
  let finish!: (core: WasmCore) => void;
  let fail!: (e: unknown) => void;
  const core: WasmCore = {
    receive: (client, message) => received.push([client, message]),
    client_gone: vi.fn(),
    free: vi.fn(),
  };
  const host = createHost({
    clientId: "client-1",
    toUi,
    load: (p) => {
      post = p;
      return new Promise<WasmCore>((resolve, reject) => {
        finish = resolve;
        fail = reject;
      });
    },
  });
  return { host, received, toUi, core, finish: (c = core) => finish(c), fail: (e: unknown) => fail(e), post: (...a: Parameters<Post>) => post(...a) };
}
const tick = () => new Promise((r) => setTimeout(r, 0));

describe("worker host", () => {
  it("keeps messages that arrive while the module loads, in order", async () => {
    const t = setup();
    t.host.onMessage("one");
    t.host.onMessage("two");
    expect(t.received).toEqual([]);
    t.finish();
    await tick();
    t.host.onMessage("three");
    expect(t.received).toEqual([["client-1", "one"], ["client-1", "two"], ["client-1", "three"]]);
  });

  it("posts what the core posts, with its transfer list", () => {
    const t = setup();
    const message: ServerMessage = { type: "epoch", epoch: "0123456789abcdef" };
    const buffer = new ArrayBuffer(1);
    t.post("client-1", message, [buffer]);
    expect(t.toUi).toHaveBeenCalledWith(message, [buffer]);
  });

  it("posts fatal when the module fails to load, and drops what was queued", async () => {
    const t = setup();
    t.host.onMessage("hello");
    t.fail(new Error("no wasm"));
    await tick();
    expect(t.toUi).toHaveBeenCalledWith({ type: "fatal", message: "no wasm" }, []);
    t.host.onMessage("later");
    expect(t.received).toEqual([]);
  });

  it("tells the core its client is gone on close", async () => {
    const t = setup();
    t.finish();
    await tick();
    t.host.close();
    expect(t.core.client_gone).toHaveBeenCalledWith("client-1");
    expect(t.core.free).toHaveBeenCalled();
  });
});
