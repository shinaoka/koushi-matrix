//! Shared viewport-floating layer for contextual timeline and composer UI.
//!
//! Panes in this shell are overflow-clipped, so a popup anchored inside a row
//! or pane gets cut off at the pane boundary. Anything contextual therefore
//! renders in a body-level layer positioned from measured viewport
//! coordinates: it prefers the caller's side, flips when that side cannot fit,
//! and is clamped inside the boundary so it can never be cut off.
//!
//! This is the generalized form of the emoji picker placement introduced for
//! issue #302; issue #314 reuses it for the read-receipt reader popup.

import {
  type CSSProperties,
  type ReactNode,
  type RefObject,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { ModalPortalContext } from "./ModalDialog";

/** Minimum distance kept between the panel and the boundary edges. */
export const FLOATING_LAYER_VIEWPORT_MARGIN_PX = 16;
/** Distance between the anchor and the panel. */
export const FLOATING_LAYER_ANCHOR_GAP_PX = 6;

export interface FloatingRect {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export interface FloatingPlacementInput {
  /** Trigger rectangle in viewport coordinates, or null when unanchored. */
  anchor: FloatingRect | null;
  /** Container the panel must stay inside, in addition to the viewport. */
  boundary?: FloatingRect | null;
  viewport: { width: number; height: number };
  /** Preferred block-axis side; flipped when that side cannot fit the panel. */
  placement: "above" | "below";
  /** Preferred inline-axis alignment; flipped when it would overflow. */
  align: "start" | "end";
  direction: "ltr" | "rtl";
  /** Preferred panel size; narrowed to the available space when smaller. */
  inlineSize: number;
  blockSize: number;
  /**
   * Space that makes a side comfortable enough to keep the preferred
   * placement. Defaults to the full preferred block size, which is what a
   * small popup wants: flip as soon as it would not fit whole.
   */
  comfortableBlockSize?: number;
  /**
   * Whether the space left beside the anchor narrows the panel (the default).
   * A small popup wants that: it flips and shrinks instead of covering its
   * trigger. A panel that scrolls its own content passes `false`, so only the
   * bounds narrow it and the final clamp shifts it into them (#1839).
   */
  shrinkToAnchor?: boolean;
  margin?: number;
  gap?: number;
  safeTop?: number;
}

export interface FloatingPlacementResult {
  placement: "above" | "below";
  align: "start" | "end";
  /** Physical viewport coordinates: the panel is positioned `fixed`. */
  left: number;
  top: number;
  inlineSize: number;
  blockSize: number;
  /**
   * Room the chosen side leaves between the bounds and the anchor, before the
   * panel's own size caps it. A panel that caps itself to this value and
   * scrolls its content must use it rather than `blockSize`: `blockSize` is
   * `min(measured, room)`, so feeding it back as `max-block-size` would make the
   * panel measure its own cap and never grow back (#2248 review).
   */
  availableBlockSize: number;
  /**
   * Rectangle the panel was clamped into. A panel the user resized keeps its
   * own rectangle inside these bounds instead of the anchor-derived one.
   */
  bounds: FloatingRect;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

function isUsableRect(rect: FloatingRect): boolean {
  return rect.right > rect.left && rect.bottom > rect.top;
}

/**
 * Resolve the panel rectangle for a viewport-fixed floating layer.
 *
 * The panel prefers the caller's placement/alignment, flips to the opposite
 * side when the preferred one cannot fit, and is finally clamped inside the
 * boundary so an overflow-clipped pane or a small window can never cut it off.
 * A panel that keeps its own size is only clamped, never narrowed to the room
 * beside its anchor: it scrolls its content instead.
 */
export function resolveFloatingPlacement(
  input: FloatingPlacementInput,
): FloatingPlacementResult {
  const margin = input.margin ?? FLOATING_LAYER_VIEWPORT_MARGIN_PX;
  const gap = input.gap ?? FLOATING_LAYER_ANCHOR_GAP_PX;
  const comfortable = input.comfortableBlockSize ?? input.blockSize;
  const viewportBounds: FloatingRect = {
    left: margin,
    top: Math.min(Math.max(margin, input.viewport.height - margin), margin + (input.safeTop ?? 0)),
    right: Math.max(margin, input.viewport.width - margin),
    bottom: Math.max(margin, input.viewport.height - margin),
  };
  const requested = input.boundary;
  const intersected: FloatingRect | null =
    requested && isUsableRect(requested)
      ? {
          left: Math.max(viewportBounds.left, requested.left),
          top: Math.max(viewportBounds.top, requested.top),
          right: Math.min(viewportBounds.right, requested.right),
          bottom: Math.min(viewportBounds.bottom, requested.bottom),
        }
      : null;
  // A missing, collapsed, or fully off-screen boundary cannot host the panel;
  // the viewport is then the only meaningful constraint.
  const bounds =
    intersected && isUsableRect(intersected) ? intersected : viewportBounds;

  const inlineSize = Math.min(input.inlineSize, bounds.right - bounds.left);
  const anchor: FloatingRect = input.anchor ?? {
    left: bounds.left,
    right: bounds.left,
    top: bounds.top,
    bottom: bounds.top,
  };

  const availableAbove = Math.max(0, anchor.top - bounds.top - gap);
  const availableBelow = Math.max(0, bounds.bottom - anchor.bottom - gap);
  const preferredAvailable =
    input.placement === "above" ? availableAbove : availableBelow;
  const oppositeAvailable =
    input.placement === "above" ? availableBelow : availableAbove;
  const opposite = input.placement === "above" ? "below" : "above";
  const keepsItsSize = input.shrinkToAnchor === false;
  // A panel that keeps its own size flips on the box it actually draws. Judging
  // it by `comfortableBlockSize` instead would flip into a side that cannot hold
  // that box and then clamp it back over the trigger (#1839 review).
  const targetBlock = Math.min(input.blockSize, bounds.bottom - bounds.top);
  let placement = input.placement;
  if (keepsItsSize) {
    const preferredFits = preferredAvailable >= targetBlock;
    const oppositeFits = oppositeAvailable >= targetBlock;
    if (!preferredFits && oppositeFits) {
      placement = opposite;
    } else if (!preferredFits) {
      placement = availableAbove >= availableBelow ? "above" : "below";
    }
  } else if (preferredAvailable < comfortable) {
    if (oppositeAvailable >= comfortable) {
      placement = opposite;
    } else {
      placement = availableAbove >= availableBelow ? "above" : "below";
    }
  }
  const availableBlock = placement === "above" ? availableAbove : availableBelow;
  const blockSize = Math.min(
    input.blockSize,
    keepsItsSize ? Number.POSITIVE_INFINITY : availableBlock,
    bounds.bottom - bounds.top,
  );
  const top =
    placement === "above" ? anchor.top - gap - blockSize : anchor.bottom + gap;

  // `start`/`end` are logical: in RTL the inline-start edge is the right one.
  const startLeft =
    input.direction === "rtl" ? anchor.right - inlineSize : anchor.left;
  const endLeft =
    input.direction === "rtl" ? anchor.left : anchor.right - inlineSize;
  let align = input.align;
  let left = align === "start" ? startLeft : endLeft;
  if (left < bounds.left || left + inlineSize > bounds.right) {
    const flipped = align === "start" ? endLeft : startLeft;
    if (flipped >= bounds.left && flipped + inlineSize <= bounds.right) {
      align = align === "start" ? "end" : "start";
      left = flipped;
    }
  }

  return {
    align,
    availableBlockSize: availableBlock,
    blockSize,
    bounds,
    inlineSize,
    left: clamp(left, bounds.left, Math.max(bounds.left, bounds.right - inlineSize)),
    placement,
    top: clamp(top, bounds.top, Math.max(bounds.top, bounds.bottom - blockSize)),
  };
}

function placementsEqual(
  current: FloatingPlacementResult | null,
  next: FloatingPlacementResult,
): boolean {
  return (
    current != null &&
    current.align === next.align &&
    // The cap a scrolling panel derives from the room must be refreshed even
    // when the drawn box keeps its size (#2248 review).
    current.availableBlockSize === next.availableBlockSize &&
    current.blockSize === next.blockSize &&
    current.bounds.bottom === next.bounds.bottom &&
    current.bounds.left === next.bounds.left &&
    current.bounds.right === next.bounds.right &&
    current.bounds.top === next.bounds.top &&
    current.inlineSize === next.inlineSize &&
    current.left === next.left &&
    current.placement === next.placement &&
    current.top === next.top
  );
}

function viewportRectOf(element: Element | null): FloatingRect | null {
  if (!element) {
    return null;
  }
  const { top, right, bottom, left } = element.getBoundingClientRect();
  return { bottom, left, right, top };
}

export interface FloatingPlacementOptions {
  /**
   * Whether the panel is open (default true). A closed panel performs no
   * measurement and registers no listeners, so a hook owned by every timeline
   * row costs nothing per render or per page scroll (#1892). Closing also
   * forgets the placement, so the next open is hidden until it is measured.
   */
  enabled?: boolean;
  anchorRef?: RefObject<Element | null>;
  /**
   * Optional explicit viewport anchor rectangle (for example, pointer
   * coordinates where a quick-reaction bar was triggered). When provided, it
   * overrides `anchorRef`'s bounding rectangle while keeping `anchorRef` for
   * boundary resolution.
   */
  anchorRect?: FloatingRect | null;
  /**
   * `contentRef` measures the panel element, or null (the default). Sizing from
   * the panel's own layout is what a content-sized menu needs: its rows decide
   * its height, so the height cannot be a caller constant. The measurement
   * happens before the panel is sized, because `floatingPlacementStyle(null)`
   * only hides the panel — the first pass still has its natural rectangle.
   */
  contentRef?: RefObject<HTMLElement | null>;
  /**
   * Resolves an extra container the panel must stay inside. Layout knowledge
   * stays with the caller; the panel re-resolves it on every measurement so a
   * resize or scroll cannot leave a stale boundary behind.
   */
  resolveBoundaryElement?: (anchor: Element) => Element | null;
  placement: "above" | "below";
  align: "start" | "end";
  /**
   * Panel size; omit both when `contentRef` measures the panel. A panel without
   * a measurable rectangle falls back to them, so an unlaid-out or empty panel
   * is still placed instead of staying hidden forever.
   */
  inlineSize?: number;
  blockSize?: number;
  comfortableBlockSize?: number;
  shrinkToAnchor?: boolean;
}

/**
 * Measure and keep a floating panel's viewport rectangle current.
 *
 * Remeasured on resize, on capture-phase scroll, and after every commit: an
 * ancestor re-render can move the anchor without firing either event (a pane
 * resize drag, a pane opening). Identical geometry keeps the previous state
 * object, so this cannot loop. All of it only while `enabled`.
 */
export function useFloatingPlacement(
  options: FloatingPlacementOptions,
): FloatingPlacementResult | null {
  const {
    enabled = true,
    anchorRef,
    anchorRect,
    contentRef,
    resolveBoundaryElement,
    placement,
    align,
    inlineSize,
    blockSize,
    comfortableBlockSize,
    shrinkToAnchor,
  } = options;
  const [resolved, setResolved] = useState<FloatingPlacementResult | null>(null);

  const anchorRectTop = anchorRect?.top ?? null;
  const anchorRectRight = anchorRect?.right ?? null;
  const anchorRectBottom = anchorRect?.bottom ?? null;
  const anchorRectLeft = anchorRect?.left ?? null;

  const measure = useCallback(() => {
    const anchorElement = anchorRef?.current ?? null;
    const explicitAnchor: FloatingRect | null =
      anchorRectTop !== null &&
      anchorRectRight !== null &&
      anchorRectBottom !== null &&
      anchorRectLeft !== null
        ? {
            top: anchorRectTop,
            right: anchorRectRight,
            bottom: anchorRectBottom,
            left: anchorRectLeft,
          }
        : null;
    const boundaryElement =
      anchorElement && resolveBoundaryElement
        ? resolveBoundaryElement(anchorElement)
        : null;
    // A content-measured panel reports its own rectangle. An unmounted panel has
    // nothing to place, which is also the closed-menu path: it must not touch the
    // document on every render of a closed section header. An empty rectangle is
    // a different case — a panel that laid out at zero size still gets placed.
    const contentElement = contentRef?.current ?? null;
    const content = viewportRectOf(contentElement);
    const contentSize = content && isUsableRect(content) ? content : null;
    if (contentRef && !contentElement) {
      setResolved(null);
      return;
    }
    const next = resolveFloatingPlacement({
      safeTop: nativeTitlebarSafeTop(),
      align,
      anchor: explicitAnchor ?? viewportRectOf(anchorElement),
      blockSize: contentSize ? contentSize.bottom - contentSize.top : blockSize ?? 0,
      boundary: viewportRectOf(boundaryElement),
      comfortableBlockSize,
      // Root `dir` is Rust-owned locale profile output; the panel only reads it.
      direction: document.documentElement.dir === "rtl" ? "rtl" : "ltr",
      inlineSize: contentSize ? contentSize.right - contentSize.left : inlineSize ?? 0,
      placement,
      shrinkToAnchor,
      viewport: { height: window.innerHeight, width: window.innerWidth },
    });
    setResolved((current) => (placementsEqual(current, next) ? current : next));
  }, [
    align,
    anchorRectBottom,
    anchorRectLeft,
    anchorRectRight,
    anchorRectTop,
    anchorRef,
    blockSize,
    comfortableBlockSize,
    contentRef,
    inlineSize,
    placement,
    resolveBoundaryElement,
    shrinkToAnchor,
  ]);

  // Declared before the per-commit measurement, so an opening panel re-reads
  // the titlebar inset that nothing kept current while every panel was closed.
  useLayoutEffect(() => {
    if (enabled) {
      invalidateNativeTitlebarSafeTop();
    } else {
      setResolved(null);
    }
  }, [enabled]);

  useLayoutEffect(() => {
    if (enabled) measure();
  });

  useEffect(() => {
    if (!enabled) return undefined;
    const remeasureAfterLayoutChange = () => {
      invalidateNativeTitlebarSafeTop();
      measure();
    };
    const observer = new MutationObserver(remeasureAfterLayoutChange);
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["style", "data-platform", "dir"] });
    window.addEventListener("resize", remeasureAfterLayoutChange);
    document.addEventListener("scroll", measure, true);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", remeasureAfterLayoutChange);
      document.removeEventListener("scroll", measure, true);
    };
  }, [enabled, measure]);

  return resolved;
}

