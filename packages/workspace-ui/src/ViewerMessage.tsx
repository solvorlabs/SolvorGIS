export function ViewerMessage({ title, text, action }: { title: string; text: string; action?: { label: string; run: () => void } }) {
  return (
    <main className="picker">
      <div className="picker-card" role="alert">
        <h1>{title}</h1>
        <p>{text}</p>
        {action && (
          <button type="button" className="btn primary" onClick={action.run}>
            {action.label}
          </button>
        )}
      </div>
    </main>
  );
}
