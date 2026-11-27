/** The live state of one download: what is happening, time so far, Cancel, and the outcome. */
import { type Download, cancelDownload, elapsedText, isActive, useElapsed } from "../downloads";

export function DownloadStatus({ d, testId = "download-status" }: { d: Download | undefined; testId?: string }) {
  const active = isActive(d);
  const secs = useElapsed(d?.startedAt ?? 0, active);
  if (!d) return null;
  if (active) {
    return (
      <div className={`dl-status ${d.stage}`} role="status" aria-live="polite" data-testid={testId} data-stage={d.stage}>
        <span className="dl-spinner" aria-hidden="true" />
        <span className="dl-text">{d.text}</span>
        <span className="dl-time" aria-label={`${secs} seconds so far`}>
          {elapsedText(secs)}
        </span>
        {d.cancellable && (
          <button type="button" className="link-btn" onClick={() => cancelDownload(d.id)} data-testid={`${testId}-cancel`} data-tip="Stop this download">
            Cancel
          </button>
        )}
      </div>
    );
  }
  return (
    <p className={`dl-status ${d.stage}`} role="status" data-testid={testId} data-stage={d.stage}>
      <span className="dl-text">{d.stage === "cancelled" ? "Cancelled." : d.result}</span>{" "}
      {d.stage === "done" && d.action && (
        <button type="button" className="link-btn" onClick={d.action.run}>
          {d.action.label}
        </button>
      )}
      {(d.stage === "failed" || d.stage === "cancelled") && d.retry && (
        <button type="button" className="link-btn" onClick={d.retry} data-testid={`${testId}-retry`}>
          {d.stage === "failed" ? "Try again" : "Start again"}
        </button>
      )}
    </p>
  );
}
