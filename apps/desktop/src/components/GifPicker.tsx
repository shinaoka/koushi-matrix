import { RefreshCw, Search, Settings, X } from "lucide-react";
import { type RefObject, useEffect, useRef, useState } from "react";

import {
  renderableThumbnailSourceUrl,
  renderableThumbnailStillSourceUrl
} from "../backend/linkMediaRuntime";
import { useAppStore } from "../domain/appStore";
import type {
  GifPickerFailureKind,
  GifPickerState,
  GifQueryKind,
  GifSearchResult
} from "../domain/types";
import { type MessageId, t } from "../i18n/messages";
import { ICON_SIZE } from "../app/uiShared";
import { AnimatedGifImage } from "./AnimatedGifImage";
import { FloatingLayer, floatingPlacementStyle, useFloatingPlacement } from "./floatingLayer";
import { ImeTextField } from "./ImeTextControl";
import { useOutsidePressDismissal } from "./popupDismissal";

const GIF_PICKER_INLINE_SIZE_PX = 360;
const GIF_PICKER_BLOCK_SIZE_PX = 400;
const GIF_PICKER_PAGE_LIMIT = 24;
const GIF_SEARCH_DEBOUNCE_MS = 250;

function gifFailureMessageId(kind: GifPickerFailureKind): MessageId {
  switch (kind) {
    case "missing_api_key":
      return "composer.gifErrorMissingKey";
    case "invalid_api_key":
      return "composer.gifErrorInvalidKey";
    case "rate_limited":
      return "composer.gifErrorRateLimited";
    case "offline_or_unreachable":
    case "timeout":
      return "composer.gifErrorOffline";
    default:
      return "composer.gifErrorGeneric";
  }
}

export interface GifPickerProps {
  /** Override store slice for isolated component tests. */
  gifPickerState?: GifPickerState;
  onQueryGifPicker: (
    kind: GifQueryKind,
    query: string,
    offset: number,
    limit: number
  ) => void | Promise<void>;
  onFetchRemoteGifMedia: (url: string) => void | Promise<void>;
  onSelectGif: (gif: GifSearchResult) => void;
  onOpenSettings?: () => void;
  onClose: () => void;
  anchorRef?: RefObject<HTMLElement | null>;
  placement?: "above" | "below";
  align?: "start" | "end";
}

function GifPickerTile({
  item,
  onFetchRemoteGifMedia,
  onSelect
}: {
  item: GifSearchResult;
  onFetchRemoteGifMedia: (url: string) => void | Promise<void>;
  onSelect: (gif: GifSearchResult) => void;
}) {
  const mediaState = useAppStore(
    (store) => store.snapshot?.state.domain.gif_picker?.media_cache?.[item.preview_url]
  );
  const requestedUrlRef = useRef<string | null>(null);

  useEffect(() => {
    if (mediaState !== undefined) {
      return;
    }
    if (requestedUrlRef.current === item.preview_url) {
      return;
    }
    requestedUrlRef.current = item.preview_url;
    void onFetchRemoteGifMedia(item.preview_url);
  }, [item.preview_url, mediaState, onFetchRemoteGifMedia]);

  const previewSrc =
    mediaState?.kind === "ready"
      ? renderableThumbnailSourceUrl(mediaState.source_ref)
      : null;
  const previewStillSrc =
    mediaState?.kind === "ready"
      ? renderableThumbnailStillSourceUrl(mediaState.source_ref)
      : null;
  const accessibleTitle = item.title.trim() || item.id;

  return (
    <button
      type="button"
      className="gif-picker-item"
      data-gif-id={item.id}
      aria-label={t("composer.gifSelect", { title: accessibleTitle })}
      onClick={() => onSelect(item)}
    >
      {previewSrc ? (
        <AnimatedGifImage
          className="gif-picker-image"
          src={previewSrc}
          stillSrc={previewStillSrc}
          alt={accessibleTitle}
          width={item.preview_width || undefined}
          height={item.preview_height || undefined}
          byteSize={mediaState?.kind === "ready" ? mediaState.byte_count : null}
        />
      ) : (
        <span className="gif-picker-placeholder" aria-hidden="true">
          {t("timeline.gifRemoteLabel")}
        </span>
      )}
    </button>
  );
}

/**
 * Opt-in composer GIF picker popover (#2202).
 *
 * Thin renderer over Rust-owned `domain.gif_picker` state: never performs
 * network requests itself and never accesses the provider API key.
 */
