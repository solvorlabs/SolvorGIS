/** Analysis jobs in the workspace: refresh the job list and add finished outputs to the map. */
import { JOB_ACTIVE, type JobRecord } from "./data";
import type { Workspace } from "./store";
import { addUserLayer, upsertDataset } from "./userdata";

/** Reload the project's recent jobs; outputs of tracked jobs that just succeeded join the map. */
export async function refreshJobs(ws: Workspace): Promise<JobRecord[]> {
  const s = ws.getState();
  const api = s.transport.data?.jobs;
  if (!api) return [];
  const jobs = await api.list(s.projectId, 60);
  const before = new Map(s.jobs.map((j) => [j.id, j.state]));
  ws.setState({ jobs });
  const tracked = new Set(ws.getState().trackedJobs);
  for (const j of jobs) {
    const was = before.get(j.id);
    if (!tracked.has(j.id) || was === j.state || !j.state || JOB_ACTIVE.includes(j.state)) continue;
    if (j.state === "succeeded" && j.result) {
      // Intermediate chain steps stay in the project but only the last step is drawn.
      const consumers = jobs.filter((x) => x.dependsOn.includes(j.id));
      if (consumers.length === 0) await addOutput(ws, j);
      ws.getState().announce(`${j.result.outputName}: done (${j.result.featureCount.toLocaleString()} features).`);
    } else if (j.state === "failed") {
      ws.getState().announce(`Analysis failed: ${j.error?.message ?? "unknown error"}`);
    } else if (j.state === "cancelled") {
      ws.getState().announce("Analysis cancelled.");
    }
    if (j.state === "succeeded" || j.state === "failed" || j.state === "cancelled") {
      ws.setState({ trackedJobs: ws.getState().trackedJobs.filter((x) => x !== j.id) });
    }
  }
  return jobs;
}

/** Add a finished job's output dataset to the map (once). */
export async function addOutput(ws: Workspace, j: JobRecord): Promise<void> {
  const s = ws.getState();
  const api = s.transport.data;
  const id = j.result?.outputs[0];
  if (!api || !id) return;
  const rec = await api.get(s.projectId, id);
  upsertDataset(ws, rec);
  const shown = (nodes: typeof s.doc.layerTree): boolean => nodes.some((n) => (n.kind === "layer" ? n.source.userDatasetId === id : shown(n.children)));
  if (!shown(ws.getState().doc.layerTree)) addUserLayer(ws, rec);
}

export function track(ws: Workspace, jobs: JobRecord[]): void {
  ws.setState({ trackedJobs: [...ws.getState().trackedJobs, ...jobs.map((j) => j.id)], jobs: [...jobs.slice().reverse(), ...ws.getState().jobs] });
}

export function jobLabel(j: JobRecord): string {
  const t = j.spec.tool;
  return t.charAt(0).toUpperCase() + t.slice(1).replace(/([A-Z])/g, " $1").toLowerCase();
}

export function percent(j: JobRecord): number | null {
  const { done, total } = j.progress;
  return total && total > 0 ? Math.min(100, Math.round((done / total) * 100)) : null;
}
