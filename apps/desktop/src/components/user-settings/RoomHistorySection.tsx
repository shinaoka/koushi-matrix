import { useEffect, useRef, useState } from "react";

import { useAppStore } from "../../domain/appStore";
import type { SettingsPatch, SettingsState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { ImeSafeForm, ImeTextField } from "../ImeTextControl";

/** #2614/#2615: mirrors RoomHistorySettings in koushi-state for input checks. */
export const ROOM_HISTORY_DEFAULT_CAPACITY = 20;
export const ROOM_HISTORY_MIN_CAPACITY = 0;
export const ROOM_HISTORY_MAX_CAPACITY = 200;

function parseCapacity(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) {
    return null;
  }
  const value = Number(trimmed);
  if (!Number.isSafeInteger(value)) {
    return null;
  }
  if (value < ROOM_HISTORY_MIN_CAPACITY || value > ROOM_HISTORY_MAX_CAPACITY) {
    return null;
  }
  return value;
}

export interface RoomHistorySectionProps {
  settings: SettingsState;
  isSaving: boolean;
  onUpdateSettings: (patch: SettingsPatch) => void;
}

/**
 * App Settings -> Preferences control for the app-wide inactive room-history
 * limit (#2615). The persisted value and its range are Rust-owned; this form
 * only validates input before sending the typed app-scoped patch and keeps an
 * uncommitted value distinguishable from the confirmed effective limit.
 */