export function GifPicker({
  gifPickerState,
  onQueryGifPicker,
  onFetchRemoteGifMedia,
  onSelectGif,
  onOpenSettings,
  onClose,
  anchorRef,
  placement = "above",
  align = "start"
}: GifPickerProps) {
  const storeGifPicker = useAppStore((store) => store.snapshot?.state.domain.gif_picker);
  const state: GifPickerState = gifPickerState ??
    storeGifPicker ?? {
      api_key_configured: false,
      key_mutation: { kind: "idle" },
      search: { kind: "idle" },
      media_cache: {}
    };

  const [query, setQuery] = useState("");
  const panelRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const hasTriggeredInitialQueryRef = useRef(false);
  // The query string that produced the currently displayed ready page. Load
  // more must use that query, not an input changed during the debounce window.
  const displayedSearchQueryRef = useRef("");
  const pendingFreshQueryRef = useRef<{ query: string; kind: GifQueryKind } | null>(null);
  const initialSearchRequestId = state.search.kind === "idle" ? null : state.search.request_id;
  const observedSearchRequestIdRef = useRef<number | null>(initialSearchRequestId);

  const resolvedPlacement = useFloatingPlacement({
    align,
    anchorRef,
    blockSize: GIF_PICKER_BLOCK_SIZE_PX,
    comfortableBlockSize: 260,
    inlineSize: GIF_PICKER_INLINE_SIZE_PX,
    placement,
    shrinkToAnchor: false
  });

  useOutsidePressDismissal({
    open: true,
    kind: "gif-picker",
    contentRef: panelRef,
    triggerRef: anchorRef,
    onDismiss: onClose
  });

  useEffect(() => {
    searchRef.current?.focus();
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.isComposing && event.keyCode !== 229) {
        event.preventDefault();
        onClose();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [onClose]);

  useEffect(() => {
    if (!state.api_key_configured) {
      return;
    }
    const trimmed = query.trim();
    if (!trimmed) {
      if (!hasTriggeredInitialQueryRef.current) {
        hasTriggeredInitialQueryRef.current = true;
        void onQueryGifPicker("trending", "", 0, GIF_PICKER_PAGE_LIMIT);
        return;
      }
      pendingFreshQueryRef.current = { query: "", kind: "trending" };
      const timer = window.setTimeout(() => {
        void onQueryGifPicker("trending", "", 0, GIF_PICKER_PAGE_LIMIT);
      }, GIF_SEARCH_DEBOUNCE_MS);
      return () => window.clearTimeout(timer);
    }
    hasTriggeredInitialQueryRef.current = true;
    pendingFreshQueryRef.current = { query: trimmed, kind: "search" };
    const timer = window.setTimeout(() => {
      void onQueryGifPicker("search", trimmed, 0, GIF_PICKER_PAGE_LIMIT);
    }, GIF_SEARCH_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [query, state.api_key_configured, onQueryGifPicker]);

  const searchRequestId = state.search.kind === "idle" ? null : state.search.request_id;
  useEffect(() => {
    if (searchRequestId === null) {
      return;
    }
    if (observedSearchRequestIdRef.current === searchRequestId) {
      return;
    }
    observedSearchRequestIdRef.current = searchRequestId;
    const pending = pendingFreshQueryRef.current;
    if (pending !== null) {
      displayedSearchQueryRef.current = pending.query;
      pendingFreshQueryRef.current = null;
    }
  }, [searchRequestId]);

  const panelStyle = resolvedPlacement
    ? floatingPlacementStyle(resolvedPlacement)
    : undefined;

  const trimmedQuery = query.trim();
  const activeKind: GifQueryKind = trimmedQuery ? "search" : "trending";

  const handleRetry = () => {
    void onQueryGifPicker(activeKind, trimmedQuery, 0, GIF_PICKER_PAGE_LIMIT);
  };

  const handleLoadMore = () => {
    if (state.search.kind !== "ready" || !state.search.has_more) {
      return;
    }
    // Ignore pagination while a changed query is waiting for its debounce or
    // its fresh Rust request; the old ready page's offset no longer matches.
    if (pendingFreshQueryRef.current !== null) {
      return;
    }
    if (
      state.search.query_kind !== activeKind ||
      displayedSearchQueryRef.current !== trimmedQuery
    ) {
      return;
    }
    void onQueryGifPicker(
      state.search.query_kind,
      displayedSearchQueryRef.current,
      state.search.next_offset,
      GIF_PICKER_PAGE_LIMIT
    );
  };

  const showMissingKey =
    !state.api_key_configured ||
    (state.search.kind === "failed" && state.search.failure_kind === "missing_api_key");

  return (
    <FloatingLayer>
      <div
        ref={panelRef}
        className="gif-picker"
        role="dialog"
        aria-label={t("composer.gifPicker")}
        data-testid="gif-picker-dialog"
        style={panelStyle}
      >
        <div className="gif-picker-header">
          <div className="gif-picker-search">
            <Search size={ICON_SIZE.compact} aria-hidden="true" />
            <ImeTextField
              ref={searchRef}
              className="gif-picker-search-input"
              aria-label={t("composer.gifSearch")}
              placeholder={t("composer.gifSearch")}
              data-testid="gif-picker-search-input"
              value={query}
              onChange={(event) => setQuery(event.currentTarget.value)}
            />
          </div>
          <button
            type="button"
            className="icon-button gif-picker-close"
            aria-label={t("action.close")}
            onClick={onClose}
          >
            <X size={ICON_SIZE.compact} aria-hidden="true" />
          </button>
        </div>

        <div
          className="gif-picker-body"
          role="region"
          aria-label={t("composer.gifPicker")}
        >
          {showMissingKey ? (
            <div className="gif-picker-state" data-testid="gif-picker-missing-key">
              <p className="gif-picker-state-message">
                {t("composer.gifErrorMissingKey")}
              </p>
              {onOpenSettings ? (
                <button
                  type="button"
                  className="gif-picker-action-button"
                  onClick={() => {
                    onClose();
                    onOpenSettings();
                  }}
                >
                  <Settings size={ICON_SIZE.compact} aria-hidden="true" />
                  <span>{t("composer.gifErrorOpenSettings")}</span>
                </button>
              ) : null}
            </div>
          ) : state.search.kind === "loading" ? (
            <div className="gif-picker-state" role="status" data-testid="gif-picker-loading">
              <p className="gif-picker-state-message">{t("composer.gifLoading")}</p>
            </div>
          ) : state.search.kind === "failed" ? (
            <div className="gif-picker-state" role="alert" data-testid="gif-picker-error">
              <p className="gif-picker-state-message">
                {t(gifFailureMessageId(state.search.failure_kind))}
              </p>
              <div className="gif-picker-state-actions">
                {state.search.failure_kind === "invalid_api_key" && onOpenSettings ? (
                  <button
                    type="button"
                    className="gif-picker-action-button"
                    onClick={() => {
                      onClose();
                      onOpenSettings();
                    }}
                  >
                    <Settings size={ICON_SIZE.compact} aria-hidden="true" />
                    <span>{t("composer.gifErrorOpenSettings")}</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    className="gif-picker-action-button"
                    onClick={handleRetry}
                  >
                    <RefreshCw size={ICON_SIZE.compact} aria-hidden="true" />
                    <span>{t("composer.gifRetry")}</span>
                  </button>
                )}
              </div>
            </div>
          ) : state.search.kind === "ready" || state.search.kind === "loading_more" ? (
            state.search.results.length === 0 ? (
              <div className="gif-picker-state" data-testid="gif-picker-empty">
                <p className="gif-picker-state-message">{t("composer.gifNoResults")}</p>
              </div>
            ) : (
              <>
                {state.search.query_kind === "trending" ? (
                  <p className="gif-picker-section-title">{t("composer.gifTrending")}</p>
                ) : null}
                <div className="gif-picker-grid" data-testid="gif-picker-grid">
                  {state.search.results.map((item) => (
                    <GifPickerTile
                      key={item.id}
                      item={item}
                      onFetchRemoteGifMedia={onFetchRemoteGifMedia}
                      onSelect={(gif) => {
                        onSelectGif(gif);
                        onClose();
                      }}
                    />
                  ))}
                </div>
                {state.search.kind === "ready" && state.search.has_more ? (
                  <div className="gif-picker-load-more">
                    <button
                      type="button"
                      className="gif-picker-action-button"
                      onClick={handleLoadMore}
                    >
                      {t("composer.gifLoadMore")}
                    </button>
                  </div>
                ) : state.search.kind === "loading_more" ? (
                  <div className="gif-picker-load-more" role="status">
                    <span className="gif-picker-state-message">
                      {t("composer.gifLoading")}
                    </span>
                  </div>
                ) : null}
              </>
            )
          ) : (
            <div className="gif-picker-state" role="status">
              <p className="gif-picker-state-message">{t("composer.gifLoading")}</p>
            </div>
          )}
        </div>

        <div className="gif-picker-footer">
          <span className="gif-picker-attribution">
            {t("composer.gifPoweredByGiphy")}
          </span>
        </div>
      </div>
    </FloatingLayer>
  );
}