/**
 * Inline style that positions a panel at a resolved placement.
 *
 * `sizedByLayer` (the default) also writes the resolved inline and block size
 * onto the panel, so its box is exactly the rectangle the resolver worked with.
 * A panel measured from its own content passes `false`: writing the clamped size
 * back would make the next measurement read the clamped box rather than the
 * content, so a menu squeezed once would never regain its natural height. Its
 * CSS keeps the box, and the layer only owns the position.
 */
export function floatingPlacementStyle(
  resolved: FloatingPlacementResult | null,
  sizedByLayer = true,
): CSSProperties {
  if (!resolved) {
    return { visibility: "hidden" };
  }
  return sizedByLayer
    ? {
        blockSize: `${resolved.blockSize}px`,
        inlineSize: `${resolved.inlineSize}px`,
        left: `${resolved.left}px`,
        top: `${resolved.top}px`,
      }
    : { left: `${resolved.left}px`, top: `${resolved.top}px` };
}

/// The destination list (#2078, #2209): a column wide enough for a room name, as
/// tall as the space its anchor leaves, and scrollable past that. The cap is what
/// a large window is allowed to use; a side counts as roomy from
/// `FORWARD_LIST_COMFORTABLE_BLOCK_SIZE_PX`, so an anchor near the bottom edge
/// opens the list upwards instead of showing three rows of it.
export const FORWARD_LIST_INLINE_SIZE_PX = 240;
export const FORWARD_LIST_PREFERRED_BLOCK_SIZE_PX = 640;
export const FORWARD_LIST_COMFORTABLE_BLOCK_SIZE_PX = 240;

