interface AssetRead {
  url: string;
  file: string;
  signal: AbortSignal;
  resolve: (data: ArrayBuffer) => void;
  reject: (error: unknown) => void;
}

const MAX_FILES = 16;
const queues = new Map<string, AssetRead[]>();

async function fetchFile({ url, signal }: AssetRead): Promise<ArrayBuffer> {
  const response = await fetch(url, { signal });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.arrayBuffer();
}

function individual(request: AssetRead): void {
  void fetchFile(request).then(request.resolve, request.reject);
}

async function readBatch(endpoint: string, requests: AssetRead[]): Promise<void> {
  if (requests.length < 2) {
    for (const request of requests) individual(request);
    return;
  }
  const files = [...new Set(requests.map((request) => request.file))].sort();
  const url = new URL(endpoint);
  url.searchParams.set("files", files.join("\n"));
  const controller = new AbortController();
  const cancel = () => {
    for (const request of requests) if (request.signal.aborted) request.reject(request.signal.reason);
    if (requests.every((request) => request.signal.aborted)) controller.abort();
  };
  for (const request of requests) request.signal.addEventListener("abort", cancel);
  cancel();
  try {
    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const data = await response.arrayBuffer();
    const view = new DataView(data);
    const ranges = new Map<string, [number, number]>();
    let offset = 0;
    for (const file of files) {
      const size = view.getUint32(offset, true);
      const start = offset + 4;
      offset = start + size;
      ranges.set(file, [start, offset]);
    }
    if (offset !== data.byteLength) throw new Error("Unexpected map asset batch length");
    for (const request of requests) {
      const range = ranges.get(request.file);
      if (range && !request.signal.aborted) request.resolve(data.slice(...range));
    }
  } catch {
    // Older servers and incomplete batches still support each original asset URL.
    for (const request of requests) if (!request.signal.aborted) individual(request);
  } finally {
    for (const request of requests) request.signal.removeEventListener("abort", cancel);
  }
}

export function hostedAssetRoute(url: string): { prefix: string; endpoint: string } | undefined {
  const origin = globalThis.location?.origin;
  if (!origin) return undefined;
  const data = `${origin}/data/`;
  const version = url.startsWith(data) ? /^[^/]+\/[^/]+(?=\/)/.exec(url.slice(data.length))?.[0] : undefined;
  return version ? { prefix: `${data}${version}/`, endpoint: `${origin}/data-assets/${version}` } : undefined;
}

/** Request a map asset, sharing a transfer with other requests for the same catalog version. */
export function loadHostedAsset(endpoint: string, url: string, file: string, signal: AbortSignal): Promise<ArrayBuffer> {
  if (signal.aborted) return Promise.reject(signal.reason);
  return new Promise((resolve, reject) => {
    const request = { url, file, signal, resolve, reject };
    const waiting = queues.get(endpoint);
    if (waiting) {
      if (waiting.length < MAX_FILES) waiting.push(request);
      else individual(request);
      return;
    }
    const batch = [request];
    queues.set(endpoint, batch);
    setTimeout(() => {
      queues.delete(endpoint);
      void readBatch(endpoint, batch.filter((item) => {
        if (!item.signal.aborted) return true;
        item.reject(item.signal.reason);
        return false;
      }));
    }, 6);
  });
}

const spriteProtocol = "sgissprite://catalog/";

export function spriteTemplate(url: string): string {
  return hostedAssetRoute(url) ? `${spriteProtocol}${encodeURIComponent(url)}` : url;
}

export async function spriteRequest(url: string, signal: AbortSignal, json: boolean): Promise<object> {
  const asset = decodeURIComponent(url.slice(spriteProtocol.length));
  const route = hostedAssetRoute(asset);
  if (!url.startsWith(spriteProtocol) || !route) throw new Error("Invalid catalog sprite URL");
  const data = await loadHostedAsset(route.endpoint, asset, decodeURIComponent(asset.slice(route.prefix.length)), signal);
  if (!json) return data;
  const metadata: unknown = JSON.parse(new TextDecoder().decode(data));
  if (!metadata || typeof metadata !== "object") throw new Error("Invalid catalog sprite metadata");
  return metadata;
}
