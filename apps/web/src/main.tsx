import { type Transport, Workspace } from "@solvor/workspace-ui";
import "@solvor/workspace-ui/styles.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

/** Hosted transport (Phase 0 placeholder): resources come from the API origin. */
const apiBase = import.meta.env.VITE_SOLVOR_API_BASE as string;
const transport: Transport = {
  kind: "hosted",
  offline: false,
  resourceUrl: (path) => `${apiBase}/v1/resources/${path}`,
  sampleMemory: async () => null,
  hostStats: async () => null,
  report: async () => undefined,
};

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("missing #root element");
createRoot(rootEl).render(
  <StrictMode>
    <Workspace transport={transport} />
  </StrictMode>,
);
