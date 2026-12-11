import { Minimize2, Search, X } from "lucide-react";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  FloatingLayer,
  type FloatingRect,
  floatingPlacementStyle,
  pinnedPanelSize,
  pinnedPlacementStyle,
  useFloatingPlacement,
} from "./floatingLayer";
import { t } from "../i18n/messages";
import { ImeTextField } from "./ImeTextControl";
import { Tooltip } from "./Tooltip";
import { CustomEmojiImage, type CustomPackSection } from "./CustomEmojiImage";
import { useEmojiPickerSize } from "./useEmojiPickerSize";
import {
  EMOJI_BY_CATEGORY,
  EMOJI_CATEGORIES,
  type EmojiCategory,
  type EmojiEntry,
} from "./emojiData";

const MAX_RECENT = 24;
const EMOJI_CATEGORY_ICONS: Record<EmojiCategory, string> = {
  people: "😀",
  nature: "🐕",
  foods: "🍎",
  activity: "⚽️",
  places: "🚗",
  objects: "💡",
  symbols: "⁉️",
  flags: "🏁",
};

/**
 * Fallback emoji column count, used until the grid width has been measured.
 * The measured count is the single source of truth: it drives both the
 * rendered CSS grid (through `--emoji-picker-columns`) and the ArrowUp /
 * ArrowDown keyboard step, so the two can never disagree.
 */
export const EMOJI_PICKER_GRID_COLUMNS = 10;
/**
 * Fixed cell pitch: resizing the panel changes how many rows and columns fit,
 * never the spacing between emoji.
 */
export const EMOJI_PICKER_CELL_SIZE_PX = 24;
export const EMOJI_PICKER_CELL_GAP_PX = 2;

/** Columns of fixed-size cells that fit in a grid of the given inline size. */
export function emojiPickerColumnsForWidth(width: number): number {
  return Math.max(
    1,
    Math.floor((width + EMOJI_PICKER_CELL_GAP_PX) / (EMOJI_PICKER_CELL_SIZE_PX + EMOJI_PICKER_CELL_GAP_PX)),
  );
}
/** Preferred panel inline size; narrowed to the available space when smaller. */
export const EMOJI_PICKER_INLINE_SIZE_PX = 380;
/** Preferred panel block size; narrowed to the available space when smaller. */
export const EMOJI_PICKER_BLOCK_SIZE_PX = 520;

/**
 * Placement inputs kept as named constants: the picker prefers opening above
 * its trigger, and only flips when a comfortable panel would not fit.
 */
const EMOJI_PICKER_COMFORTABLE_BLOCK_SIZE_PX = 360;

const MIN_PICKER_WIDTH = 300;
const MIN_PICKER_HEIGHT = 200;
const MAX_PICKER_SIZE = 1200;
const RESIZE_KEY_STEP = 20;
/**
 * A keyboard resize commits once the keys stop: every commit is an
 * `UpdateSettings` round-trip plus a settings write, so auto-repeat must not
 * send one per key (#1826). 250 ms matches the invite-search debounce in
 * `SpaceMembersPanel`, the repository's other user-input debounce.
 */
export const EMOJI_PICKER_KEYBOARD_COMMIT_MS = 250;

function constrainPickerSize(width: number, height: number): [number, number] {
  return [
    Math.round(Math.max(MIN_PICKER_WIDTH, Math.min(MAX_PICKER_SIZE, width))),
    Math.round(Math.max(MIN_PICKER_HEIGHT, Math.min(MAX_PICKER_SIZE, height))),
  ];
}

/**
 * Move a drawn box by a drag delta.
 *
 * The grabbed edge follows the pointer, so a box the layer narrowed moves
 * exactly as far as the pointer (#1826). A box it already narrowed below the
 * minimum may only shrink no further, so the drag cannot snap it up to a size
 * the window does not offer.
 */
