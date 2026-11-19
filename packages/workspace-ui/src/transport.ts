/**
 * Transport boundary between the shared workspace UI and its host.
 * Desktop uses typed Tauri commands and the `solvor://` protocol; hosted web uses the API.
 * Forced offline is enforced here: a network-capable adapter is never constructed.
 */
export interface Transport {
  readonly kind: "local" | "hosted";
  readonly offline: boolean;
  /** URL of a host resource such as `pack/<id>`, `tiles/<layer>/{z}/{x}/{y}.png` or `bench/<n>`. */
  resourceUrl(path: string): string;
  sampleMemory(): Promise<unknown>;
  hostStats(): Promise<unknown>;
  report(report: unknown): Promise<void>;
}

export interface ProofScenario {
  mode: "online" | "offline";
  view: { center: [number, number]; zoom: number };
  /** `https://...` for direct webview range reads, or `pack:<id>` for verified local bytes. */
  pmtiles: string;
  rasters: Record<string, { source: string; kind: "rgb" | "dem" }>;
  /** Terrain probe location with a known elevation range (metres). */
  terrainProbe: { lngLat: [number, number]; minM: number; maxM: number };
  benchPackId?: string;
  traceSeconds?: number;
}
