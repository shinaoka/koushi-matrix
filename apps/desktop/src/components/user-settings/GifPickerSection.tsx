import { type FormEvent, useRef, useState } from "react";

import { useAppStore } from "../../domain/appStore";
import type {
  GifContentRating,
  GifPickerState,
  GifProviderKind,
  SettingsPatch,
  SettingsState
} from "../../domain/types";
import { type MessageId, t } from "../../i18n/messages";
import { ImeSafeForm, SecureImeTextField } from "../ImeTextControl";

const RATING_OPTIONS: ReadonlyArray<{
  value: GifContentRating;
  labelId: MessageId;
}> = [
  { value: "g", labelId: "settings.gifPickerRatingG" },
  { value: "pg", labelId: "settings.gifPickerRatingPg" },
  { value: "pg13", labelId: "settings.gifPickerRatingPg13" },
  { value: "r", labelId: "settings.gifPickerRatingR" }
];

export interface GifPickerSectionProps {
  settings: SettingsState;
  /** Override store slice for isolated component tests. */
  gifPickerState?: GifPickerState;
  isSaving: boolean;
  onUpdateSettings: (patch: SettingsPatch) => void;
  onSetGifProviderApiKey: (provider: GifProviderKind, apiKey: string) => void | Promise<void>;
  onClearGifProviderApiKey: (provider: GifProviderKind) => void | Promise<void>;
}

/**
 * App Settings -> Preferences section for the opt-in GIF picker (#2202).
 *
 * The Giphy API key is write-only: read from the `SecureImeTextField` DOM ref
 * on submit, cleared immediately, and never held in React state or snapshots.
 */
export function GifPickerSection({
  settings,
  gifPickerState,
  isSaving,
  onUpdateSettings,
  onSetGifProviderApiKey,
  onClearGifProviderApiKey
}: GifPickerSectionProps) {
  const storeGifPicker = useAppStore((store) => store.snapshot?.state.domain.gif_picker);
  const runtimeState: GifPickerState = gifPickerState ??
    storeGifPicker ?? {
      api_key_configured: false,
      key_mutation: { kind: "idle" },
      search: { kind: "idle" },
      media_cache: {}
    };

  const gifSettings = settings.values.gif_picker;
  const apiKeyRef = useRef<HTMLInputElement>(null);
  const [keyHasInput, setKeyHasInput] = useState(false);

  const keyBusy =
    runtimeState.key_mutation.kind === "saving" ||
    runtimeState.key_mutation.kind === "clearing";

  const handleToggleEnabled = (enabled: boolean) => {
    onUpdateSettings({
      scope: "app",
      gif_picker: {
        ...gifSettings,
        enabled
      }
    });
  };

  const handleSelectRating = (rating: GifContentRating) => {
    onUpdateSettings({
      scope: "app",
      gif_picker: {
        ...gifSettings,
        rating
      }
    });
  };

  const handleSaveApiKey = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const raw = apiKeyRef.current?.value ?? "";
    const trimmed = raw.trim();
    if (apiKeyRef.current) {
      apiKeyRef.current.value = "";
    }
    setKeyHasInput(false);
    if (!trimmed) {
      return;
    }
    void onSetGifProviderApiKey(gifSettings.provider, trimmed);
  };

  const handleClearApiKey = () => {
    if (apiKeyRef.current) {
      apiKeyRef.current.value = "";
    }
    setKeyHasInput(false);
    void onClearGifProviderApiKey(gifSettings.provider);
  };

  return (
    <section
      id="settings-gif-picker"
      className="settings-section"
      aria-label={t("settings.gifPicker")}
      data-testid="settings-gif-picker-section"
    >
      <div className="settings-section-heading">
        <div>
          <h3>{t("settings.gifPicker")}</h3>
          <p>{t("settings.gifPickerDescription")}</p>
        </div>
        {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
      </div>

      <div className="settings-toggle-list">
        <label className="settings-toggle-row">
          <span className="settings-toggle-copy">
            <span>{t("settings.gifPickerEnabled")}</span>
            <span className="settings-muted-note">{t("settings.gifPickerEnabledHint")}</span>
          </span>
          <input
            type="checkbox"
            checked={gifSettings.enabled}
            disabled={isSaving}
            data-testid="settings-gif-picker-enabled-toggle"
            onChange={(event) => handleToggleEnabled(event.currentTarget.checked)}
          />
        </label>
      </div>

      <div className="settings-control-row">
        <span className="settings-control-label">{t("settings.gifPickerProvider")}</span>
        <span className="settings-muted-note">{t("settings.gifPickerProviderGiphy")}</span>
      </div>

      <div className="settings-control-row">
        <span className="settings-control-label">{t("settings.gifPickerRating")}</span>
        <div
          className="segmented-control"
          role="radiogroup"
          aria-label={t("settings.gifPickerRating")}
        >
          {RATING_OPTIONS.map((option) => (
            <button
              key={option.value}
              type="button"
              className="segmented-option"
              role="radio"
              aria-checked={gifSettings.rating === option.value}
              disabled={isSaving}
              data-testid={`settings-gif-rating-${option.value}`}
              onClick={() => handleSelectRating(option.value)}
            >
              {t(option.labelId)}
            </button>
          ))}
        </div>
      </div>

      <ImeSafeForm className="gif-settings-key-form" onSubmit={handleSaveApiKey}>
        <label className="profile-settings-field">
          <span>{t("settings.gifPickerApiKey")}</span>
          <SecureImeTextField
            ref={apiKeyRef}
            autoComplete="off"
            syncKey="gif-picker-api-key"
            data-testid="settings-gif-api-key-input"
            aria-label={t("settings.gifPickerApiKey")}
            onChange={(event) => {
              setKeyHasInput(event.currentTarget.value.trim().length > 0);
            }}
          />
        </label>
        <p className="profile-settings-hint" data-testid="settings-gif-api-key-status">
          {runtimeState.key_mutation.kind === "saving"
            ? t("settings.gifPickerApiKeySaving")
            : runtimeState.key_mutation.kind === "clearing"
              ? t("settings.gifPickerApiKeyClearing")
              : runtimeState.api_key_configured
                ? t("settings.gifPickerApiKeySet")
                : t("settings.gifPickerApiKeyMissing")}
        </p>
        <p className="profile-settings-hint">{t("settings.gifPickerApiKeyHint")}</p>
        {runtimeState.key_mutation.kind === "failed" ? (
          <p className="settings-error-note" role="alert" data-testid="settings-gif-api-key-error">
            {runtimeState.key_mutation.failure_kind === "invalid_secret"
              ? t("settings.gifPickerErrorInvalidSecret")
              : t("settings.gifPickerErrorStoreUnavailable")}
          </p>
        ) : null}
        <div className="settings-inline-actions">
          <button
            type="submit"
            className="profile-settings-action"
            disabled={keyBusy || !keyHasInput}
            data-testid="settings-gif-api-key-save"
          >
            {t("settings.gifPickerApiKeySave")}
          </button>
          {runtimeState.api_key_configured ? (
            <button
              type="button"
              className="profile-settings-action"
              disabled={keyBusy}
              data-testid="settings-gif-api-key-remove"
              onClick={handleClearApiKey}
            >
              {t("settings.gifPickerApiKeyRemove")}
            </button>
          ) : null}
        </div>
      </ImeSafeForm>
    </section>
  );
}
