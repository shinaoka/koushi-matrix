/** Renderer-local lifetimes. No room keys, row references or content. */
export interface ScrollerSample {
  id: number;
  mountedMs: number;
  unmountedMs: number | null;
  state: "connected" | "detached" | "collected" | "unavailable";
  width: number;
  height: number;
  maxScrollHeight: number;
  scrollEvents: number;
  lastScrollMs: number | null;
  resizes: number;
  hides: number;
}

type Lifetime = Omit<ScrollerSample, "state">;
const recent: { lifetime: Lifetime; ref: WeakRef<HTMLElement> | null }[] = [];
const limit = 32;
let serial = 0;

export function trackScroller(element: HTMLElement): () => void {
  const lifetime: Lifetime = {
    id: ++serial, mountedMs: Date.now(), unmountedMs: null, width: 0, height: 0,
    maxScrollHeight: 0, scrollEvents: 0, lastScrollMs: null, resizes: 0, hides: 0
  };
  if (recent.length === limit) recent.shift();
  recent.push({ lifetime, ref: typeof WeakRef === "function" ? new WeakRef(element) : null });

  function measure() {
    const width = element.clientWidth;
    const height = element.clientHeight;
    if ((lifetime.width || lifetime.height) && (width !== lifetime.width || height !== lifetime.height)) {
      lifetime.resizes++;
    }
    lifetime.width = width;
    lifetime.height = height;
    lifetime.maxScrollHeight = Math.max(lifetime.maxScrollHeight, element.scrollHeight);
  }
  function scroll() {
    lifetime.scrollEvents++;
    lifetime.lastScrollMs = Date.now();
    measure();
  }
  function visibility() {
    if (document.hidden) lifetime.hides++;
  }

  const observer = typeof ResizeObserver === "function" ? new ResizeObserver(measure) : null;
  observer?.observe(element);
  element.addEventListener("scroll", scroll, { passive: true });
  document.addEventListener("visibilitychange", visibility);
  return () => {
    observer?.disconnect();
    element.removeEventListener("scroll", scroll);
    document.removeEventListener("visibilitychange", visibility);
    lifetime.unmountedMs = Date.now();
  };
}

// Only dereference on explicit export. Detached nodes may simply be awaiting GC.
// A collected JS wrapper says nothing about the lifetime of an IOSurface.
export function sampleScrollers(): ScrollerSample[] {
  return recent.map(({ lifetime, ref }) => {
    const node = ref?.deref();
    return {
      ...lifetime,
      state: !ref ? "unavailable" : !node ? "collected" : node.isConnected ? "connected" : "detached"
    };
  });
}
