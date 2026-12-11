// The worker of scripts/agent-browser/run.mjs: the core's agent loop as the web app runs it,
// in a dedicated worker with its vault and run log in OPFS. It loads the module built from
// `crates/core/examples/agent_browser.rs`, says `ready`, then runs one call of it per
// message. Everything it says is JSON text: `tool` and `killed` reports while a call runs,
// then the call's `result`.
import init, { first, reference, second } from "./pkg/agent_browser.js";

const started = performance.now();
await init();
const initMs = performance.now() - started;

const calls = { first, reference, second };
const report = (text) => postMessage(text);

onmessage = async (e) => {
  const { cmd, args } = e.data;
  try {
    const out = await calls[cmd](...args, report);
    postMessage(JSON.stringify({ type: "result", cmd, value: JSON.parse(out) }));
  } catch (error) {
    postMessage(JSON.stringify({ type: "result", cmd, error: String(error?.message ?? error) }));
  }
};

postMessage(JSON.stringify({ type: "ready", initMs }));