/**
 * Position a scrolling list at a resolved placement (#2078, #2209, #2212).
 *
 * The list is content-sized (a shorter list must not draw an empty box), so an
 * `above` box anchors its block-end edge: the resolver's `top` assumes a box
 * exactly `blockSize` tall and would otherwise float a short list far away from
 * the item that opened it. The titlebar-safe and viewport clamping stay in the
 * resolver; this only pins the edge that must not move. The size is written as
 * `max-block-size`, so the list scrolls its own rows past the room the anchor
 * leaves.
 */
export function anchoredListStyle(
  resolved: FloatingPlacementResult | null,
): CSSProperties | undefined {
  if (!resolved) {
    // Not hidden: the layer resolves the placement in a layout effect, so the
    // first commit never reaches the screen, and a hidden panel cannot take the
    // focus that opening it asks for.
    return undefined;
  }
  return {
    inlineSize: `${resolved.inlineSize}px`,
    left: `${resolved.left}px`,
    maxBlockSize: `${resolved.blockSize}px`,
    ...(resolved.placement === "above"
      ? { bottom: `${window.innerHeight - (resolved.top + resolved.blockSize)}px` }
      : { top: `${resolved.top}px` }),
  };
}

/**
 * The box a pinned (dragged) panel draws: the caller's size narrowed to the
 * layer bounds and to the edges the drag holds still.
 */
