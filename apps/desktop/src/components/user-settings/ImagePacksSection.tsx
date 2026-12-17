import { Copy, Download, Plus, RefreshCw, Trash2, Upload } from "lucide-react";
import { type ChangeEvent, type FormEvent, useMemo, useState } from "react";

import type {
  ImagePack,
  ImagePackImageSource,
  ImagePackScope,
  ImagePacksFailureKind,
  ImagePacksState,
  ImagePackUsage,
  RoomSummary
} from "../../domain/types";
import { t, type MessageId } from "../../i18n/messages";
import { CustomEmojiImage, packDisplayLabel, packScopeId } from "../CustomEmojiImage";
import { ImeSafeForm, ImeTextArea, ImeTextField } from "../ImeTextControl";
import { writeClipboardText } from "../timeline/TimelineMessageBody";

export interface ImagePacksSectionProps {
  imagePacks: ImagePacksState;
  rooms: RoomSummary[];
  exportedPack: { scope: ImagePackScope; json: string } | null;
  onRefresh: (roomId?: string | null) => Promise<void> | void;
  onLoadRoomPacks: (roomId: string) => Promise<void> | void;
  onCreatePack: (
    scope: ImagePackScope,
    displayName: string,
    attribution: string | null,
    usage: ImagePackUsage[]
  ) => Promise<void> | void;
  onDeletePack: (scope: ImagePackScope) => Promise<void> | void;
  onAddImage: (
    scope: ImagePackScope,
    shortcode: string,
    body: string | null,
    usage: ImagePackUsage[],
    source: ImagePackImageSource
  ) => Promise<void> | void;
  onRemoveImage: (scope: ImagePackScope, shortcode: string) => Promise<void> | void;
  onSetShortcode: (
    scope: ImagePackScope,
    oldShortcode: string,
    newShortcode: string
  ) => Promise<void> | void;
  onImportPack: (
    scope: ImagePackScope,
    json: string,
    replace: boolean
  ) => Promise<void> | void;
  onExportPack: (scope: ImagePackScope) => Promise<void> | void;
}

const MAX_IMAGE_PACK_UPLOAD_BYTES = 2 * 1024 * 1024;

function failureMessageId(kind: ImagePacksFailureKind): MessageId {
  switch (kind) {
    case "invalidShortcode":
      return "imagePacks.errorInvalidShortcode";
    case "shortcodeAlreadyExists":
      return "imagePacks.errorDuplicateShortcode";
    case "invalidMxcUri":
      return "imagePacks.errorInvalidMxc";
    case "invalidImportJson":
      return "imagePacks.errorInvalidJson";
    case "invalidImage":
      return "imagePacks.errorInvalidImage";
    case "packAlreadyExists":
      return "imagePacks.errorPackAlreadyExists";
    case "packNotFound":
    case "imageNotFound":
      return "imagePacks.errorNotFound";
    case "forbidden":
      return "imagePacks.errorForbidden";
    case "network":
      return "imagePacks.errorNetwork";
    default:
      return "imagePacks.errorGeneric";
  }
}

