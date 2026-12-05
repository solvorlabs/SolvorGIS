import { FetchSource, type RangeResponse } from "pmtiles";

const MAX_BATCH_BYTES = 2 * 1024 * 1024;

interface RangeRead {
  offset: number;
  length: number;
  signal?: AbortSignal;
  etag: string;
  resolve: (result: RangeResponse) => void;
  reject: (error: unknown) => void;
}

/** Combine adjacent reads from the same version of a hosted tile archive. */
export class TileRangeSource extends FetchSource {
  private waiting: RangeRead[] = [];

  override getBytes(offset: number, length: number, signal?: AbortSignal, etag?: string): Promise<RangeResponse> {
    if (!etag || length > MAX_BATCH_BYTES || signal?.aborted) return super.getBytes(offset, length, signal, etag);
    return new Promise((resolve, reject) => {
      if (!this.waiting.length) setTimeout(() => this.flush(), 0);
      this.waiting.push({ offset, length, signal, etag, resolve, reject });
    });
  }

  private flush(): void {
    const waiting = this.waiting;
    this.waiting = [];
    waiting.sort((a, b) => a.offset - b.offset);

    let batch: RangeRead[] = [];
    let end = 0;
    for (const request of waiting) {
      if (request.signal?.aborted) {
        request.reject(request.signal.reason);
        continue;
      }
      const first = batch[0];
      const requestedEnd = request.offset + request.length;
      if (first && (request.etag !== first.etag || request.offset > end || requestedEnd - first.offset > MAX_BATCH_BYTES)) {
        void this.readBatch(batch, end);
        batch = [];
      }
      end = batch.length ? Math.max(end, requestedEnd) : requestedEnd;
      batch.push(request);
    }
    if (batch.length) void this.readBatch(batch, end);
  }

  private async readBatch(batch: RangeRead[], end: number): Promise<void> {
    const first = batch[0];
    if (!first) return;
    const controller = new AbortController();
    const cancel = () => {
      for (const request of batch) if (request.signal?.aborted) request.reject(request.signal.reason);
      if (batch.every(request => request.signal?.aborted)) controller.abort();
    };

    for (const request of batch) request.signal?.addEventListener("abort", cancel);
    cancel();
    try {
      const response = await super.getBytes(first.offset, end - first.offset, controller.signal, first.etag);
      for (const request of batch) {
        if (request.signal?.aborted) continue;
        if (batch.length === 1) {
          request.resolve(response);
          continue;
        }
        const offset = request.offset - first.offset;
        if (offset + request.length <= response.data.byteLength) {
          request.resolve({ ...response, data: response.data.slice(offset, offset + request.length) });
        } else {
          // A range-limiting proxy can return fewer bytes than requested.
          void super.getBytes(request.offset, request.length, request.signal, request.etag).then(request.resolve, request.reject);
        }
      }
    } catch (error) {
      for (const request of batch) request.reject(error);
    } finally {
      for (const request of batch) request.signal?.removeEventListener("abort", cancel);
    }
  }
}
