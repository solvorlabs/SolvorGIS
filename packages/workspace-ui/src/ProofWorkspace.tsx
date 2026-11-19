import { useEffect, useRef, useState } from "react";
import "maplibre-gl/dist/maplibre-gl.css";
import { proofDiagnostics, runProof } from "./proof/runner";
import type { ProofScenario, Transport } from "./transport";

/** Phase 0 shell proof surface: runs the scripted scenario and reports to the host. */
export function ProofWorkspace({ transport, proof }: { transport: Transport; proof: { scenario: ProofScenario; processStartUnixMs: number } }) {
  const root = useRef<HTMLDivElement>(null);
  const [status, setStatus] = useState("Running shell proof…");
  const started = useRef(false);
  useEffect(() => {
    if (!root.current || started.current) return;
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
    <main className="proof-workspace" aria-label="Shell proof">
      <div ref={root} className="proof-root" />
      <div className="proof-status" role="status" aria-live="polite">
        {status} · {transport.offline ? "Offline" : "Online"}
      </div>
    </main>
  );
}
