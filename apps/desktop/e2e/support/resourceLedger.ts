import type { Page } from "@playwright/test";

/** Browser-level resource ownership ledger installed before page scripts run. */
export interface ResourceSnapshot {
  resizeObservers: number;
  intersectionObservers: number;
  mutationObservers: number;
  eventListeners: number;
  detachedNodeListeners: number;
  /** Observed targets that are Nodes no longer in the document (#2545). */
  detachedObserverTargets: number;
  animationFrames: number;
  objectUrls: number;
  /** Bytes of the Blobs behind the live object URLs (#2545). */
  objectUrlBytes: number;
  objectUrlDoubleRevokes: number;
  objectUrlCreates: number;
  objectUrlRevokes: number;
  playingMedia: number;
  tauriEventListeners: number;
  domElements: number;
}

export interface ResourceLedger {
  snapshot(): ResourceSnapshot;
  resetCounters(): void;
  pauseAnimationFrames(): void;
  resumeAnimationFrames(): void;
  flushAnimationFrames(): void;
  /**
   * Start recording, for every animation-frame registration from now on, the
   * app module that scheduled it and the DOM context it was scheduled for
   * (#2545). Call it before the elements later passed to `watchRemoval` mount,
   * so no callback they schedule can be queued untraced.
   */
  traceFrameOwners(): void;
  /**
   * Watch the removal of `elements` (#2545). When a removed subtree contains a
   * watched element, the callbacks pending at that instant are captured
   * without running any of them. Requires `traceFrameOwners()` first.
   */
  watchRemoval(elements: readonly Element[]): void;
  /** Callbacks pending when a watched element was removed and never cancelled. */
  removalFrames(): RemovalFrame[];
  /** How many watched elements have not been seen leaving the document. */
  unobservedRemovals(): number;
}

/** One animation-frame callback captured at the removal of a watched element. */
export interface RemovalFrame {
  /** The ledger's id of the registration (the value `requestAnimationFrame` returned). */
  id: number;
  /** `/src/...` module of the innermost app frame that scheduled it, if any. */
  owner: string | null;
  /** Whether it was registered after `traceFrameOwners()` (owner and context known). */
  traced: boolean;
  /**
   * The DOM context the callback was scheduled for: the target of the event
   * being dispatched, the targets of the observer callback being run, or the
   * context inherited from the animation frame that scheduled it.
   * `removed-row` means a context node lies inside a watched element that has
   * left the document; `other` means a context exists but none of it was
   * removed; `none` means it was scheduled outside any such context.
   */
  context: "removed-row" | "other" | "none";
  /** Whether it is still queued or has run since (it was never cancelled). */
  state: "pending" | "ran";
}

declare global {
  interface Window {
    __resourceLedger: ResourceLedger;
  }
}

/**
 * Instruments observers, DOM/Tauri listeners, animation frames, object URLs and
 * media play/pause before any application module runs. Counts are synthetic
 * workload facts only; no URL, selector or payload is exposed.
 */
