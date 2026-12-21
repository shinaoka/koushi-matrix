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
  onUpdateSettings: (patch: SettingsPatch) => void | Promise<void>;
}

/**
 * App Settings -> Preferences control for the app-wide inactive room-history
 * limit (#2615). The persisted value and its range are Rust-owned; this form
 * validates input before sending the typed app-scoped patch. Rust rolls a
 * failed write back to the committed value, so the snapshot always carries the
 * effective limit and an uncommitted value is only ever the draft.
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
  const [draft, setDraft] = useState(String(savedCapacity));
  const [validationError, setValidationError] = useState(false);
  const [pending, setPending] = useState<{
    target: number;
    previous: number;
    errorBaseline: number;
  } | null>(null);
  const [failedTarget, setFailedTarget] = useState<number | null>(null);
  const lastSavedRef = useRef(savedCapacity);
  const requestSeqRef = useRef(0);

  useEffect(() => {
    if (pending) {
      if (settings.persistence.kind === "idle" && savedCapacity === pending.target) {
        requestSeqRef.current += 1;
        lastSavedRef.current = savedCapacity;
        setPending(null);
        setFailedTarget(null);
        setDraft(String(pending.target));
        return;
      }
      if (
        settings.persistence.kind === "idle" &&
        persistFailureCount > pending.errorBaseline &&
        savedCapacity !== pending.target
      ) {
        requestSeqRef.current += 1;
        lastSavedRef.current = savedCapacity;
        setPending(null);
        setFailedTarget(pending.target);
        setDraft(String(pending.target));
      }
      return;
    }
    if (savedCapacity === lastSavedRef.current) {
      return;
    }
    const previous = lastSavedRef.current;
    lastSavedRef.current = savedCapacity;
    if (failedTarget !== null) {
      if (savedCapacity === failedTarget) {
        // A late confirmation that the value actually committed.
        setFailedTarget(null);
        setDraft(String(savedCapacity));
        return;
      }
      if (savedCapacity !== previous) {
        setFailedTarget(null);
        setDraft(String(savedCapacity));
        return;
      }
    }
    setDraft((current) =>
      current.trim() === String(previous) ? String(savedCapacity) : current
    );
  }, [savedCapacity, settings.persistence.kind, persistFailureCount, pending, failedTarget]);

  const commit = (target: number) => {
    if (pending) {
      return;
    }
    if (target === savedCapacity) {
      setValidationError(false);
      setFailedTarget(null);
      setDraft(String(target));
      return;
    }
    setValidationError(false);
    setFailedTarget(null);
    setPending({
      target,
      previous: savedCapacity,
      errorBaseline: persistFailureCount
    });
    const requestSeq = ++requestSeqRef.current;
    const result = onUpdateSettings({
      scope: "app",
      room_history: { inactive_room_capacity: target }
    });
    if (result && typeof (result as Promise<void>).then === "function") {
      void Promise.resolve(result).catch(() => {
        if (requestSeqRef.current !== requestSeq) {
          return;
        }
        requestSeqRef.current += 1;
        lastSavedRef.current = savedCapacity;
        setPending(null);
        setFailedTarget(target);
        setDraft(String(target));
      });
    }
  };

  const submitDraft = () => {
    const parsed = parseCapacity(draft);
    if (parsed === null) {
      setValidationError(true);
      return;
    }
    commit(parsed);
  };

  const effectiveCapacity = pending ? pending.previous : savedCapacity;
  const saving = pending !== null || isSaving;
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
              autoComplete="off"
              syncKey="room-history-capacity"
              value={draft}
              disabled={pending !== null}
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
            disabled={pending !== null}
            data-testid="room-history-save"
          >
            {t("settings.propertySave")}
          </button>
          {failedTarget !== null ? (
            <button
              type="button"
              className="profile-settings-action"
              disabled={pending !== null}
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
            {t("settings.quickReactionsReset")}
          </button>
        </div>
      </ImeSafeForm>
    </section>
  );
}
