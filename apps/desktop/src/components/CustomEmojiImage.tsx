import { createContext, useContext, useEffect, useRef, useState } from "react";

import { renderableThumbnailSourceUrl } from "../backend/linkMediaRuntime";
import { useAppStore } from "../domain/appStore";
import type {
  AvatarThumbnailState,
  ImagePack,
  ImagePackImageInfo,
  ImagePackImageSource,
  ImagePackScope,
  ImagePacksState,
  ImagePackUsage,
  ResolvedCustomEmoji,
  ResolvedRoomImagePacks,
  TimelineMediaDownloadState
} from "../domain/types";
import { t } from "../i18n/messages";

export interface StickerSelection {
  shortcode: string;
  body: string;
  url: string;
  info?: ImagePackImageInfo;
}

export interface CustomPackEntry {
  shortcode: string;
  body: string;
  url: string;
  info?: ImagePackImageInfo;
}

export interface CustomPackSection {
  id: string;
  label: string;
  scopeKind: "account" | "room";
  items: CustomPackEntry[];
}

export interface ImagePacksRuntimeContextValue {
  requestThumbnail: (mxcUri: string) => void;
  resolveComposerShortcodes?: (
    text: string,
    roomId?: string | null
  ) => Promise<ResolvedCustomEmoji[]>;
  sendSticker?: (
    roomId: string,
    sticker: StickerSelection,
    threadRootEventId?: string | null
  ) => Promise<void>;
  exportedPack?: { scope: ImagePackScope; json: string } | null;
  listImagePacks?: (roomId?: string | null) => Promise<void>;
  loadRoomImagePacks?: (roomId: string) => Promise<void>;
  createImagePack?: (
    scope: ImagePackScope,
    displayName: string,
    attribution: string | null,
    usage: ImagePackUsage[]
  ) => Promise<void>;
  deleteImagePack?: (scope: ImagePackScope) => Promise<void>;
  addImagePackImage?: (
    scope: ImagePackScope,
    shortcode: string,
    body: string | null,
    usage: ImagePackUsage[],
    source: ImagePackImageSource
  ) => Promise<void>;
  removeImagePackImage?: (scope: ImagePackScope, shortcode: string) => Promise<void>;
  setImagePackShortcode?: (
    scope: ImagePackScope,
    oldShortcode: string,
    newShortcode: string
  ) => Promise<void>;
  importImagePack?: (
    scope: ImagePackScope,
    json: string,
    replace: boolean
  ) => Promise<void>;
  exportImagePack?: (scope: ImagePackScope) => Promise<void>;
}

const DEFAULT_RUNTIME: ImagePacksRuntimeContextValue = {
  requestThumbnail: () => undefined
};

export const ImagePacksRuntimeContext =
  createContext<ImagePacksRuntimeContextValue>(DEFAULT_RUNTIME);

export function useImagePacksRuntime(): ImagePacksRuntimeContextValue {
  return useContext(ImagePacksRuntimeContext);
}

function packDisplayLabelFromScope(
  scope: ImagePackScope,
  displayName?: string | null
): string {
  const trimmed = displayName?.trim();
  if (trimmed) {
    return trimmed;
  }
  if (scope.kind === "account") {
    return t("emoji.customPackPersonal");
  }
  return scope.state_key.trim() || t("emoji.customPackRoom");
}

export function packDisplayLabel(pack: ImagePack): string {
  return packDisplayLabelFromScope(pack.scope, pack.pack.display_name);
}

export function packScopeId(pack: ImagePack): string {
  if (pack.scope.kind === "account") {
    return "account";
  }
  return `room:${pack.scope.room_id}:${pack.scope.state_key}`;
}

function resolvedViewForRoom(
  imagePacks: ImagePacksState | undefined,
  roomId?: string | null
): ResolvedRoomImagePacks | null {
  const resolved = imagePacks?.resolved;
  if (!resolved) {
    return null;
  }
  if (roomId && resolved.by_room[roomId]) {
    return resolved.by_room[roomId];
  }
  return resolved.default;
}

/**
 * Projects Rust's pre-resolved picker sections (`imagePacks.resolved`) into
 * localized UI sections. Eligibility (`effective_image_usage`) and pack
 * precedence are owned exclusively by Rust (`koushi_state::resolve_image_packs_view`).
 */
export function collectCustomPackSections(
  imagePacks: ImagePacksState | undefined,
  usage: ImagePackUsage,
  roomId?: string | null
): CustomPackSection[] {
  const resolved = resolvedViewForRoom(imagePacks, roomId);
  if (!resolved) {
    return [];
  }
  const sections =
    usage === "sticker" ? resolved.sticker_sections : resolved.emoticon_sections;
  return sections.map((section) => ({
    id: section.id,
    label: packDisplayLabelFromScope(section.scope, section.display_name),
    scopeKind: section.scope.kind,
    items: section.items
  }));
}

/**
 * Reads Rust's pre-resolved `mxc://` reverse lookup map for `roomId`
 * (room -> account -> other loaded rooms precedence owned by Rust).
 */
export function findCustomEmojiByMxc(
  imagePacks: ImagePacksState | undefined,
  mxcUri: string,
  roomId?: string | null
): { shortcode: string; body: string } | null {
  const resolved = resolvedViewForRoom(imagePacks, roomId);
  return resolved?.mxc_lookup[mxcUri] ?? null;
}

