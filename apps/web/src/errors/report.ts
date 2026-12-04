/**
 * Error reports that carry no note content (row P5-09a, docs/design/hardening.md).
 *
 * A report is built from an allow-list: every field is made here from a value the code chose, never
 * copied from the error. The error's message, its `path`, `fileId` and `detail`, its `cause` and
 * anything else it carries are never read, because a message can quote a note (a JSON or regex
 * error quotes its input) and a path is a note title. What remains is the kind and code of a core
 * error, a fixed error class name, and the stack as function names and bundle file names with line
 * numbers. Nothing is sent: the user reads the report and copies it.
 */

/** Marks a report format; bump when a field is added. */
export const REPORT_VERSION = 1;

/** Error classes JavaScript itself throws. Any other class name could be made from user text, so it reads as `Error`. */
const ERROR_NAMES = new Set(["Error", "TypeError", "RangeError", "SyntaxError", "ReferenceError", "EvalError", "URIError", "DOMException", "CoreRequestError"]);
/** The error kinds and codes of the worker protocol are a closed set of identifiers; anything else reads as `other`. */
const IDENT = /^[a-zA-Z][a-zA-Z0-9]{0,39}$/;
/** A function name in a stack: an identifier path. */
const FUNCTION = /^[A-Za-z_$][\w$]{0,59}(\.[A-Za-z_$][\w$]{0,59}){0,3}$/;
/** A bundle file: the last segment of the script URL, hashed names included. */
const BUNDLE = /^[A-Za-z0-9_-]{1,60}(\.[A-Za-z0-9_-]{1,20})?\.m?js$/;
const MAX_FRAMES = 12;
const MAX_REPORTS = 10;

export interface ReportFrame {
  fn: string;
  file: string;
  line: number;
  col: number;
}

export interface ErrorReport {
  reportVersion: number;
  /** The day, `YYYY-MM-DD`, UTC. Not the time of day. */
  date: string;
  appVersion: string;
  platform: Platform;
  /** `core` for a worker-protocol error, `script` for any other thrown value, `rejection` is set in `source`. */
  origin: "core" | "script";
  source: "error" | "unhandledrejection" | "caught";
  errorName: string;
  /** Only for a core error: its kind and code. */
  kind: string | null;
  code: string | null;
  retryable: boolean | null;
  frames: ReportFrame[];
}

export type Platform = "windows" | "macos" | "linux" | "android" | "ios" | "other";

export function detectPlatform(ua: string = typeof navigator === "undefined" ? "" : navigator.userAgent): Platform {
  if (/android/i.test(ua)) return "android";
  if (/iphone|ipad|ipod/i.test(ua)) return "ios";
  if (/windows/i.test(ua)) return "windows";
  if (/mac os|macintosh/i.test(ua)) return "macos";
  if (/linux|x11|cros/i.test(ua)) return "linux";
  return "other";
}

const ident = (v: unknown): string | null => (typeof v === "string" && IDENT.test(v) ? v : null);

/** Frames of a V8 or a Gecko/WebKit stack, reduced to function name, bundle file, line and column. */
export function parseFrames(stack: unknown): ReportFrame[] {
  if (typeof stack !== "string") return [];
  const out: ReportFrame[] = [];
  for (const raw of stack.split("\n")) {
    if (out.length >= MAX_FRAMES) break;
    // V8: "    at fn (https://host/assets/index-abc.js:1:2)"  or  "    at https://host/a.js:1:2"
    // Gecko/WebKit: "fn@https://host/assets/index-abc.js:1:2"
    const m = /^\s*at\s+(?:(.*?)\s+\()?(.*?):(\d+):(\d+)\)?\s*$/.exec(raw) ?? /^(.*?)@(.*?):(\d+):(\d+)\s*$/.exec(raw);
    if (!m) continue;
    const fn = (m[1] ?? "").replace(/^(async|new)\s+/, "");
    const url = m[2] ?? "";
    // Only the last path segment, with any query or hash dropped; a `blob:` or `data:` source has none worth keeping.
    const file = /^(https?|file):/.test(url) ? (url.split(/[?#]/)[0] ?? "").split("/").pop() ?? "" : "";
    out.push({
      fn: FUNCTION.test(fn) ? fn : "<anonymous>",
      file: BUNDLE.test(file) ? file : "<other>",
      line: Math.min(Number(m[3]) || 0, 99_999_999),
      col: Math.min(Number(m[4]) || 0, 99_999),
    });
  }
  return out;
}

export interface ReportContext {
  appVersion: string;
  platform: Platform;
  now: Date;
}

/** Builds a report from anything that was thrown. Reads only: `name`, `kind`, `code`, `retryable` (core errors) and `stack`. */
export function buildReport(thrown: unknown, source: ErrorReport["source"], ctx: ReportContext): ErrorReport {
  const obj = typeof thrown === "object" && thrown !== null ? (thrown as Record<string, unknown>) : {};
  const name = typeof obj["name"] === "string" && ERROR_NAMES.has(obj["name"]) ? obj["name"] : "Error";
  // A core error (`CoreRequestError`) holds the protocol's `CoreError`; the kind and code are identifiers.
  const core = name === "CoreRequestError" && typeof obj["error"] === "object" && obj["error"] !== null ? (obj["error"] as Record<string, unknown>) : null;
  return {
    reportVersion: REPORT_VERSION,
    date: ctx.now.toISOString().slice(0, 10),
    appVersion: /^[0-9A-Za-z.+-]{1,40}$/.test(ctx.appVersion) ? ctx.appVersion : "unknown",
    platform: ctx.platform,
    origin: core ? "core" : "script",
    source,
    errorName: name,
    kind: core ? (ident(core["kind"]) ?? "other") : null,
    code: core ? (ident(core["code"]) ?? "other") : null,
    retryable: core && typeof core["retryable"] === "boolean" ? core["retryable"] : null,
    frames: parseFrames(obj["stack"]),
  };
}

export const formatReport = (r: ErrorReport): string => JSON.stringify(r, null, 2);

// --- The store: the last few reports, in memory only. ---

type Listener = () => void;
let reports: readonly ErrorReport[] = [];
const listeners = new Set<Listener>();

export const errorReports = {
  get: (): readonly ErrorReport[] => reports,
  subscribe(l: Listener) {
    listeners.add(l);
    return () => void listeners.delete(l);
  },
  record(thrown: unknown, source: ErrorReport["source"] = "caught"): ErrorReport {
    const report = buildReport(thrown, source, { appVersion: __APP_VERSION__, platform: detectPlatform(), now: new Date() });
    reports = [report, ...reports].slice(0, MAX_REPORTS);
    listeners.forEach((l) => l());
    return report;
  },
  clear() {
    reports = [];
    listeners.forEach((l) => l());
  },
};

/** Records uncaught errors and unhandled rejections. Returns the function that stops it. */
export function installErrorReporting(target: Window = window): () => void {
  const onError = (e: ErrorEvent) => errorReports.record(e.error ?? {}, "error");
  const onRejection = (e: PromiseRejectionEvent) => errorReports.record(e.reason, "unhandledrejection");
  target.addEventListener("error", onError);
  target.addEventListener("unhandledrejection", onRejection);
  return () => {
    target.removeEventListener("error", onError);
    target.removeEventListener("unhandledrejection", onRejection);
  };
}
