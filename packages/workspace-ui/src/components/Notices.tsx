/** The notices bar: short confirmations at the bottom of the window, some with an action. */
import { useEffect, useRef, useState } from "react";
import { type Notice, dismissNotice, notices } from "../notify";

export function Notices() {
  const list = notices.use();
  return (
    <div className="notices" role="region" aria-label="Notifications" data-testid="notices">
      {list.map((n) => (
        <NoticeItem key={n.id} n={n} />
      ))}
    </div>
  );
}

function NoticeItem({ n }: { n: Notice }) {
  const [held, setHeld] = useState(false);
  const left = useRef(n.ms);
  const started = useRef(Date.now());
  useEffect(() => {
    if (held) {
      left.current -= Date.now() - started.current;
      return;
    }
    started.current = Date.now();
    const t = setTimeout(() => dismissNotice(n.id), Math.max(1200, left.current));
    return () => clearTimeout(t);
  }, [held, n.id]);
  return (
    <div
      className={`notice ${n.tone}`}
      role={n.tone === "error" ? "alert" : "status"}
      data-testid="notice"
      onPointerEnter={() => setHeld(true)}
      onPointerLeave={() => setHeld(false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
    >
      <span className="notice-text">{n.text}</span>
      {n.action && (
        <button
          type="button"
          className="notice-action"
          data-tip=""
          data-testid="notice-action"
          onClick={() => {
            dismissNotice(n.id);
            n.action?.run();
          }}
        >
          {n.action.label}
        </button>
      )}
      <button type="button" className="notice-close" aria-label="Dismiss" data-tip="" onClick={() => dismissNotice(n.id)}>
        ×
      </button>
    </div>
  );
}
