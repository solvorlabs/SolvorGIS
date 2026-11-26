/** "How to" links next to features, the guide reader, and the guide list in Help. */
import { type GuideId, GUIDES, guideById } from "../guides";
import { openDialog } from "./Dialogs";

/** A small link that opens the guide for the feature it sits next to. */
export function GuideLink({ id, label }: { id: GuideId; label?: string }) {
  const g = guideById(id);
  if (!g) return null;
  return (
    <p className="guide-link">
      <button type="button" className="link-btn" data-tip="A short how-to" data-testid={`guide-${id}`} onClick={() => openDialog("guide", id)}>
        <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true">
          <circle cx="8" cy="8" r="6.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
          <path d="M6.3 6.2a1.8 1.8 0 1 1 2.6 1.6c-.6.3-.9.7-.9 1.3v.3M8 11.4v.1" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
        </svg>
        {label ?? `How to: ${g.title.charAt(0).toLowerCase()}${g.title.slice(1)}`}
      </button>
    </p>
  );
}

export function GuideBody({ id }: { id: string | undefined }) {
  const g = guideById(id);
  if (!g) return <p className="muted">This guide is not available.</p>;
  return (
    <div className="guide" data-testid="guide">
      <p className="guide-where">
        <span className="muted">Where:</span> {g.where}
      </p>
      <p className="modal-lede">{g.intro}</p>
      <ol className="guide-steps">
        {g.steps.map((s) => (
          <li key={s}>{s}</li>
        ))}
      </ol>
      {g.notes && g.notes.length > 0 && (
        <>
          <h3 className="guide-h">Good to know</h3>
          <ul className="guide-notes">
            {g.notes.map((n) => (
              <li key={n}>{n}</li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** Every guide, for Help. */
export function GuideList() {
  return (
    <ul className="guide-list" aria-label="Guides">
      {GUIDES.map((g) => (
        <li key={g.id}>
          <button type="button" className="link-btn" onClick={() => openDialog("guide", g.id)} data-tip={g.where}>
            {g.title}
          </button>
        </li>
      ))}
    </ul>
  );
}
