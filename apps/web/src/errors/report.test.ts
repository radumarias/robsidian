import { describe, expect, it } from "vitest";
import { CoreRequestError, internalError } from "../core/client.ts";
import type { CoreError } from "../core/protocol.gen.ts";
import { buildReport, detectPlatform, errorReports, formatReport, parseFrames } from "./report.ts";

const ctx = { appVersion: "0.0.0", platform: "linux" as const, now: new Date("2026-12-04T10:20:30Z") };

// Distinctive text of a note, its title and its path, that must never appear in a report.
const BODY = "zebra-quartz-7731 my secret diary entry";
const TITLE = "Dentist appointment for Marigold";
const PATH = "Journal/Marigold/Dentist appointment for Marigold.md";
const QUERY = "path:Marigold \"secret diary\"";
const KEY = "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ";
const LEAKS = [BODY, TITLE, PATH, QUERY, KEY, "zebra", "Marigold", "diary", "Dentist", "Journal"];

const expectClean = (text: string) => {
  for (const leak of LEAKS) expect(text).not.toContain(leak);
};

const stackWith = (...frames: string[]) => `Error: ${BODY}\n${frames.map((f) => `    at ${f}`).join("\n")}`;

describe("error report", () => {
  it("holds no note text when a plain error quotes it, in the message, name, cause and own fields", () => {
    const e = Object.assign(new SyntaxError(`Unexpected token in "${BODY}" of ${PATH}`), {
      name: `Error for ${TITLE}`,
      path: PATH,
      title: TITLE,
      detail: BODY,
      query: QUERY,
      key: KEY,
      cause: new Error(BODY),
      stack: stackWith(
        `render (https://app.example/assets/index-A1b2C3.js:10:20)`,
        `Object.open (https://app.example/assets/${encodeURIComponent(TITLE)}.js:1:2)`,
        `open ${TITLE} (https://app.example/${PATH}:3:4)`,
        `https://app.example/assets/chunk-9f.js?q=${encodeURIComponent(QUERY)}#${KEY}:5:6`,
      ),
    });
    const text = formatReport(buildReport(e, "caught", ctx));
    expectClean(text);
    const r = JSON.parse(text);
    expect(r.errorName).toBe("Error");
    expect(r.frames[0]).toEqual({ fn: "render", file: "index-A1b2C3.js", line: 10, col: 20 });
    expect(r.frames[1].file).toBe("<other>");
    expect(r.frames[2]).toMatchObject({ fn: "<anonymous>", file: "<other>" });
    expect(r.frames[3]).toMatchObject({ file: "chunk-9f.js" });
  });

  it("holds no note text when a core error carries it in message, path, fileId and detail", () => {
    const core = {
      kind: "notFound",
      code: "notFound",
      message: `no such note: ${PATH} (${BODY})`,
      retryable: false,
      fileId: KEY,
      path: PATH,
      detail: `${TITLE}: ${BODY}`,
    } as unknown as CoreError;
    const err = new CoreRequestError(core);
    expect(err.message).toContain(PATH); // the error itself does leak: the report must not
    const text = formatReport(buildReport(err, "unhandledrejection", ctx));
    expectClean(text);
    expect(JSON.parse(text)).toMatchObject({ origin: "core", kind: "notFound", code: "notFound", retryable: false, source: "unhandledrejection" });
  });

  it("reads a kind or code that is not an identifier as `other`", () => {
    const core = { ...internalError(BODY, PATH), kind: `x ${TITLE}`, code: PATH } as unknown as CoreError;
    const r = buildReport(new CoreRequestError(core), "caught", ctx);
    expect([r.kind, r.code]).toEqual(["other", "other"]);
    expectClean(formatReport(r));
  });

  it("copes with thrown values that are not errors", () => {
    for (const v of [BODY, { message: BODY, stack: BODY }, null, undefined, 42, { name: TITLE, stack: PATH }]) {
      const text = formatReport(buildReport(v, "caught", ctx));
      expectClean(text);
      expect(JSON.parse(text).frames).toEqual([]);
    }
  });

  it("has exactly the allow-listed fields", () => {
    const r = buildReport(new Error("x"), "error", ctx);
    expect(Object.keys(r).sort()).toEqual(
      ["appVersion", "code", "date", "errorName", "frames", "kind", "origin", "platform", "reportVersion", "retryable", "source"].sort(),
    );
    expect(r).toMatchObject({ appVersion: "0.0.0", platform: "linux", date: "2026-12-04" });
  });

  it("parses Gecko and WebKit stacks and bounds the frames", () => {
    const gecko = `run@https://a.example/assets/app.js:3:4\n@https://a.example/assets/app.js:5:6`;
    expect(parseFrames(gecko)).toEqual([
      { fn: "run", file: "app.js", line: 3, col: 4 },
      { fn: "<anonymous>", file: "app.js", line: 5, col: 6 },
    ]);
    expect(parseFrames(Array.from({ length: 50 }, () => "f@https://a.example/a.js:1:1").join("\n"))).toHaveLength(12);
  });

  it("reads an unrecognised app version as unknown, and a user agent as a coarse platform", () => {
    expect(buildReport(new Error(), "caught", { ...ctx, appVersion: PATH }).appVersion).toBe("unknown");
    expect(detectPlatform("Mozilla/5.0 (X11; Linux x86_64) Chrome/130")).toBe("linux");
    expect(detectPlatform("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0)")).toBe("ios");
    expect(detectPlatform("")).toBe("other");
  });

  it("keeps the last ten reports in memory", () => {
    errorReports.clear();
    for (let i = 0; i < 12; i++) errorReports.record(new Error(BODY));
    expect(errorReports.get()).toHaveLength(10);
    expectClean(errorReports.get().map(formatReport).join(""));
    errorReports.clear();
    expect(errorReports.get()).toHaveLength(0);
  });
});
