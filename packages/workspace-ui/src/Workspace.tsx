import { useEffect, useRef, useState } from "react";
import "maplibre-gl/dist/maplibre-gl.css";
import { proofDiagnostics, runProof } from "./proof/runner";
import type { ProofScenario, Transport } from "./transport";

export interface WorkspaceProps {
  transport: Transport;
  /** When set, the scripted Phase 0 proof runs and its report is handed to the host. */
  proof?: { scenario: ProofScenario; processStartUnixMs: number } | null;
}

/**
 * Phase 0 workspace shell: a full-window map surface. The navigation model
 * (Browse Data, Layers, Inspect, Analyze, Share) arrives in Phase 1.
 */
export function Workspace({ transport, proof }: WorkspaceProps) {
  const root = useRef<HTMLDivElement>(null);
  const [status, setStatus] = useState(proof ? "Running shell proof…" : "Ready");
  const started = useRef(false);

  useEffect(() => {
    if (!proof || !root.current || started.current) return;
    started.current = true;
    runProof(transport, proof.scenario, root.current, proof.processStartUnixMs)
      .then(async (report) => {
        setStatus(report.passed ? "Proof passed" : "Proof failed");
        await transport.report(report);
      })
      .catch(async (e: unknown) => {
        setStatus(`Proof error: ${String(e)}`);
        await transport.report({ fatal: String(e), passed: false, ...proofDiagnostics() });
      });
  }, [proof, transport]);

  return (
    <main className="solvor-workspace" aria-label="Map workspace">
      <div ref={root} className="solvor-map-root" />
      <div className="solvor-status" role="status" aria-live="polite">
        {status} · {transport.offline ? "Offline" : "Online"}
      </div>
    </main>
  );
}