function movedPickerSize(drawn: FloatingRect, delta: [number, number]): [number, number] {
  const move = (value: number, by: number, min: number): number =>
    Math.round(Math.min(Math.max(min, value + by), MAX_PICKER_SIZE));
  const width = drawn.right - drawn.left;
  const height = drawn.bottom - drawn.top;
  return [
    move(width, delta[0], Math.min(MIN_PICKER_WIDTH, width)),
    move(height, delta[1], Math.min(MIN_PICKER_HEIGHT, height)),
  ];
}

interface PickerResizeDrag {
  pointer: { x: number; y: number };
  /** Panel rectangle when the drag began: the grabbed edges move from here. */
  rect: FloatingRect;
  /** Physical edges the grabbed handle moves: -1 is the left/top one. */
  horizontal: -1 | 0 | 1;
  vertical: -1 | 0 | 1;
  /** Preferred size when the drag began: every move is measured from here, so
   * a panel the layer narrowed cannot stand in for the user's chosen size. */
  preferred: [number, number];
  /** Preferred size this drag currently asks for; committed on release. */
  next: [number, number];
  /** Marked corner, pinned for the drag so an alignment flip cannot move it. */
  marked: FrameZoneName;
  moved: boolean;
}

type FrameZoneName =
  | "top"
  | "bottom"
  | "left"
  | "right"
  | "top-left"
  | "top-right"
  | "bottom-left"
  | "bottom-right";

interface FrameZone {
  name: FrameZoneName;
  horizontal: -1 | 0 | 1;
  vertical: -1 | 0 | 1;
}

/** The whole frame resizes: four edges, four corners (#1583). */
const FRAME_ZONES: FrameZone[] = [
  { horizontal: 0, name: "top", vertical: -1 },
  { horizontal: 0, name: "bottom", vertical: 1 },
  { horizontal: -1, name: "left", vertical: 0 },
  { horizontal: 1, name: "right", vertical: 0 },
  { horizontal: -1, name: "top-left", vertical: -1 },
  { horizontal: 1, name: "top-right", vertical: -1 },
  { horizontal: -1, name: "bottom-left", vertical: 1 },
  { horizontal: 1, name: "bottom-right", vertical: 1 },
];

/**
 * Logical insets place a frame zone; the cursor names the physical edge pair
 * because pointer coordinates are physical. A resize strip on an inline-side
 * in RTL is the physical left one, so the inline side is mapped through the
 * root direction.
 */
function frameZoneClass(zone: FrameZone, rtl: boolean, marked: boolean): string {
  const position: string[] = [];
  if (zone.vertical < 0) position.push("at-block-start");
  if (zone.vertical > 0) position.push("at-block-end");
  if (zone.horizontal !== 0) {
    position.push((zone.horizontal < 0) !== rtl ? "at-inline-start" : "at-inline-end");
  }
  const shape =
    zone.horizontal !== 0 && zone.vertical !== 0
      ? "is-corner"
      : zone.horizontal !== 0
        ? "is-edge-inline"
        : "is-edge-block";
  const cursor =
    zone.horizontal !== 0 && zone.vertical !== 0
      ? zone.horizontal === zone.vertical
        ? "is-nwse"
        : "is-nesw"
      : zone.horizontal !== 0
        ? "is-ew"
        : "is-ns";
  return ["emoji-picker-resize", shape, cursor, ...position, marked ? "is-marked" : ""]
    .filter(Boolean)
    .join(" ");
}

interface EmojiPickerProps {
  onSelect: (emoji: string) => void;
  onClose: () => void;
  size?: [number, number] | null;
  onSizeChange?: (size: [number, number]) => void;
  recentEmojis?: string[];
  onRecentEmojisChange?: (emojis: string[]) => void;
  /** Rust-owned custom emoji packs to surface alongside Unicode emoji (#52). */
  customEmojiPacks?: CustomPackSection[];
  /** Element that triggered the picker; excluded from outside-click detection
   * so the trigger button can handle its own toggle without the picker
   * re-opening after the outside-click handler fires. It is also the anchor
   * rectangle the floating layer is positioned against. */
  anchorRef?: RefObject<Element | null>;
  placement?: "above" | "below";
  align?: "start" | "end";
  className?: string;
}

