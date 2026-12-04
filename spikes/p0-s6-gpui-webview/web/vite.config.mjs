// Builds the spike's editor page: the repo's CodeMirror editor (`apps/web/src/editor`) and a
// bridge to the GPUI host. Run through the web app's Vite (see ../build-web.sh), so no imports
// from `vite` here: this folder has no node_modules of its own.
import { fileURLToPath } from "node:url";

const here = fileURLToPath(new URL(".", import.meta.url));
const webModules = fileURLToPath(new URL("../../../apps/web/node_modules/", import.meta.url));

export default {
  root: here,
  // Relative URLs, so the bundle loads from any origin: the custom protocol here.
  base: "./",
  build: {
    outDir: fileURLToPath(new URL("./dist/", import.meta.url)),
    emptyOutDir: true,
    target: "es2022",
  },
  resolve: {
    // `main.ts` needs CodeMirror's own `EditorView`; take the copy the editor itself resolves.
    alias: [{ find: /^@codemirror\/(view|state)$/, replacement: `${webModules}@codemirror/$1` }],
  },
};
