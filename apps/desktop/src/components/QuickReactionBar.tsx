import {
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject,
  useLayoutEffect,
  useMemo,
  useRef,
} from "react";

import { useAppStore } from "../domain/appStore";
import { t } from "../i18n/messages";
import {
  FloatingLayer,
  type FloatingRect,
  floatingPlacementStyle,
  useFloatingPlacement,
} from "./floatingLayer";
import { useOutsidePressDismissal } from "./popupDismissal";
import { reactionKeyDisplayText } from "./reactionDisplay";

const EMPTY_REACTIONS: readonly string[] = [];
const QUICK_BAR_FALLBACK_INLINE_SIZE_PX = 280;
const QUICK_BAR_FALLBACK_BLOCK_SIZE_PX = 40;

export interface QuickReactionBarProps {
  /** Override reactions for isolated tests; production consumes Rust's `quick_reactions_profile`. */
  reactions?: readonly string[];
  /** Reaction keys the signed-in user already placed on the target message. */
  ownReactionKeys?: ReadonlySet<string>;
  /** Trigger button; excluded from outside-press dismissal and used as fallback anchor. */
  anchorRef?: RefObject<HTMLElement | null>;
  /** Pointer coordinates captured on click so the bar opens next to the pointer. */
  anchorPoint?: { x: number; y: number } | null;
  onSelect: (reactionKey: string) => void;
  onOpenFullPicker: () => void;
  /** Escape dismissal: closes the bar and returns focus to the trigger. */
  onClose: () => void;
  /** Outside-press dismissal: closes the bar without moving focus. */
  onDismiss: () => void;
}

/**
 * Compact floating quick-reaction bar opened from a message's React button (#2013).
 *
 * Displays the Rust-resolved quick reactions (defaulting to frequently used
 * emoji from Rust until the user customizes the list in App Settings ->
 * Preferences) followed by a trailing "…" button that opens the full emoji picker.
 */
export function QuickReactionBar({
  reactions,
  ownReactionKeys,
  anchorRef,
  anchorPoint = null,
  onSelect,
  onOpenFullPicker,
  onClose,
  onDismiss,
}: QuickReactionBarProps) {
  const rustReactions = useAppStore(
    (store) => store.snapshot?.state.domain.quick_reactions_profile?.reactions ?? EMPTY_REACTIONS,
  );
  const items = reactions ?? rustReactions;
  const barRef = useRef<HTMLDivElement>(null);

  const anchorRect: FloatingRect | null = useMemo(
    () =>
      anchorPoint
        ? {
            top: anchorPoint.y,
            right: anchorPoint.x,
            bottom: anchorPoint.y,
            left: anchorPoint.x,
          }
        : null,
    [anchorPoint],
  );

  const resolvedPlacement = useFloatingPlacement({
    align: "end",
    anchorRect,
    anchorRef,
    blockSize: QUICK_BAR_FALLBACK_BLOCK_SIZE_PX,
    contentRef: barRef,
    inlineSize: QUICK_BAR_FALLBACK_INLINE_SIZE_PX,
    placement: "above",
  });

  useOutsidePressDismissal({
    open: true,
    kind: "timeline-reaction-popover",
    contentRef: barRef,
    triggerRef: anchorRef,
    onDismiss,
  });

  const initiallyFocused = useRef(false);
  useLayoutEffect(() => {
    if (resolvedPlacement && !initiallyFocused.current) {
      barRef.current?.querySelector<HTMLButtonElement>("button")?.focus();
      initiallyFocused.current = true;
    }
  }, [resolvedPlacement]);

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) {
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose();
      return;
    }
    const buttons = barRef.current
      ? Array.from(barRef.current.querySelectorAll<HTMLButtonElement>("button"))
      : [];
    if (buttons.length === 0) {
      return;
    }
    const activeIndex = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const isRtl = document.documentElement.dir === "rtl";
    const forwardKey = isRtl ? "ArrowLeft" : "ArrowRight";
    const backwardKey = isRtl ? "ArrowRight" : "ArrowLeft";

    if (event.key === forwardKey) {
      event.preventDefault();
      const next = activeIndex < 0 ? 0 : (activeIndex + 1) % buttons.length;
      buttons[next]?.focus();
    } else if (event.key === backwardKey) {
      event.preventDefault();
      const prev =
        activeIndex < 0 ? buttons.length - 1 : (activeIndex - 1 + buttons.length) % buttons.length;
      buttons[prev]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      buttons[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      buttons[buttons.length - 1]?.focus();
    }
  };

  return (
    <FloatingLayer>
      <div
        ref={barRef}
        className="quick-reaction-bar"
        role="toolbar"
        aria-label={t("timeline.quickReactions")}
        style={floatingPlacementStyle(resolvedPlacement, false)}
        onKeyDown={handleKeyDown}
      >
        {items.map((reaction) => {
          const isOwn = ownReactionKeys?.has(reaction) ?? false;
          return (
            <button
              key={reaction}
              type="button"
              className={`quick-reaction-item${isOwn ? " is-active" : ""}`}
              aria-label={t("timeline.quickReactWith", { reaction })}
              aria-pressed={isOwn}
              title={reaction}
              onClick={() => onSelect(reaction)}
            >
              <span className="quick-reaction-glyph" dir="auto">
                {reactionKeyDisplayText(reaction)}
              </span>
            </button>
          );
        })}
        <button
          type="button"
          className="quick-reaction-item quick-reaction-more"
          aria-label={t("timeline.moreReactions")}
          title={t("timeline.moreReactions")}
          onClick={onOpenFullPicker}
        >
          …
        </button>
      </div>
    </FloatingLayer>
  );
}
