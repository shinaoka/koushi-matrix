// Sample only intersecting body ends after the scroll has stopped. The sentinel
// avoids treating the clipped beginning of a tall reply as the end of its body.
const SETTLE_MS = 500;
const SAMPLE_MS = 100;
const selector = "[data-thread-reply-end]";

export function observeSettledReplyEnds(root: HTMLElement, report: (ids: string[]) => boolean) {
  const inactive = { dispose() {}, refresh() {} };
  if (typeof IntersectionObserver === "undefined") return inactive;
  const visible = new Map<HTMLElement, { since?: number; reported: boolean }>();
  let disposed = false;
  let timer: number | undefined;
  const foreground = () => document.visibilityState === "visible" && document.hasFocus();

  function schedule() {
    if (!disposed && timer === undefined && visible.size && foreground()) {
      timer = window.setTimeout(sample, SAMPLE_MS);
    }
  }
  function reset() {
    window.clearTimeout(timer);
    timer = undefined;
    for (const state of visible.values()) {
      state.since = undefined;
      state.reported = false;
    }
    schedule();
  }
  function update(entries: IntersectionObserverEntry[]) {
    if (disposed) return;
    for (const entry of entries) {
      const node = entry.target as HTMLElement;
      if (entry.isIntersecting && entry.intersectionRatio === 1 && root.contains(node)) {
        if (!visible.has(node)) visible.set(node, { reported: false });
      } else {
        visible.delete(node);
      }
    }
    schedule();
  }
  const observer = new IntersectionObserver(update, { root, threshold: [0, 1] });
  function sample() {
    timer = undefined;
    if (!foreground()) return;
    const pending = observer.takeRecords();
    if (pending.length) update(pending);
    const now = performance.now();
    const ready: HTMLElement[] = [];
    for (const [node, state] of visible) {
      if (!root.contains(node)) {
        visible.delete(node);
        continue;
      }
      if (state.reported) continue;
      const box = node.getBoundingClientRect();
      const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
      if (!hit || !node.closest("article")?.contains(hit)) {
        // A dialog covers the marker. Start the dwell when it is exposed again.
        state.since = undefined;
        continue;
      }
      state.since ??= now;
      if (now - state.since >= SETTLE_MS) ready.push(node);
    }
    if (ready.length && report(ready.map(node => node.dataset.threadReplyEnd!))) {
      for (const node of ready) visible.get(node)!.reported = true;
    }
    if ([...visible.values()].some(state => !state.reported)) schedule();
  }
  function visit(subtree: Node, added: boolean) {
    if (!(subtree instanceof Element)) return;
    const markers = subtree.matches(selector) ? [subtree] : subtree.querySelectorAll(selector);
    for (const node of markers) {
      if (added) observer.observe(node);
      else {
        observer.unobserve(node);
        visible.delete(node as HTMLElement);
      }
    }
  }
  visit(root, true);
  const mounts = new MutationObserver(records => {
    for (const record of records) {
      record.removedNodes.forEach(node => visit(node, false));
      record.addedNodes.forEach(node => visit(node, true));
    }
  });
  mounts.observe(root, { childList: true, subtree: true });
  root.addEventListener("scroll", reset, { passive: true });
  window.addEventListener("blur", reset);
  window.addEventListener("focus", reset);
  document.addEventListener("visibilitychange", reset);
  return {
    refresh() {
      // A new committed window can validate the same still-visible event.
      for (const state of visible.values()) state.reported = false;
      schedule();
    },
    dispose() {
      disposed = true;
      visible.clear();
      window.clearTimeout(timer);
      observer.disconnect();
      mounts.disconnect();
      root.removeEventListener("scroll", reset);
      window.removeEventListener("blur", reset);
      window.removeEventListener("focus", reset);
      document.removeEventListener("visibilitychange", reset);
    }
  };
}
