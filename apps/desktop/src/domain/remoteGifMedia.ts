import type { CommandReceipt, GifRemoteMediaState } from "./types";

// Provider-independent renderer guard only. Core owns the GIF provider host
// allowlist and the compile-time test/QA loopback override
// (`is_allowed_giphy_media_url`); the renderer just avoids dispatching
// non-http(s) schemes such as data:, file:, or javascript:.
export function isForwardableRemoteGifMediaUrl(rawUrl: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  return parsed.protocol === "http:" || parsed.protocol === "https:";
}

export interface RequestRemoteGifMediaOptions {
  requestedUrls: Map<string, Promise<void>>;
  existingMedia?: GifRemoteMediaState;
  dispatch: (url: string) => Promise<CommandReceipt>;
  runCommand?: <T extends CommandReceipt>(operation: Promise<T>) => Promise<T>;
}

export async function requestRemoteGifMedia(
  url: string,
  options: RequestRemoteGifMediaOptions
): Promise<void> {
  if (!isForwardableRemoteGifMediaUrl(url) || options.requestedUrls.has(url)) {
    return;
  }
  const existing = options.existingMedia;
  if (
    existing &&
    (existing.kind === "ready" || existing.kind === "pending" || existing.kind === "failed")
  ) {
    return;
  }
  const op = options.dispatch(url);
  const request = (options.runCommand ? options.runCommand(op) : op)
    .then(() => undefined)
    .catch(() => undefined);
  options.requestedUrls.set(url, request);
  void request.finally(() => {
    if (options.requestedUrls.get(url) === request) {
      options.requestedUrls.delete(url);
    }
  });
  await request;
}
