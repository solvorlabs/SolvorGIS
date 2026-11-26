/**
 * Keeps a workspace's drawn basemap in step with the project's choice and the connection:
 * works out the plan (online, offline area, installed data, custom), loads it, and stores the
 * result in `baseStyle` / `basemapStatus` for the map to merge.
 */
import { automatedSession, basemapPlan, loadBaseStyle, planKey, planLabel } from "./basemaps";
import type { Workspace } from "./store";

function online(): boolean {
  return typeof navigator === "undefined" || navigator.onLine !== false;
}

const runners = new WeakMap<Workspace, (force?: boolean) => void>();

export function attachBasemaps(ws: Workspace): () => void {
  let current = "";
  let seq = 0;
  const run = (force = false) => {
    const s = ws.getState();
    const plan = basemapPlan(s.doc, { online: s.network && !s.transport.offline, automated: automatedSession() });
    const key = planKey(plan);
    if (key === current && !force) return;
    current = key;
    const n = ++seq;
    const label = planLabel(plan);
    if (plan.mode === "installed" || plan.mode === "none" || plan.mode === "missing") {
      ws.setState({ baseStyle: null, basemapStatus: { key, plan, label, loading: false, error: null } });
      return;
    }
    ws.setState({ basemapStatus: { key, plan, label, loading: true, error: null } });
    loadBaseStyle(plan, { transport: s.transport, projectId: s.projectId, datasets: s.datasets })
      .then((base) => {
        if (n !== seq) return;
        ws.setState({ baseStyle: base, basemapStatus: { key, plan, label, loading: false, error: base ? null : "This basemap is not available here." } });
      })
      .catch((e: unknown) => {
        if (n !== seq) return;
        ws.setState({ baseStyle: null, basemapStatus: { key, plan, label, loading: false, error: e instanceof Error ? e.message : String(e) } });
      });
  };
  const unsub = ws.subscribe((st, prev) => {
    const custom = st.doc.basemap.startsWith("custom:");
    if (st.doc.basemap !== prev.doc.basemap || st.doc.basemaps !== prev.doc.basemaps || st.network !== prev.network || (custom && st.datasets !== prev.datasets)) run();
  });
  const net = () => ws.setState({ network: online() });
  if (typeof window !== "undefined") {
    window.addEventListener("online", net);
    window.addEventListener("offline", net);
  }
  ws.setState({ network: online() });
  runners.set(ws, run);
  run(true);
  return () => {
    seq++;
    runners.delete(ws);
    unsub();
    if (typeof window !== "undefined") {
      window.removeEventListener("online", net);
      window.removeEventListener("offline", net);
    }
  };
}

/** Load the basemap again (after an error, or once the network is back). */
export function retryBasemap(ws: Workspace): void {
  ws.setState({ network: online() });
  runners.get(ws)?.(true);
}
