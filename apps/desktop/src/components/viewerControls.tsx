import type { KeyboardEvent as ReactKeyboardEvent, ReactNode, Ref } from "react";

import { Tooltip, type TooltipPlacement } from "./Tooltip";

/**
 * The media viewers' control: a plain `.icon-button` with a tooltip. The image
 * viewer (#1810) and the PDF viewer (#2096) both build their bars from it, so
 * the two look and behave alike.
 */
export function ViewerIconButton({
  label,
  placement,
  align,
  disabled,
  pressed,
  expanded,
  hasPopup,
  buttonRef,
  onClick,
  children
}: {
  label: string;
  placement: TooltipPlacement;
  align?: "start" | "end";
  disabled?: boolean;
  /** A toggle shows its on state the way other active icon buttons do. */
  pressed?: boolean;
  expanded?: boolean;
  hasPopup?: "menu";
  buttonRef?: Ref<HTMLButtonElement>;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip label={label} placement={placement} align={align}>
      {(tooltipProps) => (
        <button
          ref={buttonRef}
          className={pressed ? "icon-button is-active" : "icon-button"}
          type="button"
          aria-label={label}
          aria-pressed={pressed}
          aria-expanded={expanded}
          aria-haspopup={hasPopup}
          disabled={disabled}
          onClick={onClick}
          {...tooltipProps}
        >
          {children}
        </button>
      )}
    </Tooltip>
  );
}

/**
 * #1810: which way a Left/Right arrow turns the page, once the viewer has found
 * it cannot use the key to pan or scroll. Alt, Ctrl and Meta leave it alone.
 */
export function arrowPagingStep(event: ReactKeyboardEvent): -1 | 1 | null {
  if (event.altKey || event.ctrlKey || event.metaKey) {
    return null;
  }
  return event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : null;
}
