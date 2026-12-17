import { ArrowDown, ArrowUp, SmilePlus, Trash2 } from "lucide-react";
import { type FormEvent, useRef, useState } from "react";

import { useAppStore } from "../../domain/appStore";
import type { QuickReactionsProfile, SettingsPatch, SettingsState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { ImeSafeForm, ImeTextField } from "../ImeTextControl";
import { LazyEmojiPicker } from "../LazyEmojiPicker";
import { reactionKeyDisplayText } from "../reactionDisplay";

const MAX_QUICK_REACTIONS = 16;
const MAX_QUICK_REACTION_CHARS = 32;

function hasControlChar(value: string): boolean {
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    if (code < 0x20 || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

export interface QuickReactionsSectionProps {
  settings: SettingsState;
  quickReactionsProfile?: QuickReactionsProfile | null;
  isSaving: boolean;
  onUpdateSettings: (patch: SettingsPatch) => void;
}

/**
 * App Settings -> Preferences editor for the timeline quick-reaction bar (#2013).
 *
 * Reads the Rust-projected `quick_reactions_profile` and persists every reorder,
 * removal, addition (including custom text reactions), or reset through typed
 * `update_settings` patches with `scope: "app"`.
 */
export function QuickReactionsSection({
  settings,
  quickReactionsProfile,
  isSaving,
  onUpdateSettings,
}: QuickReactionsSectionProps) {
  const storeProfile = useAppStore(
    (store) => store.snapshot?.state.domain.quick_reactions_profile ?? null,
  );
  const saveFailed = useAppStore(
    (store) =>
      store.snapshot?.state.ui.errors.some((error) => error.code === "settings_persist_failed") ??
      false,
  );
  const resolvedProfile: QuickReactionsProfile = quickReactionsProfile ??
    storeProfile ?? {
      reactions: settings.values.quick_reactions.reactions ?? [],
      is_customized: settings.values.quick_reactions.reactions !== null,
    };
  const { reactions, is_customized: isCustomized } = resolvedProfile;

  const [draft, setDraft] = useState("");
  const [validationNotice, setValidationNotice] = useState<"duplicate" | "limit" | null>(null);
  const [emojiPickerOpen, setEmojiPickerOpen] = useState(false);
  const pickerTriggerRef = useRef<HTMLButtonElement>(null);

  const commitReactions = (next: string[] | null) => {
    setValidationNotice(null);
    onUpdateSettings({
      scope: "app",
      quick_reactions: { reactions: next },
    });
  };

  const addReaction = (raw: string): boolean => {
    const trimmed = raw.trim();
    if (!trimmed || Array.from(trimmed).length > MAX_QUICK_REACTION_CHARS || hasControlChar(trimmed)) {
      return false;
    }
    if (reactions.includes(trimmed)) {
      setValidationNotice("duplicate");
      return false;
    }
    if (reactions.length >= MAX_QUICK_REACTIONS) {
      setValidationNotice("limit");
      return false;
    }
    commitReactions([...reactions, trimmed]);
    return true;
  };

  const handleAddSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (addReaction(draft)) {
      setDraft("");
    }
  };

  const handleMove = (index: number, delta: -1 | 1) => {
    const target = index + delta;
    if (target < 0 || target >= reactions.length) {
      return;
    }
    const next = [...reactions];
    const [moved] = next.splice(index, 1);
    next.splice(target, 0, moved);
    commitReactions(next);
  };

  const handleRemove = (index: number) => {
    const next = reactions.filter((_, i) => i !== index);
    commitReactions(next);
  };

  const trimmedDraft = draft.trim();
  const atLimit = reactions.length >= MAX_QUICK_REACTIONS;
  const canAdd =
    trimmedDraft.length > 0 &&
    Array.from(trimmedDraft).length <= MAX_QUICK_REACTION_CHARS &&
    !hasControlChar(trimmedDraft) &&
    !atLimit;

  return (
    <section
      id="settings-quick-reactions"
      className="settings-section"
      aria-label={t("settings.quickReactions")}
    >
      <div className="settings-section-heading">
        <div>
          <h3>{t("settings.quickReactions")}</h3>
          <p>{t("settings.quickReactionsDescription")}</p>
        </div>
        {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
      </div>

      <div className="settings-control-row">
        <span className="settings-muted-note">
          {isCustomized
            ? t("settings.quickReactionsStatusCustom")
            : t("settings.quickReactionsStatusDefault")}
        </span>
        <button
          className="profile-settings-action"
          type="button"
          disabled={!isCustomized}
          onClick={() => commitReactions(null)}
        >
          {t("settings.quickReactionsReset")}
        </button>
      </div>

      {reactions.length === 0 ? (
        <p className="settings-muted-note">{t("settings.quickReactionsEmpty")}</p>
      ) : (
        <ul className="quick-reactions-settings-list">
          {reactions.map((reaction, index) => (
            <li key={reaction} className="quick-reactions-settings-row">
              <span className="quick-reactions-settings-token" dir="auto" title={reaction}>
                {reactionKeyDisplayText(reaction)}
              </span>
              <div className="settings-inline-actions">
                <button
                  className="icon-button"
                  type="button"
                  disabled={index === 0}
                  aria-label={t("settings.quickReactionsMoveUp", { reaction })}
                  title={t("settings.quickReactionsMoveUp", { reaction })}
                  onClick={() => handleMove(index, -1)}
                >
                  <ArrowUp size={14} aria-hidden="true" />
                </button>
                <button
                  className="icon-button"
                  type="button"
                  disabled={index === reactions.length - 1}
                  aria-label={t("settings.quickReactionsMoveDown", { reaction })}
                  title={t("settings.quickReactionsMoveDown", { reaction })}
                  onClick={() => handleMove(index, 1)}
                >
                  <ArrowDown size={14} aria-hidden="true" />
                </button>
                <button
                  className="icon-button"
                  type="button"
                  aria-label={t("settings.quickReactionsRemove", { reaction })}
                  title={t("settings.quickReactionsRemove", { reaction })}
                  onClick={() => handleRemove(index)}
                >
                  <Trash2 size={14} aria-hidden="true" />
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}

      <ImeSafeForm className="quick-reactions-add-form" onSubmit={handleAddSubmit}>
        <ImeTextField
          className="quick-reactions-add-input"
          type="text"
          value={draft}
          syncKey="quick-reactions-add"
          maxLength={MAX_QUICK_REACTION_CHARS}
          placeholder={t("settings.quickReactionsPlaceholder")}
          aria-label={t("settings.quickReactionsAddInput")}
          onChange={(event) => {
            setDraft(event.currentTarget.value);
            if (validationNotice) setValidationNotice(null);
          }}
        />
        <button
          ref={pickerTriggerRef}
          className="icon-button"
          type="button"
          disabled={atLimit}
          aria-label={t("settings.quickReactionsPickEmoji")}
          aria-expanded={emojiPickerOpen}
          aria-haspopup="dialog"
          title={t("settings.quickReactionsPickEmoji")}
          onClick={() => setEmojiPickerOpen((open) => !open)}
        >
          <SmilePlus size={15} aria-hidden="true" />
        </button>
        <button className="profile-settings-action" type="submit" disabled={!canAdd}>
          {t("settings.quickReactionsAdd")}
        </button>
      </ImeSafeForm>

      {emojiPickerOpen ? (
        <LazyEmojiPicker
          anchorRef={pickerTriggerRef}
          align="end"
          placement="above"
          recentEmojis={settings.values.composer.recent_emojis}
          onSelect={(emoji) => {
            addReaction(emoji);
          }}
          onClose={() => {
            setEmojiPickerOpen(false);
            pickerTriggerRef.current?.focus();
          }}
        />
      ) : null}

      {validationNotice === "duplicate" ? (
        <p className="settings-muted-note" role="status">
          {t("settings.quickReactionsDuplicate")}
        </p>
      ) : null}
      {validationNotice === "limit" || atLimit ? (
        <p className="settings-muted-note" role="status">
          {t("settings.quickReactionsLimitReached", { max: MAX_QUICK_REACTIONS })}
        </p>
      ) : null}
      {saveFailed ? (
        <p className="settings-error-note" role="alert">
          {t("settings.quickReactionsSaveFailed")}
        </p>
      ) : null}
    </section>
  );
}
