import type { CommandReceipt, GifRemoteMediaState } from "./types";

// Cheap renderer guard only: the provider host allowlist and final URL
// validation stay authoritative in Core (`is_allowed_giphy_media_url`).
// Production Giphy media is https-only; plain http is forwarded only for
// loopback origins because that is the shape of Core's compile-time test/QA
// loopback override. Non-http(s) schemes are never media URLs.
export function isForwardableRemoteGifMediaUrl(rawUrl: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (parsed.protocol === "https:") {
    return true;
  }
  if (parsed.protocol !== "http:") {
    return false;
  }
  const host = parsed.hostname.toLowerCase();
  if (host === "localhost") {
    return true;
  }
  const unbracketed = host.startsWith("[") && host.endsWith("]") ? host.slice(1, -1) : host;
  if (unbracketed === "::1") {
    return true;
  }
  return /^127(?:\.\d{1,3}){3}$/.test(unbracketed);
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
