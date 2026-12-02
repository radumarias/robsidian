// Builds the Rust core for the browser: `robsidian-core-wasm` for wasm32-unknown-unknown,
// then `wasm-bindgen --target web` into src/core/pkg/ (gitignored).
//
//   pnpm --filter web build:core          always build
//   pnpm --filter web build:core -- --if-missing   build only when src/core/pkg is absent
//   pnpm --filter web build:core -- --debug        a debug build (faster, much larger)
// ROBSIDIAN_SKIP_CORE_BUILD=1 acts like --if-missing.
//
// Needs the Rust toolchain from rust-toolchain.toml (it has the wasm32 target) and
// `wasm-bindgen-cli` at the same version as the `wasm-bindgen` crate:
//   cargo install --locked wasm-bindgen-cli --version 0.2.130
// `wasm-opt` (binaryen) is used when it is on the PATH and skipped otherwise.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, statSync, renameSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../..");
const outDir = resolve(here, "../src/core/pkg");
const args = new Set(process.argv.slice(2));
const profile = args.has("--debug") ? "debug" : "release";

// CI builds the module once in the `wasm` job and hands it to the `web` job, which sets
// ROBSIDIAN_SKIP_CORE_BUILD so that `pnpm build` does not build it a second time.
if ((args.has("--if-missing") || process.env.ROBSIDIAN_SKIP_CORE_BUILD) && existsSync(join(outDir, "core.js"))) {
  console.log("build-core: src/core/pkg exists, skipping (run `pnpm --filter web build:core` to rebuild)");
  process.exit(0);
}

function run(cmd, argv, { optional = false } = {}) {
  console.log(`build-core: ${cmd} ${argv.join(" ")}`);
  const result = spawnSync(cmd, argv, { cwd: root, stdio: "inherit" });
  if (result.error?.code === "ENOENT") {
    if (optional) return false;
    console.error(`build-core: \`${cmd}\` not found on the PATH`);
    process.exit(1);
  }
  if (result.status !== 0) {
    if (optional) return false;
    process.exit(result.status ?? 1);
  }
  return true;
}

// The wasm-bindgen CLI must match the library version, or it refuses the module.
const lock = readFileSync(join(root, "Cargo.lock"), "utf8");
const wanted = /name = "wasm-bindgen"\nversion = "([^"]+)"/.exec(lock)?.[1];
const have = spawnSync("wasm-bindgen", ["--version"], { encoding: "utf8" });
if (have.error || have.status !== 0) {
  console.error(`build-core: wasm-bindgen-cli is not installed. Run:\n  cargo install --locked wasm-bindgen-cli --version ${wanted}`);
  process.exit(1);
}
if (wanted && !have.stdout.includes(wanted)) {
  console.error(`build-core: ${have.stdout.trim()} does not match the wasm-bindgen crate ${wanted}. Run:\n  cargo install --locked wasm-bindgen-cli --version ${wanted} --force`);
  process.exit(1);
}

const cargoArgs = ["build", "-p", "robsidian-core-wasm", "--target", "wasm32-unknown-unknown"];
if (profile === "release") cargoArgs.push("--release");
run("cargo", cargoArgs);

// Cargo puts its output in CARGO_TARGET_DIR when that is set (relative to the workspace root).
const targetDir = resolve(root, process.env.CARGO_TARGET_DIR || "target");
const wasm = join(targetDir, "wasm32-unknown-unknown", profile, "robsidian_core_wasm.wasm");
run("wasm-bindgen", [wasm, "--target", "web", "--out-dir", outDir, "--out-name", "core", "--typescript"]);

const bg = join(outDir, "core_bg.wasm");
if (profile === "release") {
  const opt = join(outDir, "core_bg.opt.wasm");
  if (run("wasm-opt", ["-Os", "--enable-bulk-memory", "--enable-nontrapping-float-to-int", "-o", opt, bg], { optional: true })) {
    renameSync(opt, bg);
  } else {
    console.log("build-core: wasm-opt not available, keeping the unoptimized module");
  }
}
console.log(`build-core: core_bg.wasm is ${(statSync(bg).size / 1024).toFixed(0)} KiB`);
