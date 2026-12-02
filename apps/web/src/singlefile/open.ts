import { useShell } from "../state/index.ts";
import { handleTarget, registerSingleFile, type SaveTarget } from "./files.ts";

const MD = /\.(md|markdown|mdown)$/i;

interface OpenPickerWindow {
  showOpenFilePicker?: (o: { multiple: boolean; types: unknown[] }) => Promise<FileSystemFileHandle[]>;
}
interface HandleItem extends DataTransferItem {
  getAsFileSystemHandle?: () => Promise<FileSystemHandle | null>;
}

type Notify = (message: string) => void;
let notify: Notify = (m) => window.alert(m);
/** Where open errors are shown. The shell sets this to its status line. */
export function setOpenErrorHandler(fn: Notify): void {
  notify = fn;
}

async function openBytes(file: File, target: SaveTarget | null): Promise<void> {
  try {
    const f = registerSingleFile(file.name, new Uint8Array(await file.arrayBuffer()), target);
    useShell.getState().dispatch({ type: "openTab", path: f.path, title: f.name.replace(MD, "") });
  } catch (e) {
    notify(`Cannot open ${file.name}: ${e instanceof Error ? e.message : String(e)}`);
  }
}

/** Open from a file handle, so Save writes back to the same file. */
async function openHandle(handle: FileSystemFileHandle): Promise<void> {
  await openBytes(await handle.getFile(), handleTarget(handle));
}

let input: HTMLInputElement | null = null;

/** "Open file…": the File System Access picker where there is one, else an `<input type=file>`. */
export async function openFileDialog(): Promise<void> {
  const pick = (window as unknown as OpenPickerWindow).showOpenFilePicker;
  if (pick) {
    try {
      const handles = await pick.call(window, {
        multiple: true,
        types: [{ description: "Markdown", accept: { "text/markdown": [".md", ".markdown"] } }],
      });
      for (const h of handles) await openHandle(h);
    } catch (e) {
      if (!(e instanceof DOMException && e.name === "AbortError")) notify(`Cannot open file: ${String(e)}`);
    }
    return;
  }
  if (!input) {
    input = document.createElement("input");
    input.type = "file";
    input.accept = ".md,.markdown,text/markdown";
    input.multiple = true;
    input.hidden = true;
    input.dataset["testid"] = "open-file-input";
    input.addEventListener("change", () => {
      for (const f of Array.from(input?.files ?? [])) void openBytes(f, null);
      if (input) input.value = "";
    });
    document.body.appendChild(input);
  }
  input.click();
}

const hasFiles = (e: DragEvent) => Array.from(e.dataTransfer?.types ?? []).includes("Files");

/** Open `.md` files dropped on the window. Returns the cleanup. */
export function installDropTarget(): () => void {
  const over = (e: DragEvent) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    document.documentElement.classList.add("drop-active");
  };
  const leave = (e: DragEvent) => {
    if (e.relatedTarget === null) document.documentElement.classList.remove("drop-active");
  };
  const drop = (e: DragEvent) => {
    document.documentElement.classList.remove("drop-active");
    if (!hasFiles(e) || !e.dataTransfer) return;
    e.preventDefault();
    const items = Array.from(e.dataTransfer.items);
    const files = Array.from(e.dataTransfer.files);
    // Handles must be requested synchronously: the items are gone after the event.
    const handles = items.map((it) => (it as HandleItem).getAsFileSystemHandle?.() ?? Promise.resolve(null));
    void (async () => {
      for (let i = 0; i < files.length; i++) {
        const file = files[i];
        if (!file) continue;
        if (!MD.test(file.name) && file.type !== "text/markdown") {
          notify(`${file.name} is not a Markdown file.`);
          continue;
        }
        const h = await (handles[i] ?? Promise.resolve(null)).catch(() => null);
        if (h && h.kind === "file") await openHandle(h as FileSystemFileHandle);
        else await openBytes(file, null);
      }
    })();
  };
  window.addEventListener("dragover", over);
  window.addEventListener("dragleave", leave);
  window.addEventListener("drop", drop);
  return () => {
    window.removeEventListener("dragover", over);
    window.removeEventListener("dragleave", leave);
    window.removeEventListener("drop", drop);
  };
}

