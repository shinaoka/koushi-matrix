import { Search, X } from "lucide-react";
import { type RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { t } from "../i18n/messages";
import {
  CustomEmojiImage,
  type CustomPackSection,
  type StickerSelection
} from "./CustomEmojiImage";
import { FloatingLayer, floatingPlacementStyle, useFloatingPlacement } from "./floatingLayer";
import { ImeTextField } from "./ImeTextControl";
import { useOutsidePressDismissal } from "./popupDismissal";

const STICKER_PICKER_INLINE_SIZE_PX = 340;
const STICKER_PICKER_BLOCK_SIZE_PX = 360;

export interface StickerPickerProps {
  packs: CustomPackSection[];
  onSelectSticker: (sticker: StickerSelection) => void;
  onClose: () => void;
  anchorRef?: RefObject<HTMLElement | null>;
  placement?: "above" | "below";
  align?: "start" | "end";
}

/**
 * Compact sticker picker popover (#52). Renders Rust-owned sticker packs and
 * dispatches sticker selection; kept intentionally small and self-contained so
 * issue #2202 (GIF picker) can evolve the composer picker surface cleanly.
 */
export function StickerPicker({
  packs,
  onSelectSticker,
  onClose,
  anchorRef,
  placement = "above",
  align = "start"
}: StickerPickerProps) {
  const [query, setQuery] = useState("");
  const panelRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const initiallyFocusedRef = useRef(false);
  const composingRef = useRef(false);

  const resolvedPlacement = useFloatingPlacement({
    align,
    anchorRef,
    blockSize: STICKER_PICKER_BLOCK_SIZE_PX,
    comfortableBlockSize: 240,
    inlineSize: STICKER_PICKER_INLINE_SIZE_PX,
    placement,
    shrinkToAnchor: false
  });

  useOutsidePressDismissal({
    open: true,
    kind: "sticker-picker",
    contentRef: panelRef,
    triggerRef: anchorRef,
    onDismiss: onClose
  });

  useLayoutEffect(() => {
    if (resolvedPlacement && searchRef.current && !initiallyFocusedRef.current) {
      searchRef.current.focus({ preventScroll: true });
      initiallyFocusedRef.current = true;
    }
  }, [resolvedPlacement]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !event.defaultPrevented &&
        !composingRef.current &&
        !event.isComposing &&
        event.keyCode !== 229
      ) {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        if (anchorRef?.current instanceof HTMLElement && anchorRef.current.isConnected) {
          anchorRef.current.focus({ preventScroll: true });
        }
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [anchorRef, onClose]);

  const trimmedQuery = query.trim().toLowerCase();
  const visiblePacks = useMemo(() => {
    if (!trimmedQuery) {
      return packs;
    }
    return packs
      .map((pack) => ({
        ...pack,
        items: pack.items.filter(
          (item) =>
            item.shortcode.toLowerCase().includes(trimmedQuery) ||
            item.body.toLowerCase().includes(trimmedQuery)
        )
      }))
      .filter((pack) => pack.items.length > 0);
  }, [packs, trimmedQuery]);

  const panelStyle = floatingPlacementStyle(resolvedPlacement);

  return (
    <FloatingLayer>
      <div
        ref={panelRef}
        className="sticker-picker"
        role="dialog"
        aria-label={t("composer.stickerPicker")}
        style={panelStyle}
        onCompositionStart={() => {
          composingRef.current = true;
        }}
        onCompositionEnd={() => {
          composingRef.current = false;
        }}
      >
        <div className="sticker-picker-header">
          <div className="sticker-picker-search">
            <Search size={14} aria-hidden="true" />
            <ImeTextField
              ref={searchRef}
              className="sticker-picker-search-input"
              aria-label={t("composer.stickerSearch")}
              placeholder={t("composer.stickerSearch")}
              value={query}
              onChange={(event) => setQuery(event.currentTarget.value)}
            />
          </div>
          <button
            type="button"
            className="icon-button sticker-picker-close"
            aria-label={t("action.close")}
            onClick={onClose}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>

        <div className="sticker-picker-body" role="region" aria-label={t("composer.stickerPicker")}>
          {packs.length === 0 ? (
            <p className="sticker-picker-empty">{t("composer.stickerEmpty")}</p>
          ) : visiblePacks.length === 0 ? (
            <p className="sticker-picker-empty">{t("composer.stickerNoResults")}</p>
          ) : (
            visiblePacks.map((pack) => (
              <div key={pack.id} className="sticker-picker-section">
                <h3 className="sticker-picker-section-title">{pack.label}</h3>
                <div className="sticker-picker-grid">
                  {pack.items.map((item) => (
                    <button
                      key={`${pack.id}:${item.shortcode}`}
                      type="button"
                      className="sticker-picker-item"
                      data-sticker-shortcode={item.shortcode}
                      aria-label={t("composer.stickerSend", { name: item.body })}
                      title={`:${item.shortcode}: — ${item.body}`}
                      onClick={() => {
                        onSelectSticker(item);
                        onClose();
                      }}
                    >
                      <CustomEmojiImage
                        mxcUri={item.url}
                        alt={item.body}
                        title={`:${item.shortcode}:`}
                        className="sticker-picker-image"
                      />
                      <span className="sticker-picker-label">:{item.shortcode}:</span>
                    </button>
                  ))}
                </div>
              </div>
            ))
          )}
        </div>
      </div>
    </FloatingLayer>
  );
}
