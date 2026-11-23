/**
 * Crash guard: when one part of the UI fails while drawing, only that part is replaced by a
 * short explanation with "Try again"; the map, the other panels and autosave keep working.
 * The whole-screen variant is the last line, for failures outside any panel.
 */
import { Component, Fragment, type ReactNode, useState } from "react";
import { copyText } from "../clipboard";
import { buildReport, logError, saveReport } from "../diagnostics";
import { notify } from "../notify";
import { openDialog } from "./Dialogs";

interface Props {
  /** What failed, in the person's words ("Layers", "The map", "Analyze"). */
  name: string;
  /** quiet: a small overlay; it disappears and a notice says so. */
  variant?: "panel" | "overlay" | "screen" | "quiet";
  /** Panel variant: close the panel. */
  onClose?: () => void;
  /** Screen variant: leave to the project list. */
  onExit?: () => void;
  /** A new value clears the error (e.g. another panel was opened). */
  resetKey?: unknown;
  children: ReactNode;
}

export class CrashGuard extends Component<Props, { error: Error | null; tries: number }> {
  override state = { error: null as Error | null, tries: 0 };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  override componentDidCatch(error: Error, info: { componentStack?: string | null }) {
    logError(this.props.name, error, info.componentStack ?? undefined);
    if (this.props.variant === "quiet") {
      notify(`${this.props.name} stopped working and was hidden.`, { tone: "error", action: { label: "Report", run: () => openDialog("report", `${this.props.name} stopped working: ${error.message}`) } });
    }
  }

  override componentDidUpdate(prev: Props) {
    if (prev.resetKey !== this.props.resetKey && this.state.error) this.setState({ error: null });
  }

  retry = () => this.setState((s) => ({ error: null, tries: s.tries + 1 }));

  override render() {
    const { error, tries } = this.state;
    if (!error) return <Fragment key={tries}>{this.props.children}</Fragment>;
    const { name, variant = "panel", onClose, onExit } = this.props;
    if (variant === "quiet") return null;
    if (variant === "screen") return <CrashScreen error={error} onRetry={this.retry} onExit={onExit} />;
    return (
      <div className={`crash crash-${variant}`} role="alert" data-testid="crash">
        <h2>{name} stopped working</h2>
        <p>Something went wrong while showing this part of Solvor GIS. The rest of the app still works, and your saved work is not affected.</p>
        <div className="crash-actions">
          <button type="button" className="btn primary" onClick={this.retry} data-testid="crash-retry">
            Try again
          </button>
          {onClose && (
            <button type="button" className="btn" onClick={onClose}>
              Close panel
            </button>
          )}
          <button type="button" className="btn" onClick={() => openDialog("report", `${name} stopped working: ${error.message}`)}>
            Report a problem
          </button>
        </div>
        <details>
          <summary>Technical details</summary>
          <pre>{error.message}</pre>
        </details>
      </div>
    );
  }
}

/** Whole-window fallback. It does not rely on any other part of the app being alive. */
export function CrashScreen({ error, onRetry, onExit }: { error: Error; onRetry?: () => void; onExit?: () => void }) {
  const [note, setNote] = useState("");
  const report = () => buildReport({ description: note || `The app stopped working: ${error.message}`, details: true });
  return (
    <div className="crash-screen" role="alert" data-testid="crash-screen">
      <div className="crash-card">
        <h1>Solvor GIS hit a problem</h1>
        <p>Something went wrong and this screen could not be shown. Projects are saved as you work, so changes up to the last save are kept.</p>
        <div className="crash-actions">
          {onRetry && (
            <button type="button" className="btn primary" onClick={onRetry}>
              Try again
            </button>
          )}
          {onExit && (
            <button type="button" className="btn" onClick={onExit}>
              Back to projects
            </button>
          )}
          <button type="button" className="btn" onClick={() => window.location.reload()}>
            Restart Solvor GIS
          </button>
        </div>
        <h2>Tell us what happened</h2>
        <label className="field">
          What were you doing? (optional)
          <textarea rows={3} value={note} onChange={(e) => setNote(e.target.value)} />
        </label>
        <div className="crash-actions">
          <button type="button" className="btn" onClick={() => void copyText(report(), "Problem report")}>
            Copy report
          </button>
          <button type="button" className="btn" onClick={() => void saveReport(report()).then((m) => notify(m, { tone: "success" })).catch((e: unknown) => notify(`Could not save the report: ${String(e)}`, { tone: "error" }))}>
            Save report file
          </button>
        </div>
        <details>
          <summary>Technical details</summary>
          <pre>{error.stack ?? error.message}</pre>
        </details>
      </div>
    </div>
  );
}
