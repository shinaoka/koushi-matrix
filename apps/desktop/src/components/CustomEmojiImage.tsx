import { createContext, useContext, useEffect, useRef } from "react";

import { renderableThumbnailSourceUrl } from "../backend/linkMediaRuntime";
import { useAppStore } from "../domain/appStore";
import type {
  AvatarThumbnailState,
  ImagePack,
  ImagePackImage,
  ImagePackImageInfo,
  ImagePackImageSource,
  ImagePackScope,
  ImagePacksState,
  ImagePackUsage,
  ResolvedCustomEmoji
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

/**
 * Pure display mirror of Rust's `effective_image_usage`: when an image carries
 * explicit usage flags those win, otherwise pack-level usage applies, and an
 * empty list on both defaults to both emoticon and sticker per MSC2545.
 */
export function packImageSupportsUsage(
  pack: ImagePack,
  image: ImagePackImage,
  usage: ImagePackUsage
): boolean {
  if (image.usage && image.usage.length > 0) {
    return image.usage.includes(usage);
  }
  if (pack.pack.usage && pack.pack.usage.length > 0) {
    return pack.pack.usage.includes(usage);
  }
  return true;
}

export function packDisplayLabel(pack: ImagePack): string {
  const trimmed = pack.pack.display_name?.trim();
  if (trimmed) {
    return trimmed;
  }
  if (pack.scope.kind === "account") {
    return t("emoji.customPackPersonal");
  }
  return pack.scope.state_key.trim() || t("emoji.customPackRoom");
}

export function packScopeId(pack: ImagePack): string {
  if (pack.scope.kind === "account") {
    return "account";
  }
  return `room:${pack.scope.room_id}:${pack.scope.state_key}`;
}

export function collectPacksForRoom(
  imagePacks: ImagePacksState | undefined,
  roomId?: string | null
): ImagePack[] {
  if (!imagePacks) {
    return [];
  }
  const packs: ImagePack[] = [];
  if (roomId && imagePacks.room_packs[roomId]) {
    packs.push(...imagePacks.room_packs[roomId]);
  }
  if (imagePacks.account_pack) {
    packs.push(imagePacks.account_pack);
  }
  return packs;
}

export function collectCustomPackSections(
  imagePacks: ImagePacksState | undefined,
  usage: ImagePackUsage,
  roomId?: string | null
): CustomPackSection[] {
  const packs = collectPacksForRoom(imagePacks, roomId);
  const sections: CustomPackSection[] = [];
  for (const pack of packs) {
    const items: CustomPackEntry[] = [];
    for (const [shortcode, image] of Object.entries(pack.images)) {
      if (!packImageSupportsUsage(pack, image, usage)) {
        continue;
      }
      items.push({
        shortcode,
        body: image.body?.trim() || shortcode,
        url: image.url,
        info: image.info
      });
    }
    if (items.length > 0) {
      sections.push({
        id: packScopeId(pack),
        label: packDisplayLabel(pack),
        scopeKind: pack.scope.kind,
        items
      });
    }
  }
  return sections;
}

export function findCustomEmojiByMxc(
  imagePacks: ImagePacksState | undefined,
  mxcUri: string,
  roomId?: string | null
): { shortcode: string; body: string } | null {
  if (!imagePacks) {
    return null;
  }
  const orderedPacks: ImagePack[] = [];
  if (roomId && imagePacks.room_packs[roomId]) {
    orderedPacks.push(...imagePacks.room_packs[roomId]);
  }
  if (imagePacks.account_pack) {
    orderedPacks.push(imagePacks.account_pack);
  }
  for (const [otherRoomId, packs] of Object.entries(imagePacks.room_packs)) {
    if (otherRoomId !== roomId) {
      orderedPacks.push(...packs);
    }
  }
  for (const pack of orderedPacks) {
    for (const [shortcode, image] of Object.entries(pack.images)) {
      if (image.url === mxcUri) {
        return { shortcode, body: image.body?.trim() || shortcode };
      }
    }
  }
  return null;
}

/**
 * Renders a Rust-cached image-pack thumbnail for an `mxc://` URI, requesting it
 * on demand through `ImagePacksRuntimeContext` when not yet cached.
 */
export function CustomEmojiImage({
  mxcUri,
  alt,
  title,
  className,
  thumbnailOverride,
  dataMxEmoticon,
  dataCustomEmojiMxc
}: {
  mxcUri: string;
  alt: string;
  title?: string;
  className?: string;
  thumbnailOverride?: AvatarThumbnailState;
  dataMxEmoticon?: boolean;
  dataCustomEmojiMxc?: boolean;
}) {
  const { requestThumbnail } = useImagePacksRuntime();
  const storeThumb = useAppStore(
    (state) => state.snapshot?.state.domain.image_packs?.thumbnails?.[mxcUri]
  );
  const thumbnail = thumbnailOverride ?? storeThumb;
  const requestedRef = useRef<string | null>(null);

  useEffect(() => {
    if (!mxcUri.startsWith("mxc://")) {
      return;
    }
    if (
      thumbnail &&
      (thumbnail.kind === "ready" || thumbnail.kind === "loading" || thumbnail.kind === "failed")
    ) {
      return;
    }
    if (requestedRef.current === mxcUri) {
      return;
    }
    requestedRef.current = mxcUri;
    requestThumbnail(mxcUri);
  }, [mxcUri, requestThumbnail, thumbnail]);

  const sourceUrl =
    thumbnail?.kind === "ready"
      ? renderableThumbnailSourceUrl(thumbnail.source_ref)
      : null;

  if (sourceUrl) {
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
