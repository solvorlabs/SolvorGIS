import { invoke } from "@tauri-apps/api/core";
import { type ProofScenario, type Transport, Workspace } from "@solvor/workspace-ui";
import "@solvor/workspace-ui/styles.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

interface LaunchInfo {
  launch: { proof: ProofScenario | null; offline: boolean };
  startedUnixMs: number;
  platform: string;
}

/** Local transport: typed Tauri commands plus the solvor:// protocol. */
function localTransport(info: LaunchInfo): Transport {
  // Windows/Android expose custom protocols as http://<scheme>.localhost.
  const base = info.platform === "windows" || info.platform === "android" ? "http://solvor.localhost" : "solvor://localhost";
  return {
    kind: "local",
    offline: info.launch.offline,
    resourceUrl: (path) => `${base}/${path}`,
    sampleMemory: () => invoke("sample_memory"),
    hostStats: () => invoke("rust_stats"),
    report: (report) => invoke("proof_report", { report }),
  };
}

const info = await invoke<LaunchInfo>("launch_config");
const transport = localTransport(info);
const proof = info.launch.proof ? { scenario: info.launch.proof, processStartUnixMs: info.startedUnixMs } : null;

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("missing #root element");
createRoot(rootEl).render(
  <StrictMode>
    <Workspace transport={transport} proof={proof} />
  </StrictMode>,
);