export async function installResourceLedger(page: Page): Promise<void> {
  await page.addInitScript(() => {
    type AnyRecord = Record<string, unknown>;
    const w = window as unknown as AnyRecord & {
      __resourceLedger?: ResourceLedger;
      ResizeObserver?: new (callback: unknown) => unknown;
      IntersectionObserver?: new (callback: unknown) => unknown;
      MutationObserver?: new (callback: unknown) => unknown;
    };
    if (w.__resourceLedger) return;

    // #2545: the DOM context of the code running now, for frame attribution.
    let frameContext: Node[] | null = null;
    function withFrameContext<T>(context: Node[], run: () => T): T {
      const previous = frameContext;
      frameContext = context;
      try {
        return run();
      } finally {
        frameContext = previous;
      }
    }

    const observerSets = {
      resize: new Set<object>(),
      intersection: new Set<object>(),
      mutation: new Set<object>()
    };

    function instrumentObserver(
      name: "ResizeObserver" | "IntersectionObserver" | "MutationObserver",
      bucket: keyof typeof observerSets
    ): void {
      const Native = w[name] as (new (callback: unknown) => {
        observe(target: unknown, options?: unknown): void;
        unobserve?(target: unknown): void;
        disconnect(): void;
      }) | undefined;
      if (typeof Native !== "function") return;
      class TrackedObserver extends Native {
        private readonly __ledgerTargets = new Set<unknown>();
        constructor(callback: unknown) {
          super(
            typeof callback === "function"
              ? function (this: unknown, entries: { target?: unknown }[], ...rest: unknown[]) {
                  // #2545: frames scheduled from this callback belong to its targets.
                  return withFrameContext(
                    Array.from(entries ?? []).flatMap((entry) =>
                      entry?.target instanceof Node ? [entry.target] : []
                    ),
                    () => (callback as (...args: unknown[]) => unknown).call(this, entries, ...rest)
                  );
                }
              : callback
          );
        }
        observe(target: unknown, options?: unknown): void {
          this.__ledgerTargets.add(target);
          observerSets[bucket].add(this);
          super.observe(target, options);
        }
        unobserve(target: unknown): void {
          this.__ledgerTargets.delete(target);
          if (this.__ledgerTargets.size === 0) observerSets[bucket].delete(this);
          if (typeof super.unobserve === "function") super.unobserve(target);
        }
        disconnect(): void {
          this.__ledgerTargets.clear();
          observerSets[bucket].delete(this);
          super.disconnect();
        }
      }
      w[name] = TrackedObserver;
    }
    instrumentObserver("ResizeObserver", "resize");
    instrumentObserver("IntersectionObserver", "intersection");
    instrumentObserver("MutationObserver", "mutation");

    type ListenerRecord = { target: EventTarget; type: string; capture: boolean };
    type ListenerEntry = {
      record: ListenerRecord;
      wrapper: EventListenerOrEventListenerObject;
      capture: boolean;
    };
    const listenerRecords = new Set<ListenerRecord>();
    const listenerIndex = new WeakMap<
      EventTarget,
      Map<string, Map<EventListenerOrEventListenerObject, ListenerEntry>>
    >();
    const originalAddEventListener = EventTarget.prototype.addEventListener;
    const originalRemoveEventListener = EventTarget.prototype.removeEventListener;
    const captureOf = (options?: boolean | AddEventListenerOptions): boolean =>
      typeof options === "boolean" ? options : Boolean(options?.capture);
    const keyOf = (type: string, capture: boolean): string =>
      `${type}\u0000${capture ? "capture" : "bubble"}`;

    function removeStored(
      target: EventTarget,
      type: string,
      listener: EventListenerOrEventListenerObject,
      capture: boolean
    ): void {
      const byType = listenerIndex.get(target);
      const entries = byType?.get(keyOf(type, capture));
      const entry = entries?.get(listener);
      if (!entries || !entry) return;
      entries.delete(listener);
      if (entries.size === 0) byType!.delete(keyOf(type, capture));
      listenerRecords.delete(entry.record);
      originalRemoveEventListener.call(target, type, entry.wrapper, capture);
    }

    EventTarget.prototype.addEventListener = function (
      this: EventTarget,
      type: string,
      listener: EventListenerOrEventListenerObject | null,
      options?: boolean | AddEventListenerOptions
    ): void {
      if (listener === null) {
        originalAddEventListener.call(this, type, listener, options);
        return;
      }
      if (
        typeof listener === "function" &&
        /^bound dispatch(?:Event|DiscreteEvent|ContinuousEvent)$/.test(listener.name)
      ) {
        // React's root delegation and non-delegated element listeners are
        // framework-owned for the lifetime of the root, not component resources.
        originalAddEventListener.call(this, type, listener, options);
        return;
      }
      const capture = captureOf(options);
      let byType = listenerIndex.get(this);
      if (!byType) {
        byType = new Map();
        listenerIndex.set(this, byType);
      }
      const key = keyOf(type, capture);
      let entries = byType.get(key);
      if (!entries) {
        entries = new Map();
        byType.set(key, entries);
      }
      if (entries.has(listener)) return;
      const record: ListenerRecord = { target: this, type, capture };
      const once = typeof options === "object" && options !== null && Boolean(options.once);
      const wrapper: EventListenerOrEventListenerObject = once
        ? function (this: EventTarget, event: Event): void {
            removeStored(record.target, record.type, listener, record.capture);
            if (typeof listener === "function") {
              listener.call(this, event);
            } else {
              listener.handleEvent(event);
            }
          }
        : listener;
      entries.set(listener, { record, wrapper, capture });
      listenerRecords.add(record);
      originalAddEventListener.call(this, type, wrapper, options);
    };

    EventTarget.prototype.removeEventListener = function (
      this: EventTarget,
      type: string,
      listener: EventListenerOrEventListenerObject | null,
      options?: boolean | EventListenerOptions
    ): void {
      if (listener === null) {
        originalRemoveEventListener.call(this, type, listener, options);
        return;
      }
      if (
        typeof listener === "function" &&
        /^bound dispatch(?:Event|DiscreteEvent|ContinuousEvent)$/.test(listener.name)
      ) {
        originalRemoveEventListener.call(this, type, listener, options);
        return;
      }
      const capture = captureOf(options);
      const byType = listenerIndex.get(this);
      const entries = byType?.get(keyOf(type, capture));
      const entry = entries?.get(listener);
      if (entry) {
        removeStored(this, type, listener, capture);
        return;
      }
      originalRemoveEventListener.call(this, type, listener, options);
    };

    const nativeRaf = (
      w.requestAnimationFrame as
        | ((callback: FrameRequestCallback) => number)
        | undefined
    )?.bind(window);
    const nativeCancelRaf = (
      w.cancelAnimationFrame as ((id: number) => void) | undefined
    )?.bind(window);
    const rafCallbacks = new Map<number, FrameRequestCallback>();
    // #2545: who scheduled each queued callback, and what was queued when a
    // watched element left the document.
    let traceRafOwners = false;
    /** Registrations with an id below this were queued before tracing began. */
    let firstTracedRafId = Number.POSITIVE_INFINITY;
    const rafOwners = new Map<number, string | null>();
    const rafContexts = new Map<number, Node[]>();
    type Captured = {
      owner: string | null;
      traced: boolean;
      context: Node[];
      state: "pending" | "ran";
    };
    const removalCaptured = new Map<number, Captured>();
    const watchedElements = new Set<Element>();
    const removedWatched = new Set<Element>();
    function currentFrameContext(): Node[] {
      if (frameContext) return frameContext;
      // During a DOM event dispatch (including React's root delegation) the
      // frame belongs to the event's target.
      const event = (window as unknown as { event?: Event }).event;
      return event && event.target instanceof Node ? [event.target] : [];
    }
    function rafOwner(): string | null {
      const limit = Error.stackTraceLimit;
      Error.stackTraceLimit = 64;
      const stack = new Error().stack ?? "";
      Error.stackTraceLimit = limit;
      const match = /\/(src\/[^?:)\s]+)/.exec(stack);
      return match ? match[1]! : null;
    }
    function captureRemoval(node: Node): void {
      if (watchedElements.size === 0) return;
      let hit = false;
      for (const element of watchedElements) {
        if (node === element || node.contains(element)) {
          watchedElements.delete(element);
          removedWatched.add(element);
          hit = true;
        }
      }
      if (!hit) return;
      for (const id of rafCallbacks.keys()) {
        if (!removalCaptured.has(id)) {
          removalCaptured.set(id, {
            owner: rafOwners.get(id) ?? null,
            traced: id >= firstTracedRafId,
            context: rafContexts.get(id) ?? [],
            state: "pending"
          });
        }
      }
    }
    const nativeRemoveChild = Node.prototype.removeChild;
    Node.prototype.removeChild = function <T extends Node>(this: Node, child: T): T {
      captureRemoval(child);
      return nativeRemoveChild.call(this, child) as T;
    };
    const nativeElementRemove = Element.prototype.remove;
    Element.prototype.remove = function (this: Element): void {
      captureRemoval(this);
      nativeElementRemove.call(this);
    };
    let nextRafId = 1;
    let rafScheduled = false;
    let rafNativeId: number | null = null;
    let rafPaused = false;

    function scheduleRafFlush(): void {
      if (rafPaused || rafScheduled || typeof nativeRaf !== "function") return;
      rafScheduled = true;
      rafNativeId = nativeRaf((now) => {
        rafScheduled = false;
        rafNativeId = null;
        runQueuedFrames(now);
      });
    }

    function runQueuedFrames(now: number): void {
      const entries = [...rafCallbacks.entries()];
      for (const [id, callback] of entries) {
        if (!rafCallbacks.delete(id)) continue;
        rafOwners.delete(id);
        const context = rafContexts.get(id) ?? [];
        rafContexts.delete(id);
        const captured = removalCaptured.get(id);
        if (captured) captured.state = "ran";
        try {
          // Frames this callback schedules inherit its context.
          withFrameContext(context, () => callback(now));
        } catch (error) {
          setTimeout(() => {
            throw error;
          }, 0);
        }
      }
      if (!rafPaused && rafCallbacks.size > 0) scheduleRafFlush();
    }

    if (typeof nativeRaf === "function") {
      w.requestAnimationFrame = ((callback: FrameRequestCallback): number => {
        const id = nextRafId++;
        rafCallbacks.set(id, callback);
        if (traceRafOwners) {
          rafOwners.set(id, rafOwner());
          rafContexts.set(id, currentFrameContext());
        }
        scheduleRafFlush();
        return id;
      }) as AnyRecord[string];
      w.cancelAnimationFrame = ((id: number): void => {
        rafCallbacks.delete(id);
        rafOwners.delete(id);
        rafContexts.delete(id);
        removalCaptured.delete(id);
      }) as AnyRecord[string];
    }

    const liveObjectUrls = new Map<string, number>();
    const nativeCreateObjectUrl = URL.createObjectURL.bind(URL);
    const nativeRevokeObjectUrl = URL.revokeObjectURL.bind(URL);
    let objectUrlCreates = 0;
    let objectUrlRevokes = 0;
    let objectUrlDoubleRevokes = 0;
    URL.createObjectURL = (object: Blob | MediaSource): string => {
      const url = nativeCreateObjectUrl(object);
      objectUrlCreates += 1;
      liveObjectUrls.set(url, object instanceof Blob ? object.size : 0);
      return url;
    };
    URL.revokeObjectURL = (url: string): void => {
      objectUrlRevokes += 1;
      if (!liveObjectUrls.delete(url)) objectUrlDoubleRevokes += 1;
      nativeRevokeObjectUrl(url);
    };

    const playingMedia = new Set<HTMLMediaElement>();
    const nativePlay = HTMLMediaElement.prototype.play;
    const nativePause = HTMLMediaElement.prototype.pause;
    HTMLMediaElement.prototype.play = function (this: HTMLMediaElement): Promise<void> {
      playingMedia.add(this);
      try {
        const native = nativePlay.call(this);
        void native?.catch(() => undefined);
      } catch {
        // Synthetic fixtures may not decode every stub source.
      }
      return Promise.resolve();
    };
    HTMLMediaElement.prototype.pause = function (this: HTMLMediaElement): void {
      playingMedia.delete(this);
      try {
        nativePause.call(this);
      } catch {
        // Synthetic media has no decoder state to pause.
      }
    };

    let tauriEventListeners = 0;
    let tauriInternals: unknown;
    const currentTauriInternals = Object.getOwnPropertyDescriptor(window, "__TAURI_INTERNALS__");
    if (
      !currentTauriInternals &&
      window.location.pathname.endsWith("/appHarness.html")
    ) {
      Object.defineProperty(window, "__TAURI_INTERNALS__", {
        configurable: true,
        get() {
          return tauriInternals;
        },
        set(value: unknown) {
          if (value === tauriInternals || !value || typeof value !== "object") {
            tauriInternals = value;
            return;
          }
          tauriInternals = new Proxy(value, {
            set(target, prop, next) {
              if (prop === "invoke" && typeof next === "function") {
                const invokeFn = next as (
                  this: unknown,
                  command: string,
                  args?: unknown,
                  options?: unknown
                ) => unknown;
                target.invoke = function (
                  this: unknown,
                  command: string,
                  args?: unknown,
                  options?: unknown
                ) {
                  if (command === "plugin:event|listen") tauriEventListeners += 1;
                  else if (command === "plugin:event|unlisten") {
                    tauriEventListeners = Math.max(0, tauriEventListeners - 1);
                  }
                  return invokeFn.call(this, command, args, options);
                };
                return true;
              }
              target[prop] = next;
              return true;
            }
          });
        }
      });
    }

    const api: ResourceLedger = {
      snapshot() {
        let detachedNodeListeners = 0;
        for (const record of listenerRecords) {
          if (record.target instanceof Node && !record.target.isConnected) {
            detachedNodeListeners += 1;
          }
        }
        let detachedObserverTargets = 0;
        for (const bucket of Object.values(observerSets)) {
          for (const observer of bucket) {
            const targets = (observer as { __ledgerTargets?: Set<unknown> }).__ledgerTargets;
            for (const target of targets ?? []) {
              if (target instanceof Node && !target.isConnected) {
                detachedObserverTargets += 1;
              }
            }
          }
        }
        return {
          resizeObservers: observerSets.resize.size,
          intersectionObservers: observerSets.intersection.size,
          mutationObservers: observerSets.mutation.size,
          eventListeners: listenerRecords.size,
          detachedNodeListeners,
          detachedObserverTargets,
          animationFrames: rafCallbacks.size,
          objectUrls: liveObjectUrls.size,
          objectUrlBytes: [...liveObjectUrls.values()].reduce((sum, bytes) => sum + bytes, 0),
          objectUrlDoubleRevokes,
          objectUrlCreates,
          objectUrlRevokes,
          playingMedia: playingMedia.size,
          tauriEventListeners,
          domElements: document.querySelectorAll("*").length
        };
      },
      resetCounters() {
        objectUrlCreates = 0;
        objectUrlRevokes = 0;
        objectUrlDoubleRevokes = 0;
      },
      pauseAnimationFrames() {
        rafPaused = true;
        if (rafScheduled && rafNativeId !== null && nativeCancelRaf) {
          nativeCancelRaf(rafNativeId);
          rafScheduled = false;
          rafNativeId = null;
        }
      },
      resumeAnimationFrames() {
        rafPaused = false;
        scheduleRafFlush();
      },
      flushAnimationFrames() {
        runQueuedFrames(performance.now());
      },
      traceFrameOwners() {
        if (traceRafOwners) return;
        traceRafOwners = true;
        firstTracedRafId = nextRafId;
      },
      watchRemoval(elements) {
        if (!traceRafOwners) {
          throw new Error("traceFrameOwners() must run before the watched elements mount");
        }
        removalCaptured.clear();
        watchedElements.clear();
        removedWatched.clear();
        for (const element of elements) watchedElements.add(element);
      },
      removalFrames() {
        return [...removalCaptured.entries()].map(([id, frame]) => {
          let context: RemovalFrame["context"] = frame.context.length === 0 ? "none" : "other";
          for (const node of frame.context) {
            for (const element of removedWatched) {
              if (element.contains(node)) context = "removed-row";
            }
          }
          return { id, owner: frame.owner, traced: frame.traced, context, state: frame.state };
        });
      },
      unobservedRemovals() {
        return watchedElements.size;
      }
    };
    w.__resourceLedger = api;
  });
}

export async function resourceSnapshot(page: Page): Promise<ResourceSnapshot> {
  return page.evaluate(() => window.__resourceLedger.snapshot());
}
