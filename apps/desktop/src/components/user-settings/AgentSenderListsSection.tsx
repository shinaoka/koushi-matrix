import { useState } from "react";
import type { AccountTabSummary, AgentAccounts, SettingsPatch } from "../../domain/types";
import { t } from "../../i18n/messages";
import { ImeSafeForm, ImeTextField } from "../ImeTextControl";

const MATRIX_USER_ID = /^@[^\s:@]+:[^\s:@]+$/;

/**
 * Settings -> AI assistants -> Per-account sender lists (D8). An agent account
 * with its own list is woken only by that list; the device-wide `added` list
 * does not apply to it (it shadows it) and the device-wide `removed` list still
 * wins. Core enforces it; this edits one account's list through
 * `agent_wake_senders` and never touches another account's.
 */
export function AgentSenderListsSection({
  agentAccounts,
  dispatcherAccounts,
  isSaving,
  onUpdateSettings
}: {
  agentAccounts: AgentAccounts;
  accountTabs?: readonly AccountTabSummary[];
  /** Account ids (`account:<user id>`) a dispatcher profile is bound to. */
  dispatcherAccounts: readonly string[];
  isSaving: boolean;
  onUpdateSettings: (patch: SettingsPatch) => void;
}) {
  const users = Object.keys(agentAccounts.accounts).sort();
  if (users.length === 0) return null;
  return (
    <section className="settings-assistants-group" aria-label={t("settings.agentSenderLists")}>
      <h4>{t("settings.agentSenderLists")}</h4>
      <p className="settings-assistants-note">{t("settings.agentSenderListsShadow")}</p>
      {users.map(user => (
        <AccountList
          key={user}
          user={user}
          list={agentAccounts.wake_senders?.[user] ?? null}
          shared={dispatcherAccounts.includes(`account:${user}`)}
          isSaving={isSaving}
          onUpdateSettings={onUpdateSettings}
        />
      ))}
    </section>
  );
}

function AccountList({
  user,
  list,
  shared,
  isSaving,
  onUpdateSettings
}: {
  user: string;
  list: readonly string[] | null;
  shared: boolean;
  isSaving: boolean;
  onUpdateSettings: (patch: SettingsPatch) => void;
}) {
  const [draft, setDraft] = useState("");
  const [invalid, setInvalid] = useState(false);
  const save = (senders: string[] | null) =>
    onUpdateSettings({ scope: "app", agent_wake_senders: { user_id: user, senders } });
  function add(event: { preventDefault(): void }) {
    event.preventDefault();
    const sender = draft.trim();
    if (!MATRIX_USER_ID.test(sender)) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    setDraft("");
    if (list && !list.includes(sender)) save([...list, sender]);
  }
  return (
    <fieldset className="settings-agent-sender-list">
      <legend dir="ltr">{user}</legend>
      {shared ? <p className="settings-assistants-note">{t("settings.agentSenderListsDispatcher")}</p> : null}
      {list === null ? (
        <>
          <p className="settings-assistants-note">{t("settings.agentSenderListsDevice")}</p>
          <button
            className="trust-action-button secondary"
            type="button"
            disabled={isSaving}
            onClick={() => save([])}
          >
            {t("settings.agentSenderListsOwn", { user })}
          </button>
        </>
      ) : (
        <>
          {list.length === 0 ? <p className="settings-assistants-note">{t("settings.agentSenderListsEmpty")}</p> : null}
          <ul className="settings-allowed-senders">
            {list.map(sender => (
              <li className="settings-allowed-sender" key={sender}>
                <span className="settings-assistant-identity"><strong dir="ltr">{sender}</strong></span>
                <button
                  className="trust-action-button secondary"
                  type="button"
                  disabled={isSaving}
                  aria-label={t("settings.agentSenderListsRemove", { sender, user })}
                  onClick={() => save(list.filter(id => id !== sender))}
                >
                  {t("settings.agentSenderListsRemoveShort")}
                </button>
              </li>
            ))}
          </ul>
          <ImeSafeForm className="profile-settings-form" onSubmit={add}>
            <label className="profile-settings-field">
              <span>{t("settings.agentSenderListsAddLabel", { user })}</span>
              <ImeTextField
                value={draft}
                syncKey={`agent-sender-${user}`}
                disabled={isSaving}
                placeholder="@name:example.org"
                dir="ltr"
                onChange={event => {
                  setDraft(event.currentTarget.value);
                  setInvalid(false);
                }}
                data-testid="agent-sender-input"
              />
            </label>
            {invalid ? <p className="profile-settings-hint" role="alert">{t("settings.allowedSendersInvalid")}</p> : null}
            <div className="session-actions">
              <button
                className="trust-action-button primary"
                type="submit"
                disabled={isSaving || draft.trim().length === 0}
              >
                {t("settings.agentSenderListsAdd")}
              </button>
              <button
                className="trust-action-button secondary"
                type="button"
                disabled={isSaving}
                onClick={() => save(null)}
              >
                {t("settings.agentSenderListsUseDevice", { user })}
              </button>
            </div>
          </ImeSafeForm>
        </>
      )}
    </fieldset>
  );
}
