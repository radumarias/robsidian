import { useState, useSyncExternalStore } from "react";
import { errorReports, formatReport } from "./report.ts";

/** Settings section: the reports of this session, to read and copy. Nothing here goes anywhere by itself. */
export function ErrorReportsSection() {
  const reports = useSyncExternalStore(errorReports.subscribe, errorReports.get);
  const [copied, setCopied] = useState(false);
  const text = reports.map(formatReport).join("\n");
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  };
  return (
    <section className="error-reports" aria-labelledby="error-reports-title" data-testid="error-reports">
      <h3 id="error-reports-title">Error reports</h3>
      <p className="muted">
        When something fails, a report is made here on this device. It holds the app version, the platform, the kind of error and where in
        the code it happened. It never holds note text, titles, paths, searches or keys, and it is never sent: copy it into a bug report if
        you choose to.
      </p>
      {reports.length === 0 ? (
        <p className="muted" data-testid="error-reports-empty">
          No errors in this session.
        </p>
      ) : (
        <>
          <label htmlFor="error-report-text" className="sr-only">
            Error report text
          </label>
          <textarea id="error-report-text" className="error-report-text" readOnly rows={8} value={text} data-testid="error-report-text" />
          <div className="error-report-actions">
            <button type="button" className="btn" onClick={() => void copy()}>
              Copy report
            </button>
            <button type="button" className="btn" onClick={() => errorReports.clear()}>
              Clear
            </button>
            <span role="status" className="muted">
              {copied ? "Copied" : ""}
            </span>
          </div>
        </>
      )}
    </section>
  );
}

/** A small notice in the shell when a report was made since the last time it was dismissed. */
export function ErrorReportNotice({ onView }: { onView: () => void }) {
  const reports = useSyncExternalStore(errorReports.subscribe, errorReports.get);
  const [seen, setSeen] = useState<readonly unknown[]>([]);
  if (reports.length === 0 || reports === seen) return null;
  return (
    <div className="error-notice" role="alert" data-testid="error-notice">
      <span>Something went wrong. A report with no note content was made on this device.</span>
      <button type="button" className="btn" onClick={onView}>
        View report
      </button>
      <button type="button" className="btn" onClick={() => setSeen(reports)}>
        Dismiss
      </button>
    </div>
  );
}
