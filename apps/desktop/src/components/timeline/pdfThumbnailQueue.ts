/** Keep one document in flight. Leaving the viewport removes a waiting
 * closure immediately. A running job owns its place until cleanup settles. */
const waiting = new Set<() => void>();
let running = false;

function startNext() {
  if (running) return;
  const next = waiting.values().next().value;
  if (!next) return;
  waiting.delete(next);
  running = true;
  next();
}

export function runPdfThumbnailJob<T>(
  job: () => Promise<T>,
  signal?: AbortSignal
): Promise<T | null> {
  return new Promise((resolve, reject) => {
    const cancel = () => {
      if (waiting.delete(start)) resolve(null);
    };
    const start = () => {
      signal?.removeEventListener("abort", cancel);
      void Promise.resolve()
        .then(() => (signal?.aborted ? null : job()))
        .then(resolve, reject)
        .finally(() => {
          running = false;
          startNext();
        });
    };
    if (signal?.aborted) return resolve(null);
    waiting.add(start);
    signal?.addEventListener("abort", cancel, { once: true });
    startNext();
  });
}