export function ImagePacksSection({
  imagePacks,
  rooms,
  exportedPack,
  onRefresh,
  onLoadRoomPacks,
  onCreatePack,
  onDeletePack,
  onAddImage,
  onRemoveImage,
  onSetShortcode,
  onImportPack,
  onExportPack
}: ImagePacksSectionProps) {
  const [scopeKind, setScopeKind] = useState<"account" | "room">("account");
  const [selectedRoomId, setSelectedRoomId] = useState<string>(() => rooms[0]?.room_id ?? "");
  const [stateKey, setStateKey] = useState("");
  const [packName, setPackName] = useState("");
  const [packEmoticon, setPackEmoticon] = useState(true);
  const [packSticker, setPackSticker] = useState(true);

  const [shortcode, setShortcode] = useState("");
  const [imageBody, setImageBody] = useState("");
  const [imageMxc, setImageMxc] = useState("");
  const [imageEmoticon, setImageEmoticon] = useState(true);
  const [imageSticker, setImageSticker] = useState(true);
  const [pendingUpload, setPendingUpload] = useState<{
    filename: string;
    mimeType: string;
    bytes: number[];
  } | null>(null);
  const [uploadValidationError, setUploadValidationError] = useState<MessageId | null>(null);

  const [renameDrafts, setRenameDrafts] = useState<Record<string, string>>({});
  const [importJson, setImportJson] = useState("");
  const [importReplace, setImportReplace] = useState(false);

  const effectiveRoomId = selectedRoomId || rooms[0]?.room_id || "";
  const activeScope: ImagePackScope = useMemo(
    () =>
      scopeKind === "account"
        ? { kind: "account" }
        : { kind: "room", room_id: effectiveRoomId, state_key: stateKey.trim() },
    [effectiveRoomId, scopeKind, stateKey]
  );

  const visiblePacks: ImagePack[] = useMemo(() => {
    const list: ImagePack[] = [];
    if (imagePacks.account_pack) {
      list.push(imagePacks.account_pack);
    }
    for (const packs of Object.values(imagePacks.room_packs)) {
      list.push(...packs);
    }
    return list;
  }, [imagePacks.account_pack, imagePacks.room_packs]);

  const isWorking =
    imagePacks.load.kind === "loading" || imagePacks.operation.kind === "working";

  function buildUsage(emoticon: boolean, sticker: boolean): ImagePackUsage[] {
    const usage: ImagePackUsage[] = [];
    if (emoticon) usage.push("emoticon");
    if (sticker) usage.push("sticker");
    return usage;
  }

  async function handleFileSelect(event: ChangeEvent<HTMLInputElement>) {
    const file = event.currentTarget.files?.[0];
    if (!file) {
      setPendingUpload(null);
      setUploadValidationError(null);
      return;
    }
    const mimeType = file.type.trim().toLowerCase();
    if (
      file.size === 0 ||
      file.size > MAX_IMAGE_PACK_UPLOAD_BYTES ||
      (mimeType.length > 0 && !mimeType.startsWith("image/"))
    ) {
      setPendingUpload(null);
      setUploadValidationError("imagePacks.errorInvalidImage");
      event.currentTarget.value = "";
      return;
    }
    setUploadValidationError(null);
    const buffer = await file.arrayBuffer();
    if (buffer.byteLength === 0 || buffer.byteLength > MAX_IMAGE_PACK_UPLOAD_BYTES) {
      setPendingUpload(null);
      setUploadValidationError("imagePacks.errorInvalidImage");
      return;
    }
    setPendingUpload({
      filename: file.name,
      mimeType: mimeType || "image/png",
      bytes: Array.from(new Uint8Array(buffer))
    });
  }

  async function handleCreatePack(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (scopeKind === "room" && !effectiveRoomId) {
      return;
    }
    const name = packName.trim() || t("emoji.customPackPersonal");
    await onCreatePack(activeScope, name, null, buildUsage(packEmoticon, packSticker));
    setPackName("");
  }

  async function handleAddImage(event: FormEvent<HTMLFormElement>, targetScope: ImagePackScope) {
    event.preventDefault();
    const trimmedCode = shortcode.trim();
    if (!trimmedCode) {
      return;
    }
    let source: ImagePackImageSource | null = null;
    if (pendingUpload) {
      source = {
        kind: "upload",
        filename: pendingUpload.filename,
        mime_type: pendingUpload.mimeType,
        bytes: pendingUpload.bytes
      };
    } else if (imageMxc.trim()) {
      source = {
        kind: "mxc",
        url: imageMxc.trim()
      };
    }
    if (!source) {
      return;
    }
    await onAddImage(
      targetScope,
      trimmedCode,
      imageBody.trim() || null,
      buildUsage(imageEmoticon, imageSticker),
      source
    );
    setShortcode("");
    setImageBody("");
    setImageMxc("");
    setPendingUpload(null);
  }

  async function handleImportPack(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!importJson.trim() || (scopeKind === "room" && !effectiveRoomId)) {
      return;
    }
    await onImportPack(activeScope, importJson, importReplace);
  }

  return (
    <section
      id="settings-image-packs"
      className="settings-section image-packs-settings"
      aria-label={t("imagePacks.title")}
    >
      <div className="settings-section-heading">
        <div>
          <h3>{t("imagePacks.title")}</h3>
          <p>{t("imagePacks.description")}</p>
        </div>
        <button
          type="button"
          className="dialog-button"
          disabled={isWorking}
          onClick={() =>
            void onRefresh(scopeKind === "room" && effectiveRoomId ? effectiveRoomId : null)
          }
        >
          <RefreshCw size={14} aria-hidden="true" />
          <span>{t("imagePacks.refresh")}</span>
        </button>
      </div>

      {imagePacks.load.kind === "loading" ? (
        <p className="settings-hint" role="status">
          {t("imagePacks.loading")}
        </p>
      ) : null}
      {imagePacks.load.kind === "failed" ? (
        <p className="settings-hint error" role="alert">
          {t("imagePacks.loadFailed")}
        </p>
      ) : null}
      {imagePacks.operation.kind === "working" ? (
        <p className="settings-hint" role="status">
          {t("imagePacks.working")}
        </p>
      ) : null}
      {imagePacks.operation.kind === "succeeded" ? (
        <p className="settings-hint success" role="status">
          {t("imagePacks.saved")}
        </p>
      ) : null}
      {imagePacks.operation.kind === "failed" ? (
        <p className="settings-hint error" role="alert">
          {t(failureMessageId(imagePacks.operation.failure_kind))}
        </p>
      ) : null}
      {uploadValidationError ? (
        <p className="settings-hint error" role="alert">
          {t(uploadValidationError)}
        </p>
      ) : null}

      <div className="image-packs-scope-bar">
        <label className="image-packs-field">
          <span>{t("imagePacks.scopeLabel")}</span>
          <select
            aria-label={t("imagePacks.scopeLabel")}
            value={scopeKind}
            onChange={(event) => {
              const next = event.currentTarget.value === "room" ? "room" : "account";
              setScopeKind(next);
              if (next === "room" && effectiveRoomId) {
                void onLoadRoomPacks(effectiveRoomId);
              }
            }}
          >
            <option value="account">{t("imagePacks.scopeAccount")}</option>
            <option value="room" disabled={rooms.length === 0}>
              {t("imagePacks.scopeRoom")}
            </option>
          </select>
        </label>

        {scopeKind === "room" && rooms.length > 0 ? (
          <>
            <label className="image-packs-field">
              <span>{t("imagePacks.roomSelectLabel")}</span>
              <select
                aria-label={t("imagePacks.roomSelectLabel")}
                value={effectiveRoomId}
                onChange={(event) => {
                  const nextRoom = event.currentTarget.value;
                  setSelectedRoomId(nextRoom);
                  void onLoadRoomPacks(nextRoom);
                }}
              >
                {rooms.map((room) => (
                  <option key={room.room_id} value={room.room_id}>
                    {room.display_label || room.display_name || room.room_id}
                  </option>
                ))}
              </select>
            </label>
            <label className="image-packs-field">
              <span>{t("imagePacks.stateKeyLabel")}</span>
              <ImeTextField
                aria-label={t("imagePacks.stateKeyLabel")}
                placeholder={t("imagePacks.stateKeyPlaceholder")}
                value={stateKey}
                onChange={(event) => setStateKey(event.currentTarget.value)}
              />
            </label>
          </>
        ) : null}
      </div>

      <ImeSafeForm className="image-packs-form" onSubmit={(event) => void handleCreatePack(event)}>
        <h4>{t("imagePacks.createTitle")}</h4>
        <div className="image-packs-form-row">
          <label className="image-packs-field">
            <span>{t("imagePacks.displayNameLabel")}</span>
            <ImeTextField
              aria-label={t("imagePacks.displayNameLabel")}
              placeholder={t("imagePacks.displayNamePlaceholder")}
              value={packName}
              onChange={(event) => setPackName(event.currentTarget.value)}
            />
          </label>
          <label className="image-packs-checkbox">
            <input
              type="checkbox"
              checked={packEmoticon}
              onChange={(event) => setPackEmoticon(event.currentTarget.checked)}
            />
            <span>{t("imagePacks.usageEmoticon")}</span>
          </label>
          <label className="image-packs-checkbox">
            <input
              type="checkbox"
              checked={packSticker}
              onChange={(event) => setPackSticker(event.currentTarget.checked)}
            />
            <span>{t("imagePacks.usageSticker")}</span>
          </label>
          <button
            type="submit"
            className="dialog-button is-primary"
            disabled={isWorking || (scopeKind === "room" && !effectiveRoomId)}
          >
            <Plus size={14} aria-hidden="true" />
            <span>{t("imagePacks.createButton")}</span>
          </button>
        </div>
      </ImeSafeForm>

      <ImeSafeForm
        className="image-packs-form"
        onSubmit={(event) => void handleAddImage(event, activeScope)}
      >
        <h4>{t("imagePacks.addImageTitle")}</h4>
        <div className="image-packs-form-row">
          <label className="image-packs-field">
            <span>{t("imagePacks.shortcodeLabel")}</span>
            <ImeTextField
              aria-label={t("imagePacks.shortcodeLabel")}
              placeholder={t("imagePacks.shortcodePlaceholder")}
              value={shortcode}
              onChange={(event) => setShortcode(event.currentTarget.value)}
            />
          </label>
          <label className="image-packs-field">
            <span>{t("imagePacks.bodyLabel")}</span>
            <ImeTextField
              aria-label={t("imagePacks.bodyLabel")}
              placeholder={t("imagePacks.bodyPlaceholder")}
              value={imageBody}
              onChange={(event) => setImageBody(event.currentTarget.value)}
            />
          </label>
          <label className="image-packs-field">
            <span>{t("imagePacks.imageFileLabel")}</span>
            <input
              type="file"
              accept="image/*"
              aria-label={t("imagePacks.imageFileLabel")}
              onChange={(event) => void handleFileSelect(event)}
            />
          </label>
          <label className="image-packs-field">
            <span>{t("imagePacks.imageMxcLabel")}</span>
            <ImeTextField
              aria-label={t("imagePacks.imageMxcLabel")}
              placeholder={t("imagePacks.imageMxcPlaceholder")}
              value={imageMxc}
              onChange={(event) => setImageMxc(event.currentTarget.value)}
            />
          </label>
          <label className="image-packs-checkbox">
            <input
              type="checkbox"
              checked={imageEmoticon}
              onChange={(event) => setImageEmoticon(event.currentTarget.checked)}
            />
            <span>{t("imagePacks.usageEmoticon")}</span>
          </label>
          <label className="image-packs-checkbox">
            <input
              type="checkbox"
              checked={imageSticker}
              onChange={(event) => setImageSticker(event.currentTarget.checked)}
            />
            <span>{t("imagePacks.usageSticker")}</span>
          </label>
          <button
            type="submit"
            className="dialog-button is-primary"
            disabled={isWorking || !shortcode.trim() || (!pendingUpload && !imageMxc.trim())}
          >
            <Upload size={14} aria-hidden="true" />
            <span>{t("imagePacks.addImageButton")}</span>
          </button>
        </div>
      </ImeSafeForm>

      {visiblePacks.length === 0 ? (
        <p className="settings-hint">{t("imagePacks.empty")}</p>
      ) : (
        <div className="image-packs-list">
          {visiblePacks.map((pack) => {
            const id = packScopeId(pack);
            const entries = Object.entries(pack.images);
            return (
              <div key={id} className="image-pack-card" data-pack-id={id}>
                <div className="image-pack-card-header">
                  <div>
                    <strong>{packDisplayLabel(pack)}</strong>
                    <span className="image-pack-scope-badge">
                      {pack.scope.kind === "account"
                        ? t("imagePacks.scopeAccount")
                        : t("imagePacks.scopeRoom")}
                    </span>
                  </div>
                  <div className="image-pack-card-actions">
                    <button
                      type="button"
                      className="dialog-button"
                      disabled={isWorking}
                      onClick={() => void onExportPack(pack.scope)}
                    >
                      <Download size={14} aria-hidden="true" />
                      <span>{t("imagePacks.exportPack")}</span>
                    </button>
                    <button
                      type="button"
                      className="dialog-button danger"
                      disabled={isWorking}
                      onClick={() => void onDeletePack(pack.scope)}
                    >
                      <Trash2 size={14} aria-hidden="true" />
                      <span>{t("imagePacks.deletePack")}</span>
                    </button>
                  </div>
                </div>

                {entries.length === 0 ? (
                  <p className="settings-hint">{t("imagePacks.packEmpty")}</p>
                ) : (
                  <ul className="image-pack-items">
                    {entries.map(([code, image]) => {
                      const draftKey = `${id}:${code}`;
                      const draftValue = renameDrafts[draftKey] ?? "";
                      return (
                        <li
                          key={draftKey}
                          className="image-pack-item"
                          data-image-shortcode={code}
                        >
                          <CustomEmojiImage
                            mxcUri={image.url}
                            alt={image.body || code}
                            title={`:${code}:`}
                            className="image-pack-item-thumb"
                          />
                          <div className="image-pack-item-meta">
                            <span className="image-pack-item-code">:{code}:</span>
                            {image.body ? (
                              <span className="image-pack-item-body">{image.body}</span>
                            ) : null}
                          </div>
                          <div className="image-pack-item-actions">
                            <ImeTextField
                              className="image-pack-rename-input"
                              aria-label={`${t("imagePacks.renameShortcodeLabel")} (${code})`}
                              placeholder={t("imagePacks.renameShortcodeLabel")}
                              value={draftValue}
                              onChange={(event) => {
                                const value = event.currentTarget.value;
                                setRenameDrafts((current) => ({ ...current, [draftKey]: value }));
                              }}
                            />
                            <button
                              type="button"
                              className="dialog-button"
                              disabled={isWorking || !draftValue.trim()}
                              onClick={() => {
                                const nextCode = draftValue.trim();
                                if (!nextCode) return;
                                void onSetShortcode(pack.scope, code, nextCode);
                                setRenameDrafts((current) => {
                                  const next = { ...current };
                                  delete next[draftKey];
                                  return next;
                                });
                              }}
                            >
                              {t("imagePacks.renameShortcodeButton")}
                            </button>
                            <button
                              type="button"
                              className="dialog-button danger"
                              aria-label={`${t("imagePacks.removeImage")} (${code})`}
                              disabled={isWorking}
                              onClick={() => void onRemoveImage(pack.scope, code)}
                            >
                              <Trash2 size={14} aria-hidden="true" />
                            </button>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            );
          })}
        </div>
      )}

      {exportedPack ? (
        <div className="image-packs-exported" data-exported-pack-json="true">
          <div className="image-packs-exported-header">
            <h4>{t("imagePacks.exportedTitle")}</h4>
            <button
              type="button"
              className="dialog-button"
              onClick={() => void writeClipboardText(exportedPack.json).catch(() => undefined)}
            >
              <Copy size={14} aria-hidden="true" />
              <span>{t("imagePacks.copyExported")}</span>
            </button>
          </div>
          <pre className="image-packs-exported-json">{exportedPack.json}</pre>
        </div>
      ) : null}

      <ImeSafeForm
        className="image-packs-form"
        onSubmit={(event) => void handleImportPack(event)}
      >
        <h4>{t("imagePacks.importTitle")}</h4>
        <label className="image-packs-field">
          <span>{t("imagePacks.importJsonLabel")}</span>
          <ImeTextArea
            aria-label={t("imagePacks.importJsonLabel")}
            placeholder={t("imagePacks.importJsonPlaceholder")}
            rows={4}
            value={importJson}
            onChange={(event) => setImportJson(event.currentTarget.value)}
          />
        </label>
        <div className="image-packs-form-row">
          <label className="image-packs-checkbox">
            <input
              type="checkbox"
              checked={importReplace}
              onChange={(event) => setImportReplace(event.currentTarget.checked)}
            />
            <span>{t("imagePacks.importReplace")}</span>
          </label>
          <button
            type="submit"
            className="dialog-button"
            disabled={isWorking || !importJson.trim() || (scopeKind === "room" && !effectiveRoomId)}
          >
            <span>{t("imagePacks.importButton")}</span>
          </button>
        </div>
      </ImeSafeForm>
    </section>
  );
}