export function pinnedPanelSize(
  resolved: FloatingPlacementResult,
  pinned: {
    left: number | null;
    right: number | null;
    top: number | null;
    bottom: number | null;
  },
  [inlineSize, blockSize]: [number, number],
): [number, number] {
  const { bounds } = resolved;
  const maxInline = Math.max(0, bounds.right - bounds.left);
  const maxBlock = Math.max(0, bounds.bottom - bounds.top);
  const inline = Math.min(
    inlineSize,
    maxInline,
    pinned.right !== null
      ? Math.max(0, pinned.right - bounds.left)
      : pinned.left !== null
        ? Math.max(0, bounds.right - pinned.left)
        : maxInline,
  );
  const block = Math.min(
    blockSize,
    maxBlock,
    pinned.bottom !== null
      ? Math.max(0, pinned.bottom - bounds.top)
      : pinned.top !== null
        ? Math.max(0, bounds.bottom - pinned.top)
        : maxBlock,
  );
  return [inline, block];
}

/**
 * Style a panel at a rectangle the user dragged.
 *
 * A resize moves the panel off its anchor, so the pinned rectangle replaces
 * the anchor-derived one. Each axis records the edge the drag must not move:
 * `left`/`top` stay fixed for a right/bottom-edge drag, `right`/`bottom` for a
 * left/top-edge drag. The rendered size is narrowed from that edge to the
 * layer bounds, so a drag past a boundary stops the grabbed edge instead of
 * translating the pinned one (#1613). The caller's preferred size is kept, not
 * overwritten, so a temporary small window cannot lose it.
 */