export function EmojiPicker({
  onSelect,
  onClose,
  size,
  onSizeChange,
  recentEmojis = [],
  onRecentEmojisChange,
  customEmojiPacks = [],
  anchorRef,
  placement = "above",
  align = "start",
  className,
}: EmojiPickerProps) {
  const savedSize = useEmojiPickerSize();
  size ??= savedSize.size;
  onSizeChange ??= savedSize.save;
  const [draftSize, setDraftSize] = useState<[number, number]>(() =>
    size ? constrainPickerSize(...size) : [EMOJI_PICKER_INLINE_SIZE_PX, EMOJI_PICKER_BLOCK_SIZE_PX]
  );
  /** Size the panel draws while a pointer drag is in flight; null between drags,
   * when the committed preference is drawn instead. */
  const [renderedSize, setRenderedSize] = useState<[number, number] | null>(null);
  const drag = useRef<PickerResizeDrag | null>(null);
  /** Size the last burst of arrow keys asked for, and its commit timer. */
  const pendingKeyboardSize = useRef<[number, number] | null>(null);
  const keyboardCommitTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  /** Latest commit callback, read by the timer and the unmount flush. */
  const saveSize = useRef(onSizeChange);
  saveSize.current = onSizeChange;
  /**
   * Edges a pointer resize must hold still (one per axis); until set, the panel
   * is anchored.
   */
  const [pinnedGeometry, setPinnedGeometry] = useState<{
    bottom: number | null;
    left: number | null;
    marked: FrameZoneName;
    right: number | null;
    top: number | null;
  } | null>(null);
  const [query, setQuery] = useState("");
  /** Names the clip description the dialog points at while the marker shows. */
  const clippedDescriptionId = useId();
  const [activeCategory, setActiveCategory] = useState<
    EmojiCategory | "recent"
  >("people");
  const panelRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const [gridColumns, setGridColumns] = useState(EMOJI_PICKER_GRID_COLUMNS);
  const searchRef = useRef<HTMLInputElement>(null);
  const categoryRefs = useRef<Record<EmojiCategory, HTMLDivElement | null>>({
    people: null,
    nature: null,
    foods: null,
    activity: null,
    places: null,
    objects: null,
    symbols: null,
    flags: null,
  });
  const recentRef = useRef<HTMLDivElement | null>(null);

  const trimmedQuery = query.trim().toLowerCase();
  const searching = trimmedQuery.length > 0;

  const filtered = useMemo(() => {
    if (!searching) {
      return null;
    }
    const results: EmojiEntry[] = [];
    for (const category of EMOJI_CATEGORIES) {
      for (const entry of EMOJI_BY_CATEGORY[category]) {
        if (entry.search.includes(trimmedQuery)) {
          results.push(entry);
        }
      }
    }
    return results;
  }, [searching, trimmedQuery]);

  const filteredCustomPacks = useMemo(() => {
    if (!searching) {
      return customEmojiPacks;
    }
    return customEmojiPacks
      .map((pack) => ({
        ...pack,
        items: pack.items.filter(
          (item) =>
            item.shortcode.toLowerCase().includes(trimmedQuery) ||
            item.body.toLowerCase().includes(trimmedQuery)
        ),
      }))
      .filter((pack) => pack.items.length > 0);
  }, [customEmojiPacks, searching, trimmedQuery]);

  const recentEntries = useMemo(() => {
    const all = new Map<string, EmojiEntry>();
    for (const category of EMOJI_CATEGORIES) {
      for (const entry of EMOJI_BY_CATEGORY[category]) {
        all.set(entry.emoji, entry);
      }
    }
    return recentEmojis
      .map((emoji) => all.get(emoji))
      .filter((entry): entry is EmojiEntry => entry != null);
  }, [recentEmojis]);

  const resolvedPlacement = useFloatingPlacement({
    align,
    anchorRef,
    blockSize: draftSize[1],
    comfortableBlockSize: EMOJI_PICKER_COMFORTABLE_BLOCK_SIZE_PX,
    inlineSize: draftSize[0],
    placement,
    // The messages and the pane an anchor sits in are not a size cap: the
    // picker draws the saved size and scrolls its grid, so only the window
    // can narrow it (and the layer then shifts it into view) (#1839).
    shrinkToAnchor: false,
  });

  const resizeAbove = resolvedPlacement?.placement === "above";
  const resizeLeft = (resolvedPlacement?.align === "end") !== (document.documentElement.dir === "rtl");
  /** The marked corner is the one furthest from the anchor; a pinned panel keeps
   * the corner it was resized from, whatever the resolver does afterwards. */
  const markedZone: FrameZoneName =
    pinnedGeometry?.marked ??
    (`${resizeAbove ? "top" : "bottom"}-${resizeLeft ? "left" : "right"}` as FrameZoneName);

  // Every section grid spans the body's content box, so one measurement there
  // sets the column count for all of them.
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      if (entry.contentRect.width > 0) {
        setGridColumns(emojiPickerColumnsForWidth(entry.contentRect.width));
      }
    });
    observer.observe(body);
    return () => observer.disconnect();
  }, []);

  const initiallyFocused = useRef(false);
  useLayoutEffect(() => {
    if (resolvedPlacement && searchRef.current && !initiallyFocused.current) {
      searchRef.current.focus();
      initiallyFocused.current = true;
    }
  }, [resolvedPlacement]);

  useEffect(() => {
    function handleClickOutside(event: MouseEvent) {
      if (
        panelRef.current &&
        !panelRef.current.contains(event.target as Node) &&
        !(anchorRef?.current?.contains(event.target as Node) ?? false)
      ) {
        onClose();
      }
    }
    document.addEventListener("mousedown", handleClickOutside);
    return () => {
      document.removeEventListener("mousedown", handleClickOutside);
    };
  }, [onClose, anchorRef]);

  const handleSelect = useCallback(
    (emoji: string) => {
      onRecentEmojisChange?.(
        [emoji, ...recentEmojis.filter((item) => item !== emoji)].slice(0, MAX_RECENT)
      );
      onSelect(emoji);
      onClose();
    },
    [onSelect, onClose, onRecentEmojisChange, recentEmojis],
  );

  const handleSelectCustom = useCallback(
    (shortcode: string) => {
      onSelect(`:${shortcode}:`);
      onClose();
    },
    [onSelect, onClose],
  );

  const scrollToCategory = useCallback((category: EmojiCategory | "recent") => {
    const node =
      category === "recent"
        ? recentRef.current
        : categoryRefs.current[category];
    if (node) {
      node.scrollIntoView({ block: "start" });
    }
  }, []);

  /** Write the size the last burst of arrow keys asked for, once. */
  const flushKeyboardResize = useCallback(() => {
    if (keyboardCommitTimer.current !== null) {
      clearTimeout(keyboardCommitTimer.current);
      keyboardCommitTimer.current = null;
    }
    const pending = pendingKeyboardSize.current;
    pendingKeyboardSize.current = null;
    if (pending) saveSize.current?.(pending);
  }, []);

  // Every edge and corner resizes (#1583). The grabbed edges follow the
  // pointer and the opposite ones stay where the drag started, so the anchored
  // placement and its flip heuristic cannot move the panel under the pointer.
  // The pinned rectangle outlives the drag: recomputing it from the anchor on
  // release would snap an anchor-side edge back and fight the gesture.
  const beginResize = (zone: FrameZone) => (event: ReactPointerEvent<HTMLElement>) => {
    if (event.button !== 0 || !panelRef.current || !resolvedPlacement) return;
    event.preventDefault();
    // Keys pressed just before the drag are an earlier choice: write them first
    // so this drag's release cannot be overwritten by a late timer.
    flushKeyboardResize();
    const rect = panelRef.current.getBoundingClientRect();
    drag.current = {
      horizontal: zone.horizontal,
      marked: markedZone,
      moved: false,
      pointer: { x: event.clientX, y: event.clientY },
      preferred: draftSize,
      next: draftSize,
      rect: { bottom: rect.bottom, left: rect.left, right: rect.right, top: rect.top },
      vertical: zone.vertical,
    };
    event.currentTarget.setPointerCapture(event.pointerId);
  };

  const moveResize = (event: ReactPointerEvent<HTMLElement>) => {
    const start = drag.current;
    if (!start) return;
    const dx = event.clientX - start.pointer.x;
    const dy = event.clientY - start.pointer.y;
    // The committed preference is measured from the chosen size, never the
    // drawn box: the layer narrows that box to a small window, and a drag must
    // not adopt the narrowed size as the user's choice (#1583).
    start.next = constrainPickerSize(
      start.preferred[0] + start.horizontal * dx,
      start.preferred[1] + start.vertical * dy,
    );
    start.moved = true;
    setDraftSize(start.next);
    // What is drawn moves from the box it is drawn at (#1826): measuring it
    // from the preference would move the grabbed edge past the pointer by
    // however much the layer had narrowed the box.
    setRenderedSize(movedPickerSize(start.rect, [start.horizontal * dx, start.vertical * dy]));
    // Record the edge this gesture must hold still. The drawn size is
    // narrowed from that edge to the layer bounds, so dragging an edge past a
    // boundary cannot translate the opposite edge (#1613).
    setPinnedGeometry({
      bottom: start.vertical < 0 ? start.rect.bottom : null,
      left: start.horizontal < 0 ? null : start.rect.left,
      marked: start.marked,
      right: start.horizontal < 0 ? start.rect.right : null,
      top: start.vertical < 0 ? null : start.rect.top,
    });
  };

  const endResize = (event: ReactPointerEvent<HTMLElement>) => {
    const start = drag.current;
    if (!start) return;
    drag.current = null;
    event.currentTarget.releasePointerCapture(event.pointerId);
    // The gesture is over: the committed size is drawn again, narrowed by the
    // layer like any other box.
    setRenderedSize(null);
    if (start.moved) onSizeChange?.(start.next);
  };

  const cancelResize = () => {
    drag.current = null;
    setPinnedGeometry(null);
    setRenderedSize(null);
    setDraftSize(size ?? [EMOJI_PICKER_INLINE_SIZE_PX, EMOJI_PICKER_BLOCK_SIZE_PX]);
  };

  // The marked handle is the only one in the tab order, and the arrow keys move
  // its two edges just like a pointer would. Keys are one gesture: the
  // preference is written once they stop, the way a pointer drag writes on
  // release, and a key the clamp cannot honour writes nothing (#1826).
  const keyboardResize = (event: ReactKeyboardEvent<HTMLElement>, zone: FrameZone) => {
    const horizontal = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    const vertical = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (horizontal === 0 && vertical === 0) return;
    event.preventDefault();
    // A pointer drag owns the size until it is released; a key pressed during
    // the gesture must not queue a commit that lands after the release.
    if (drag.current) return;
    const next = constrainPickerSize(
      draftSize[0] + horizontal * zone.horizontal * RESIZE_KEY_STEP,
      draftSize[1] + vertical * zone.vertical * RESIZE_KEY_STEP,
    );
    if (next[0] === draftSize[0] && next[1] === draftSize[1]) return;
    setDraftSize(next);
    pendingKeyboardSize.current = next;
    if (keyboardCommitTimer.current !== null) clearTimeout(keyboardCommitTimer.current);
    keyboardCommitTimer.current = setTimeout(flushKeyboardResize, EMOJI_PICKER_KEYBOARD_COMMIT_MS);
  };

  // Closing the picker must not drop the size the keys just asked for.
  useEffect(() => () => flushKeyboardResize(), [flushKeyboardResize]);

  // Rendered in a body-level floating layer: the composer lives inside
  // overflow-clipped panes (the thread pane), so an anchored popup would be cut
  // off at the pane boundary. Coordinates are physical because they come from
  // viewport rect measurements; the logical side is carried by `align-*`.
  // A drag draws the box it is moving; every other moment draws the committed
  // preference, which the layer narrows to the window.
  const drawnSize = renderedSize ?? draftSize;
  // The size this picker asks for, against the box the layer can actually draw
  // for it. A narrowed box keeps the preference (#1583), so a smaller picker is
  // otherwise indistinguishable from a size that never persisted. A drag draws
  // `renderedSize`, so the comparison uses the box that drag asks for, not the
  // preference it started from.
  const shownSize: [number, number] = !resolvedPlacement
    ? draftSize
    : pinnedGeometry
      ? pinnedPanelSize(resolvedPlacement, pinnedGeometry, drawnSize)
      : [resolvedPlacement.inlineSize, resolvedPlacement.blockSize];
  const clipped = shownSize[0] < draftSize[0] || shownSize[1] < draftSize[1];
  const clippedLabel = clipped
    ? t("composer.emojiClipped", {
        drawn: `${shownSize[0]}×${shownSize[1]}`,
        saved: `${draftSize[0]}×${draftSize[1]}`,
      })
    : null;
  const panel = (
    <div
      ref={panelRef}
      className={[
        "emoji-picker",
        `is-${resolvedPlacement?.placement ?? placement}`,
        `align-${resolvedPlacement?.align ?? align}`,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      role="dialog"
      aria-label={t("composer.emoji")}
      aria-describedby={clipped ? clippedDescriptionId : undefined}
      style={
        pinnedGeometry && resolvedPlacement
          ? pinnedPlacementStyle(resolvedPlacement, pinnedGeometry, drawnSize[0], drawnSize[1])
          : floatingPlacementStyle(resolvedPlacement)
      }
      onKeyDown={(event) => {
        if (event.key === "Escape" && !event.defaultPrevented && !event.nativeEvent.isComposing && event.keyCode !== 229) {
          event.preventDefault();
          event.stopPropagation();
          onClose();
          if (anchorRef?.current instanceof HTMLElement) anchorRef.current.focus();
        }
      }}
    >
      {FRAME_ZONES.map((zone) => {
        const className = frameZoneClass(
          zone,
          document.documentElement.dir === "rtl",
          zone.name === markedZone,
        );
        const pointerHandlers = {
          onLostPointerCapture: () => {
            drag.current = null;
            setRenderedSize(null);
          },
          onPointerCancel: cancelResize,
          onPointerDown: beginResize(zone),
          onPointerMove: moveResize,
          onPointerUp: endResize,
        };
        return zone.name === markedZone ? (
          <button
            key={zone.name}
            type="button"
            className={className}
            data-emoji-picker-resize={zone.name}
            aria-label={t("composer.emojiResize")}
            onKeyDown={(event) => keyboardResize(event, zone)}
            {...pointerHandlers}
          >
            <span aria-hidden="true">⋰</span>
          </button>
        ) : (
          <div
            key={zone.name}
            className={className}
            data-emoji-picker-resize={zone.name}
            aria-hidden="true"
            {...pointerHandlers}
          />
        );
      })}
      <div className="emoji-picker-header">
        {clippedLabel ? (
          <span id={clippedDescriptionId} className="sr-only">
            {clippedLabel}
          </span>
        ) : null}
        <div className="emoji-picker-search">
          <Search size={14} aria-hidden="true" />
          <ImeTextField
            ref={searchRef}
            type="search"
            value={query}
            syncKey="emoji-search"
            placeholder={t("composer.emojiSearch")}
            aria-label={t("composer.emojiSearch")}
            onChange={(event) => setQuery(event.currentTarget.value)}
          />
        </div>
        {clippedLabel ? (
          <Tooltip label={clippedLabel} placement="below" align="end">
            {(tooltipProps) => (
              // A marker, not a control: it owns no gesture, takes no focus, and
              // only answers a hover. The same fact is the dialog's description
              // below, so a keyboard user does not need this pointer-only bubble.
              <span
                className="emoji-picker-clip"
                aria-hidden="true"
                tabIndex={-1}
                {...tooltipProps}
              >
                <Minimize2 size={14} />
              </span>
            )}
          </Tooltip>
        ) : null}
        <Tooltip label={t("mediaGallery.close")} placement="below" align="end">
          {(tooltipProps) => (
            <button
              className="icon-button"
              type="button"
              aria-label={t("mediaGallery.close")}
              onClick={onClose}
              {...tooltipProps}
            >
              <X size={14} />
            </button>
          )}
        </Tooltip>
      </div>

      {!searching && (
        <div className="emoji-picker-tabs" role="tablist">
          {recentEntries.length > 0 && (
            <Tooltip label={t("composer.emojiRecent")} placement="below">
              {(tooltipProps) => (
                <button
                  className={`emoji-picker-tab ${activeCategory === "recent" ? "active" : ""}`}
                  type="button"
                  role="tab"
                  aria-selected={activeCategory === "recent"}
                  aria-label={t("composer.emojiRecent")}
                  onClick={() => {
                    setActiveCategory("recent");
                    scrollToCategory("recent");
                  }}
                  {...tooltipProps}
                >
                  <span aria-hidden="true">🕒</span>
                </button>
              )}
            </Tooltip>
          )}
          {EMOJI_CATEGORIES.map((category) => (
            <Tooltip
              key={category}
              label={t(`emoji.category.${category}` as const)}
              placement="below"
            >
              {(tooltipProps) => (
                <button
                  className={`emoji-picker-tab ${activeCategory === category ? "active" : ""}`}
                  type="button"
                  role="tab"
                  aria-selected={activeCategory === category}
                  aria-label={t(`emoji.category.${category}` as const)}
                  onClick={() => {
                    setActiveCategory(category);
                    scrollToCategory(category);
                  }}
                  {...tooltipProps}
                >
                  <span aria-hidden="true">{EMOJI_CATEGORY_ICONS[category]}</span>
                </button>
              )}
            </Tooltip>
          ))}
        </div>
      )}

      {/* The grid scrolls here while the header and tabs stay put. A focused
          region owns the arrow, Page and Home/End keys for scrolling, so the
          region is its own tab stop: the grid's keys move between cells and
          cannot scroll it, and the marked frame handle keeps its arrows for
          resizing (#1839). */}
      <div
        ref={bodyRef}
        className="emoji-picker-body"
        role="region"
        aria-label={t("composer.emojiList")}
        tabIndex={0}
      >
        {savedSize.failed && <p role="alert">{t("composer.emojiSizeSaveFailed")}</p>}
        {searching ? (
          (filtered && filtered.length > 0) || filteredCustomPacks.length > 0 ? (
            <>
              {filteredCustomPacks.map((pack) => (
                <div key={pack.id} className="emoji-picker-section emoji-picker-custom-section">
                  <h3>{pack.label}</h3>
                  <CustomEmojiGrid
                    items={pack.items}
                    columns={gridColumns}
                    onSelect={handleSelectCustom}
                  />
                </div>
              ))}
              {filtered && filtered.length > 0 ? (
                <EmojiGrid entries={filtered} columns={gridColumns} onSelect={handleSelect} />
              ) : null}
            </>
          ) : (
            <div className="emoji-picker-empty">{t("emoji.noResults")}</div>
          )
        ) : (
          <>
            {customEmojiPacks.map((pack) => (
              <div key={pack.id} className="emoji-picker-section emoji-picker-custom-section">
                <h3>{pack.label}</h3>
                <CustomEmojiGrid
                  items={pack.items}
                  columns={gridColumns}
                  onSelect={handleSelectCustom}
                />
              </div>
            ))}
            {recentEntries.length > 0 && (
              <div
                ref={(node) => {
                  recentRef.current = node;
                }}
                className="emoji-picker-section"
              >
                <h3>{t("composer.emojiRecent")}</h3>
                <EmojiGrid entries={recentEntries} columns={gridColumns} onSelect={handleSelect} />
              </div>
            )}
            {EMOJI_CATEGORIES.map((category) => (
              <div
                key={category}
                ref={(node) => {
                  categoryRefs.current[category] = node;
                }}
                className="emoji-picker-section"
              >
                <h3>{t(`emoji.category.${category}` as const)}</h3>
                <EmojiGrid
                  entries={EMOJI_BY_CATEGORY[category]}
                  columns={gridColumns}
                  onSelect={handleSelect}
                />
              </div>
            ))}
          </>
        )}
      </div>
    </div>
  );

  return <FloatingLayer>{panel}</FloatingLayer>;
}

function CustomEmojiGrid({
  items,
  columns,
  onSelect,
}: {
  items: CustomPackSection["items"];
  columns: number;
  onSelect: (shortcode: string) => void;
}) {
  return (
    <div
      className="emoji-picker-grid emoji-picker-custom-grid"
      role="grid"
      style={
        {
          "--emoji-picker-columns": columns,
          "--emoji-picker-cell-size": `${EMOJI_PICKER_CELL_SIZE_PX}px`,
          "--emoji-picker-cell-gap": `${EMOJI_PICKER_CELL_GAP_PX}px`,
        } as CSSProperties
      }
    >
      {items.map((item) => (
        <button
          key={item.shortcode}
          className="emoji-picker-item emoji-picker-custom-item"
          type="button"
          data-custom-shortcode={item.shortcode}
          title={`:${item.shortcode}:`}
          aria-label={`:${item.shortcode}:`}
          onClick={() => onSelect(item.shortcode)}
        >
          <CustomEmojiImage
            mxcUri={item.url}
            alt={`:${item.shortcode}:`}
            title={`:${item.shortcode}:`}
            className="emoji-picker-custom-img"
          />
        </button>
      ))}
    </div>
  );
}

function EmojiGrid({
  entries,
  columns,
  onSelect,
}: {
  entries: EmojiEntry[];
  columns: number;
  onSelect: (emoji: string) => void;
}) {
  // focusedIndex drives tabIndex so the roving-tabindex pattern is consistent;
  // actual DOM focus is moved synchronously in handleKeyDown so no async
  // React-cycle races arise during Playwright keyboard events.
  const [focusedIndex, setFocusedIndex] = useState<number | null>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);

  // Sync itemRefs array length with entries
  itemRefs.current = itemRefs.current.slice(0, entries.length);

  function handleKeyDown(event: ReactKeyboardEvent<HTMLButtonElement>, index: number) {
    let next: number | null = null;
    if (event.key === "ArrowRight") {
      next = index + 1 < entries.length ? index + 1 : index;
    } else if (event.key === "ArrowLeft") {
      next = index - 1 >= 0 ? index - 1 : index;
    } else if (event.key === "ArrowDown") {
      const candidate = index + columns;
      next = candidate < entries.length ? candidate : index;
    } else if (event.key === "ArrowUp") {
      const candidate = index - columns;
      next = candidate >= 0 ? candidate : index;
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      onSelect(entries[index].emoji);
      return;
    }
    if (next !== null && next !== index) {
      event.preventDefault();
      // Update tabIndex state and focus synchronously so the DOM reflects the
      // change before any Playwright assertion runs.
      setFocusedIndex(next);
      itemRefs.current[next]?.focus();
    }
  }

  return (
    <div
      className="emoji-picker-grid"
      role="grid"
      // The rendered column count and the keyboard step share this value.
      style={
        {
          "--emoji-picker-columns": columns,
          "--emoji-picker-cell-size": `${EMOJI_PICKER_CELL_SIZE_PX}px`,
          "--emoji-picker-cell-gap": `${EMOJI_PICKER_CELL_GAP_PX}px`,
        } as CSSProperties
      }
    >
      {entries.map((entry, index) => (
        <button
          key={entry.emoji}
          ref={(node) => {
            itemRefs.current[index] = node;
          }}
          className="emoji-picker-item"
          type="button"
          title={entry.label}
          aria-label={entry.label}
          // Roving tabindex: only the active cell participates in the tab
          // sequence; all others are skipped by Tab.
          tabIndex={index === (focusedIndex ?? 0) ? 0 : -1}
          onFocus={() => setFocusedIndex(index)}
          onKeyDown={(e) => handleKeyDown(e, index)}
          onClick={() => onSelect(entry.emoji)}
        >
          {entry.emoji}
        </button>
      ))}
    </div>
  );
}