/**
 * Resolves a selected reaction key before the client-side toggle lookup and
 * send. A `:shortcode:` offered by the picker's Rust-resolved
 * `emoticon_sections` becomes its `mxc://` URI, matching the key Rust's
 * `resolve_reaction_key_for_send` sends. Unicode emoji and every other key pass
 * through unchanged. Rust owns pack precedence and eligibility.
 */
export function resolveReactionKeyForSend(
  imagePacks: ImagePacksState | undefined,
  rawKey: string,
  roomId?: string | null
): string {
  const trimmed = rawKey.trim();
  if (trimmed.length < 3 || !trimmed.startsWith(":") || !trimmed.endsWith(":")) {
    return rawKey;
  }
  const shortcode = trimmed.slice(1, -1);
  const resolved = resolvedViewForRoom(imagePacks, roomId);
  if (!resolved || shortcode.length === 0) {
    return rawKey;
  }
  for (const section of resolved.emoticon_sections) {
    const match = section.items.find((item) => item.shortcode === shortcode);
    if (match) {
      return match.url;
    }
  }
  return rawKey;
}

/** Convert a granted display-demand publication into an `AvatarThumbnailState`. */
export function displayMediaToEmojiThumbnail(
  state: TimelineMediaDownloadState | undefined
): AvatarThumbnailState | undefined {
  if (!state) return undefined;
  if (state.kind === "ready") {
    return {
      kind: "ready",
      source_ref: state.source_ref,
      width: state.width,
      height: state.height,
      mime_type: state.mime_type
    };
  }
  if (state.kind === "pending") {
    return { kind: "loading", request_id: 0 };
  }
  if (state.kind === "failed") {
    return { kind: "failed", request_id: 0, kind_detail: "network" } as unknown as AvatarThumbnailState;
  }
  return { kind: "notRequested" };
}

/**
 * Renders a Rust-cached image-pack thumbnail for an `mxc://` URI.
 *
 * When `passive` is true (timeline rows under display-demand ownership, #2605),
 * the component is purely presentational: it never reads the global picker
 * thumbnail store and never issues automatic `requestThumbnail` calls; it
 * attaches an `<img>` only when `thumbnailOverride` carries an accepted Ready
 * publication. Non-row consumers (pickers, composer, settings) pass
 * `passive={false}` (default) with their own explicit lifetime.
 */
export function CustomEmojiImage({
  mxcUri,
  alt,
  title,
  className,
  thumbnailOverride,
  passive = false,
  dataMxEmoticon,
  dataCustomEmojiMxc
}: {
  mxcUri: string;
  alt: string;
  title?: string;
  className?: string;
  thumbnailOverride?: AvatarThumbnailState;
  passive?: boolean;
  dataMxEmoticon?: boolean;
  dataCustomEmojiMxc?: boolean;
}) {
  const { requestThumbnail } = useImagePacksRuntime();
  const storeThumb = useAppStore((state) =>
    passive ? undefined : state.snapshot?.state.domain.image_packs?.thumbnails?.[mxcUri]
  );
  const thumbnail = passive ? thumbnailOverride : (thumbnailOverride ?? storeThumb);
  const requestedRef = useRef<string | null>(null);

  useEffect(() => {
    if (passive) {
      return;
    }
    if (!mxcUri.startsWith("mxc://")) {
      return;
    }
    if (
      thumbnail &&
      (thumbnail.kind === "ready" || thumbnail.kind === "loading" || thumbnail.kind === "failed")
    ) {
      // #2605: Core answered. If the bounded metadata map later evicts this
      // entry while the emoji is still shown, request it once more.
      requestedRef.current = null;
      return;
    }
    if (requestedRef.current === mxcUri) {
      return;
    }
    requestedRef.current = mxcUri;
    requestThumbnail(mxcUri);
  }, [mxcUri, passive, requestThumbnail, thumbnail]);

  const sourceUrl =
    thumbnail?.kind === "ready"
      ? renderableThumbnailSourceUrl(thumbnail.source_ref)
      : null;
  const [failedSourceUrl, setFailedSourceUrl] = useState<string | null>(null);
  const imageDecodeFailed = sourceUrl !== null && failedSourceUrl === sourceUrl;

  useEffect(() => {
    setFailedSourceUrl(null);
  }, [sourceUrl]);

  if (sourceUrl && !imageDecodeFailed) {
    return (
      <img
        className={className}
        src={sourceUrl}
        alt={alt}
        title={title ?? alt}
        loading="lazy"
        data-mx-emoticon={dataMxEmoticon ? "" : undefined}
        data-custom-emoji-mxc={dataCustomEmojiMxc ? mxcUri : undefined}
        data-mxc-uri={mxcUri}
        onError={() => {
          setFailedSourceUrl(sourceUrl);
        }}
      />
    );
  }

  return (
    <span
      className={className ? `${className} is-fallback` : "custom-emoji-fallback"}
      title={title ?? alt}
      role="img"
      aria-label={alt}
      data-mx-emoticon={dataMxEmoticon ? "" : undefined}
      data-custom-emoji-mxc={dataCustomEmojiMxc ? mxcUri : undefined}
      data-mxc-uri={mxcUri}
    >
      {alt}
    </span>
  );
}