export function pinnedPlacementStyle(
  resolved: FloatingPlacementResult,
  pinned: {
    left: number | null;
    right: number | null;
    top: number | null;
    bottom: number | null;
  },
  inlineSize: number,
  blockSize: number,
): CSSProperties {
  const { bounds } = resolved;
  const [inline, block] = pinnedPanelSize(resolved, pinned, [inlineSize, blockSize]);
  const left = pinned.right !== null ? pinned.right - inline : (pinned.left ?? bounds.left);
  const top = pinned.bottom !== null ? pinned.bottom - block : (pinned.top ?? bounds.top);
  return {
    blockSize: `${block}px`,
    inlineSize: `${inline}px`,
    left: `${clamp(left, bounds.left, Math.max(bounds.left, bounds.right - inline))}px`,
    top: `${clamp(top, bounds.top, Math.max(bounds.top, bounds.bottom - block))}px`,
  };
}

let cachedNativeTitlebarSafeTop: number | null = null;

/**
 * Read the shared CSS length in CSS pixels (custom properties may be calc()).
 *
 * The probe inserts and removes an element, which invalidates layout, so the
 * next rectangle read anywhere forces a full relayout. It is therefore read
 * once and cached until something that can move it changes: a resize, or the
 * root `style` / `data-platform` / `dir` the open panels observe (#1892).
 */
function nativeTitlebarSafeTop(): number {
  if (cachedNativeTitlebarSafeTop !== null) return cachedNativeTitlebarSafeTop;
  const probe = document.createElement("span");
  probe.style.cssText = "position:fixed;visibility:hidden;pointer-events:none;height:var(--native-titlebar-safe-block, 0px)";
  document.body.append(probe);
  const height = probe.getBoundingClientRect().height;
  probe.remove();
  cachedNativeTitlebarSafeTop = height;
  return height;
}

function invalidateNativeTitlebarSafeTop(): void {
  cachedNativeTitlebarSafeTop = null;
}

/** Keep modal descendants in their top layer, where they are not inert. */
export function FloatingLayer({ children }: { children: ReactNode }) {
  const modal = useContext(ModalPortalContext);
  const marker = useRef<HTMLSpanElement>(null);
  // Conditional popups mount directly into the established host, preserving
  // their caller's mount-time autofocus instead of delaying the portal.
  const [host, setHost] = useState<Element | null>(() => modal ? modal.current : typeof document === "undefined" ? null : document.body);
  useLayoutEffect(() => {
    setHost(marker.current?.closest("dialog") ?? document.body);
  }, []);
  if (typeof document === "undefined") return <>{children}</>;
  return <><span ref={marker} hidden />{host ? createPortal(children, host) : null}</>;
}

/**
 * Open state for a hover/focus popup.
 *
 * Hover and focus open the same popup, and pointer-leave, blur, or Escape
 * close it, so keyboard users reach exactly what pointer users see.
 */
export function useHoverFocusPopup(): {
  open: boolean;
  triggerProps: {
    onBlur: () => void;
    onFocus: () => void;
    onMouseEnter: () => void;
    onMouseLeave: () => void;
  };
} {
  const [open, setOpen] = useState(false);
  const openRef = useRef(open);
  openRef.current = open;

  useEffect(() => {
    if (!open) {
      return;
    }
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === "Escape" && !event.defaultPrevented && !event.isComposing && event.keyCode !== 229) {
        setOpen(false);
      }
    }
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [open]);

  return {
    open,
    triggerProps: {
      onBlur: () => setOpen(false),
      onFocus: () => setOpen(true),
      onMouseEnter: () => setOpen(true),
      onMouseLeave: () => setOpen(false),
    },
  };
}
