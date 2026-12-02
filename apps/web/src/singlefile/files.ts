import { decodeFile, encodeFile, type FileFormat } from "./text.ts";

/** Tab path prefix of a file opened without a vault. */
export const FILE_PREFIX = "file:";
export const isSingleFilePath = (path: string) => path.startsWith(FILE_PREFIX);

/** Where Save writes. JS file handles stay here in the UI; the core worker never sees them. */
export interface SaveTarget {
  write(bytes: Uint8Array): Promise<void>;
}

export interface SingleFile {
  readonly path: string;
  readonly name: string;
  /** Current editor text. */
  text: string;
  /** Format of the last bytes read or written. */
  format: FileFormat;
  target: SaveTarget | null;
}

const files = new Map<string, SingleFile>();
const listeners = new Set<() => void>();
const emit = () => listeners.forEach((l) => l());

export function subscribeFiles(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export const getSingleFile = (path: string) => files.get(path);
export const isDirty = (path: string) => {
  const f = files.get(path);
  return f !== undefined && f.text !== f.format.text;
};
export const anyDirty = () => [...files.keys()].some(isDirty);
export const forgetSingleFile = (path: string) => {
  if (files.delete(path)) emit();
};
export const clearSingleFiles = () => {
  files.clear();
  emit();
};

/** Register bytes as an open file and return its tab path (`file:<name>`, made unique if open). */
export function registerSingleFile(name: string, bytes: Uint8Array, target: SaveTarget | null): SingleFile {
  const format = decodeFile(bytes);
  let path = FILE_PREFIX + name;
  for (let n = 2; files.has(path); n++) path = `${FILE_PREFIX}${name} (${n})`;
  const file: SingleFile = { path, name, text: format.text, format, target };
  files.set(path, file);
  emit();
  return file;
}

export function setText(path: string, text: string): void {
  const f = files.get(path);
  if (!f || f.text === text) return;
  const was = isDirty(path);
  f.text = text;
  if (was !== isDirty(path)) emit();
}

/** Save to the file's own target, else a Save picker, else a download. Resolves false if cancelled. */
export async function saveSingleFile(path: string): Promise<boolean> {
  const f = files.get(path);
  if (!f) return false;
  const bytes = encodeFile(f.text, f.format);
  if (!f.target) {
    const target = await chooseSaveTarget(f.name);
    if (target === "cancelled") return false;
    f.target = target;
  }
  const target = f.target ?? downloadTarget(f.name);
  await target.write(bytes);
  f.format = { ...f.format, bytes, text: f.text };
  emit();
  return true;
}

export function downloadTarget(name: string): SaveTarget {
  return {
    write: async (bytes) => {
      const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "text/markdown" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = name;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    },
  };
}

export function handleTarget(handle: FileSystemFileHandle): SaveTarget {
  return {
    write: async (bytes) => {
      const w = await handle.createWritable();
      try {
        await w.write(bytes as BufferSource);
      } finally {
        await w.close();
      }
    },
  };
}

interface SavePickerWindow {
  showSaveFilePicker?: (o: { suggestedName: string; types: unknown[] }) => Promise<FileSystemFileHandle>;
}

/** `showSaveFilePicker` where available; otherwise null, which means a download. */
async function chooseSaveTarget(name: string): Promise<SaveTarget | null | "cancelled"> {
  const pick = (window as unknown as SavePickerWindow).showSaveFilePicker;
  if (!pick) return null;
  try {
    return handleTarget(await pick.call(window, { suggestedName: name, types: [{ description: "Markdown", accept: { "text/markdown": [".md"] } }] }));
  } catch (e) {
    if (e instanceof DOMException && e.name === "AbortError") return "cancelled";
    throw e;
  }
}

export const warnUnsaved = (name: string) =>
  window.confirm(`"${name}" has unsaved changes. Close it and discard them?`);