export function RoomHistorySection({
  settings,
  isSaving,
  onUpdateSettings
}: RoomHistorySectionProps) {
  const savedCapacity = settings.values.room_history.inactive_room_capacity;
  const persistFailureCount = useAppStore(
    (store) =>
      store.snapshot?.state.ui.errors.filter(
        (error) => error.code === "settings_persist_failed"
      ).length ?? 0
  );
  const [effectiveCapacity, setEffectiveCapacity] = useState(savedCapacity);
  const [draft, setDraft] = useState(String(savedCapacity));
  const [validationError, setValidationError] = useState(false);
  const [pendingTarget, setPendingTarget] = useState<number | null>(null);
  const [failedTarget, setFailedTarget] = useState<number | null>(null);
  const pendingRef = useRef<{
    target: number;
    previous: number;
    errorBaseline: number;
  } | null>(null);

  useEffect(() => {
    const pending = pendingRef.current;
    if (pending) {
      if (persistFailureCount > pending.errorBaseline) {
        pendingRef.current = null;
        setPendingTarget(null);
        setFailedTarget(pending.target);
        setEffectiveCapacity(pending.previous);
        setDraft(String(pending.target));
        return;
      }
      if (settings.persistence.kind === "idle" && savedCapacity === pending.target) {
        pendingRef.current = null;
        setPendingTarget(null);
        setFailedTarget(null);
        setEffectiveCapacity(pending.target);
        setDraft(String(pending.target));
        return;
      }
      return;
    }
    if (failedTarget !== null) {
      // The failed snapshot may still carry the optimistic target (or the
      // previous value if the command never applied). Only a distinct
      // external value replaces the failed state.
      if (savedCapacity !== failedTarget && savedCapacity !== effectiveCapacity) {
        setFailedTarget(null);
        setEffectiveCapacity(savedCapacity);
        setDraft(String(savedCapacity));
      }
      return;
    }
    if (savedCapacity !== effectiveCapacity) {
      setEffectiveCapacity(savedCapacity);
      setDraft((current) =>
        current.trim() === String(effectiveCapacity) ? String(savedCapacity) : current
      );
    }
  }, [savedCapacity, settings.persistence.kind, persistFailureCount, effectiveCapacity, failedTarget]);

  const commit = (target: number) => {
    if (pendingRef.current) {
      return;
    }
    if (target === effectiveCapacity && failedTarget === null) {
      setDraft(String(target));
      setValidationError(false);
      return;
    }
    setValidationError(false);
    setFailedTarget(null);
    setPendingTarget(target);
    pendingRef.current = {
      target,
      previous: effectiveCapacity,
      errorBaseline: persistFailureCount
    };
    onUpdateSettings({
      scope: "app",
      room_history: { inactive_room_capacity: target }
    });
  };

  const submitDraft = () => {
    const parsed = parseCapacity(draft);
    if (parsed === null) {
      setValidationError(true);
      return;
    }
    commit(parsed);
  };

  const saving = pendingTarget !== null || isSaving;
  const resetDisabled =
    saving ||
    (effectiveCapacity === ROOM_HISTORY_DEFAULT_CAPACITY && failedTarget === null);
  const rangeCopy = t("settings.roomHistoryRange", {
    min: String(ROOM_HISTORY_MIN_CAPACITY),
    max: String(ROOM_HISTORY_MAX_CAPACITY)
  });

  return (
    <section
      id="settings-room-history"
      className="settings-section"
      aria-label={t("settings.roomHistory")}
      data-testid="settings-room-history-section"
    >
      <div className="settings-section-heading">
        <div>
          <h3>{t("settings.roomHistory")}</h3>
          <p className="profile-settings-hint">{t("settings.roomHistoryDescription")}</p>
        </div>
        {saving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
      </div>
      <div className="settings-control-row" data-testid="room-history-effective">
        <span>
          {t("settings.roomHistoryEffective", { count: String(effectiveCapacity) })}
        </span>
        <span className="settings-muted-note">
          {t("settings.roomHistoryDefault", {
            count: String(ROOM_HISTORY_DEFAULT_CAPACITY)
          })}
        </span>
      </div>
      <ImeSafeForm
        className="room-history-form"
        onSubmit={(event) => {
          event.preventDefault();
          submitDraft();
        }}
      >
        <label className="profile-settings-field room-history-field">
          <span>{t("settings.roomHistoryInputLabel")}</span>
          <span className="room-history-input-row">
            <ImeTextField
              type="text"
              inputMode="numeric"
              maxLength={3}
              autoComplete="off"
              syncKey="room-history-capacity"
              value={draft}
              disabled={pendingTarget !== null}
              aria-invalid={validationError}
              aria-describedby="settings-room-history-range"
              data-testid="room-history-input"
              onChange={(event) => {
                setDraft(event.currentTarget.value);
                if (validationError) {
                  setValidationError(false);
                }
              }}
            />
            <span className="settings-muted-note">{t("settings.roomHistoryUnit")}</span>
          </span>
        </label>
        <p id="settings-room-history-range" className="profile-settings-hint">
          {rangeCopy}
        </p>
        <p className="profile-settings-hint">{t("settings.roomHistoryZeroNote")}</p>
        <p className="profile-settings-hint">{t("settings.roomHistoryEffectsNote")}</p>
        {validationError ? (
          <p
            className="settings-error-note"
            role="alert"
            data-testid="room-history-validation-error"
          >
            {rangeCopy}
          </p>
        ) : null}
        {failedTarget !== null ? (
          <p className="settings-error-note" role="alert" data-testid="room-history-save-error">
            {t("settings.roomHistorySaveFailed")}
          </p>
        ) : null}
        <div className="settings-inline-actions">
          <button
            type="submit"
            className="profile-settings-action"
            disabled={pendingTarget !== null}
            data-testid="room-history-save"
          >
            {t("settings.roomHistorySave")}
          </button>
          {failedTarget !== null ? (
            <button
              type="button"
              className="profile-settings-action"
              disabled={pendingTarget !== null}
              data-testid="room-history-retry"
              onClick={() => commit(failedTarget)}
            >
              {t("settings.roomHistoryRetry")}
            </button>
          ) : null}
          <button
            type="button"
            className="profile-settings-action"
            disabled={resetDisabled}
            data-testid="room-history-reset"
            onClick={() => {
              setDraft(String(ROOM_HISTORY_DEFAULT_CAPACITY));
              commit(ROOM_HISTORY_DEFAULT_CAPACITY);
            }}
          >
            {t("settings.roomHistoryReset")}
          </button>
        </div>
      </ImeSafeForm>
    </section>
  );
}
