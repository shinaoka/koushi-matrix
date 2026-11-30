import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../../backend/appRuntime";
import { isTauriRuntime } from "../../backend/runtimeEnvironment";
import { uiDateTimeFormat } from "../../domain/intlFormatCache";
import type {
  AccountTabSummary,
  McpNeed,
  OwnerActionOutcome,
  OwnerAuditRow,
  OwnerGrantFlags,
  OwnerScopeInput,
  OwnerSurfaceView,
  OwnerTemplatePreviewOutcome
} from "../../domain/types";
import { t, type MessageId } from "../../i18n/messages";
import { ModalDialog } from "../ModalDialog";

const NEEDS: readonly McpNeed[] = ["read", "send", "attachments", "message_actions", "draft"];
const NEED_LABELS: Record<McpNeed, MessageId> = {
  read: "settings.assistantsRead",
  send: "settings.assistantsSend",
  attachments: "settings.assistantsAttachments",
  message_actions: "settings.assistantsMessageActions",
  draft: "settings.assistantsDraft"
};
const TEMPLATES = ["worker", "advisor"] as const;
const READ_ONLY: OwnerGrantFlags = { read: true, send: false, attachments: false, message_actions: false, draft: false };

type Preview = Extract<OwnerTemplatePreviewOutcome, { kind: "preview" }>;

const userOf = (accountId: string) => accountId.replace(/^account:/, "");

function errorMessage(reason: string): string {
  switch (reason) {
    case "stale":
      return t("settings.dispatcherErrStale");
    case "invalid_scope":
      return t("settings.dispatcherErrScope");
    case "socket_path_too_long":
      return t("settings.dispatcherErrPath");
    case "audit_unavailable":
      return t("settings.dispatcherErrAudit");
    case "bind_failed":
      return t("settings.dispatcherErrBind");
    default:
      return t("settings.dispatcherErrIo");
  }
}

function formatTime(ms: number): string {
  return uiDateTimeFormat({ dateStyle: "medium", timeStyle: "medium" }).format(new Date(ms));
}

/**
 * Settings -> AI assistants -> Dispatcher access (owner-surface stage 4). Rust
 * decides every fact (the view) and every effect; this draws the view and
 * dispatches the owner's commands.
 *
 * The delegate secret reaches this component only in the result of a fresh
 * enable or a rotation, is held in one `useState` slot and is dropped when the
 * owner dismisses it, runs another action or leaves the page. No view carries
 * it, so a refresh cannot bring it back.
 */
export function DispatcherAccessSection({
  bridgeRunning
}: {
  accountTabs?: readonly AccountTabSummary[];
  /** The MCP bridge is on; the socket is bound only while it is. */
  bridgeRunning: boolean;
}) {
  const [view, setView] = useState<OwnerSurfaceView | null>(null);
  const [secret, setSecret] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<"revoke_all" | "remove" | null>(null);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);

  const refresh = useCallback(async () => {
    try {
      setView(await api.getOwnerSurfaceView());
    } catch {
      // Not the desktop runtime, or the command failed: show nothing.
    }
  }, []);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    void refresh();
    // Leaving the page drops the secret with the component.
    return () => setSecret(null);
  }, [refresh]);

  async function run(action: () => Promise<OwnerActionOutcome>) {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    setSecret(null);
    setCopied(false);
    setPreview(null);
    setConfirming(null);
    try {
      const outcome = await action();
      setView(outcome.view);
      if (outcome.ok) setSecret(outcome.secret);
      else setError(errorMessage(outcome.reason ?? "io"));
    } catch {
      setError(errorMessage("io"));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }

  async function showPreview() {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      const outcome = await api.previewOwnerTemplate();
      if (outcome.kind === "preview") setPreview(outcome);
      else setError(errorMessage(outcome.reason));
    } catch {
      setError(errorMessage("io"));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }

  async function copySecret() {
    try {
      if (!navigator.clipboard || secret === null) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(secret);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  if (!view) return null;
  const on = view.state === "on";
  const usable = view.state === "off" || view.state === "disabled" || on;

  return (
    <section className="settings-assistants-group" aria-label={t("settings.dispatcherTitle")}>
      <h4>{t("settings.dispatcherTitle")}</h4>
      <p className="settings-assistants-note">{t("settings.dispatcherDescription")}</p>
      <p className="settings-assistants-note">{t("settings.dispatcherLinuxNote")}</p>
      {view.state === "unsupported" ? <p className="settings-assistants-note">{t("settings.dispatcherUnsupported")}</p> : null}
      {view.state === "unusable" ? <p className="settings-assistants-note" role="alert">{t("settings.dispatcherUnusable")}</p> : null}
      {error ? <p className="settings-assistants-note" role="alert">{error}</p> : null}
      {secret !== null ? (
        <section className="settings-assistants-status" aria-label={t("settings.dispatcherSecretRegion")}>
          <p>{t("settings.dispatcherSecretOnce")}</p>
          <code dir="ltr" data-testid="owner-secret">{secret}</code>
          <div className="session-actions">
            <button className="trust-action-button secondary" type="button" onClick={() => void copySecret()}>
              {copied ? t("settings.dispatcherSecretCopied") : t("settings.dispatcherSecretCopy")}
            </button>
            <button
              className="trust-action-button primary"
              type="button"
              onClick={() => {
                setSecret(null);
                setCopied(false);
              }}
            >
              {t("settings.dispatcherSecretDone")}
            </button>
          </div>
        </section>
      ) : null}

      {on ? (
        <>
          <ul className="settings-assistants-note">
            {view.credential_id ? <li dir="ltr">{t("settings.dispatcherCredential", { id: view.credential_id })}</li> : null}
            {view.secret_path ? <li dir="ltr">{t("settings.dispatcherSecretFile", { path: view.secret_path })}</li> : null}
            {view.socket_path ? <li dir="ltr">{t("settings.dispatcherSocket", { path: view.socket_path })}</li> : null}
            <li>{view.listening ? t("settings.dispatcherListening") : t("settings.dispatcherNotListening")}</li>
          </ul>
          <p className="settings-assistants-note">{t("settings.dispatcherOffExplain")}</p>
          <p className="settings-assistants-note">{t("settings.dispatcherRotateExplain")}</p>
          <div className="session-actions">
            <button className="trust-action-button secondary" type="button" disabled={busy} onClick={() => void run(() => api.rotateOwnerCredential())}>
              {t("settings.dispatcherRotate")}
            </button>
            <button className="trust-action-button secondary" type="button" disabled={busy} onClick={() => void run(() => api.disableOwnerSurface())}>
              {t("settings.dispatcherDisable")}
            </button>
            <button className="trust-action-button secondary" type="button" disabled={busy} onClick={() => setConfirming("remove")}>
              {t("settings.dispatcherRemove")}
            </button>
            <button className="trust-action-button secondary" type="button" disabled={busy} onClick={() => void refresh()}>
              {t("settings.dispatcherRefresh")}
            </button>
          </div>
          <ScopeSummary view={view} busy={busy} onRelease={account => void run(() => api.releaseOwnerSlot(account))} />
          {view.dispatcher_profiles > 0 ? (
            <div className="session-actions">
              <button className="trust-action-button secondary" type="button" disabled={busy} onClick={() => void showPreview()}>
                {t("settings.dispatcherApplyTemplate")}
              </button>
              <button className="trust-action-button secondary is-danger" type="button" disabled={busy} onClick={() => setConfirming("revoke_all")}>
                {t("settings.dispatcherRevokeAll")}
              </button>
            </div>
          ) : null}
          {preview ? (
            <TemplatePreview
              preview={preview}
              busy={busy}
              onApply={() => void run(() => api.applyOwnerTemplate(preview.fingerprint))}
              onCancel={() => setPreview(null)}
            />
          ) : null}
          <AuditTable view={view} />
        </>
      ) : null}

      {usable ? (
        <ScopeForm
          key={`${view.state}:${view.credential_id ?? ""}`}
          view={view}
          busy={busy}
          canEnable={bridgeRunning}
          onSubmit={scope => void run(() => api.enableOwnerSurface(scope))}
        />
      ) : null}

      {confirming === "revoke_all" ? (
        <Confirm
          title={t("settings.dispatcherRevokeAllTitle")}
          explain={t("settings.dispatcherRevokeAllExplain")}
          confirm={t("settings.dispatcherRevokeAllConfirm")}
          onClose={() => setConfirming(null)}
          onConfirm={() => void run(() => api.revokeDispatcherProfiles())}
        />
      ) : null}
      {confirming === "remove" ? (
        <Confirm
          title={t("settings.dispatcherRemoveTitle")}
          explain={t("settings.dispatcherRemoveExplain")}
          confirm={t("settings.dispatcherRemoveConfirm")}
          onClose={() => setConfirming(null)}
          onConfirm={() => void run(() => api.removeOwnerCredential())}
        />
      ) : null}
    </section>
  );
}

function Confirm({
  title,
  explain,
  confirm,
  onClose,
  onConfirm
}: {
  title: string;
  explain: string;
  confirm: string;
  onClose: () => void;
  onConfirm: () => void;
}) {
  return (
    <ModalDialog title={title} className="mcp-approval-modal" onClose={onClose}>
      <div className="mcp-approval-content">
        <p className="mcp-approval-note">{explain}</p>
        <div className="dialog-actions">
          <button type="button" className="dialog-button" onClick={onClose}>{t("action.cancel")}</button>
          <button type="button" className="dialog-button is-danger" onClick={onConfirm}>{confirm}</button>
        </div>
      </div>
    </ModalDialog>
  );
}

function grantsText(flags: OwnerGrantFlags): string {
  const names = NEEDS.filter(need => flags[need]).map(need => t(NEED_LABELS[need]));
  return names.length > 0 ? names.join(", ") : t("settings.dispatcherNone");
}

/** What stage 3 fixed, drawn read-only; edits go through the form below. */
function ScopeSummary({
  view,
  busy,
  onRelease
}: {
  view: OwnerSurfaceView;
  busy: boolean;
  onRelease: (accountId: string) => void;
}) {
  return (
    <div role="group" aria-label={t("settings.dispatcherScopeLegend")} className="settings-dispatcher-scope">
      <strong>{t("settings.dispatcherScopeLegend")}</strong>
      {view.pool.length === 0 ? <p className="settings-assistants-note">{t("settings.dispatcherPoolNone")}</p> : null}
      <ul>
        {view.pool.map(slot => (
          <li key={slot.account_id}>
            <span dir="ltr">{userOf(slot.account_id)}</span>{" "}
            <span className="settings-toggle-description">{t("settings.dispatcherPoolRooms", { count: slot.scope_rooms.length })}</span>
            {slot.held ? (
              <>
                {" "}
                <span className="settings-toggle-description">{t("settings.dispatcherHeld")}</span>{" "}
                <button
                  className="trust-action-button secondary"
                  type="button"
                  disabled={busy}
                  aria-label={t("settings.dispatcherReleaseSlotFor", { account: userOf(slot.account_id) })}
                  onClick={() => onRelease(slot.account_id)}
                >
                  {t("settings.dispatcherReleaseSlot")}
                </button>
              </>
            ) : null}
          </li>
        ))}
      </ul>
      <ul>
        {TEMPLATES.map(name => (
          <li key={name} dir="ltr">
            {t("settings.dispatcherTemplateLine", {
              template: name,
              grants: view.templates[name] ? grantsText(view.templates[name]) : t("settings.dispatcherNone"),
              senders: (view.sender_ceiling[name] ?? []).join(", ") || t("settings.dispatcherNone")
            })}
          </li>
        ))}
      </ul>
      <p className="settings-assistants-note">
        {view.socket_group === null
          ? t("settings.dispatcherSocketGroupNone")
          : t("settings.dispatcherSocketGroup", { group: String(view.socket_group) })}
      </p>
    </div>
  );
}

function ScopeForm({
  view,
  busy,
  canEnable,
  onSubmit
}: {
  view: OwnerSurfaceView;
  busy: boolean;
  canEnable: boolean;
  onSubmit: (scope: OwnerScopeInput) => void;
}) {
  const on = view.state === "on";
  const [pool, setPool] = useState<Record<string, string[]>>(() =>
    Object.fromEntries(view.pool.map(slot => [slot.account_id, [...slot.scope_rooms]]))
  );
  const [templates, setTemplates] = useState<Record<string, OwnerGrantFlags>>(() => ({
    worker: view.templates.worker ?? READ_ONLY,
    advisor: view.templates.advisor ?? READ_ONLY
  }));
  const [ceiling, setCeiling] = useState<Record<string, string[]>>(() => ({
    worker: view.sender_ceiling.worker ?? [],
    advisor: view.sender_ceiling.advisor ?? []
  }));

  const slots = [
    ...view.candidate_slots,
    ...view.pool
      .filter(slot => !view.candidate_slots.some(candidate => candidate.account_id === slot.account_id))
      .map(slot => ({ account_id: slot.account_id, rooms: slot.scope_rooms.map(room => ({ room_id: room, name: room })) }))
  ];
  const senders = [...new Set([...view.candidate_senders, ...Object.values(view.sender_ceiling).flat()])].sort();

  const toggle = (list: string[], value: string) => (list.includes(value) ? list.filter(item => item !== value) : [...list, value]);

  return (
    <details className="settings-dispatcher-form" open={!on}>
      <summary>{t("settings.dispatcherEditScope")}</summary>
      {!canEnable && !on ? <p className="settings-assistants-note">{t("settings.dispatcherBridgeOff")}</p> : null}
      <fieldset className="settings-profile-grants">
        <legend>{t("settings.dispatcherPoolLegend")}</legend>
        {slots.length === 0 ? <p className="settings-assistants-note">{t("settings.dispatcherNoCandidates")}</p> : null}
        {slots.map(slot => {
          const chosen = slot.account_id in pool;
          return (
            <div key={slot.account_id}>
              <label className="settings-profile-grant">
                <input
                  type="checkbox"
                  checked={chosen}
                  disabled={busy}
                  onChange={event => {
                    const next = { ...pool };
                    if (event.currentTarget.checked) next[slot.account_id] = [];
                    else delete next[slot.account_id];
                    setPool(next);
                  }}
                />
                <span dir="ltr">{userOf(slot.account_id)}</span>
              </label>
              {slot.rooms.map(room => (
                <label key={room.room_id} className="settings-profile-grant settings-dispatcher-room">
                  <input
                    type="checkbox"
                    checked={pool[slot.account_id]?.includes(room.room_id) ?? false}
                    disabled={busy || !chosen}
                    onChange={() => setPool({ ...pool, [slot.account_id]: toggle(pool[slot.account_id] ?? [], room.room_id) })}
                  />
                  <span dir="auto">{room.name}</span>
                </label>
              ))}
            </div>
          );
        })}
      </fieldset>
      {TEMPLATES.map(name => (
        <fieldset key={name} className="settings-profile-grants">
          <legend>{t("settings.dispatcherTemplateLegend", { template: name })}</legend>
          {NEEDS.map(need => (
            <label key={need} className="settings-profile-grant">
              <input
                type="checkbox"
                checked={templates[name][need]}
                disabled={busy}
                onChange={event => setTemplates({ ...templates, [name]: { ...templates[name], [need]: event.currentTarget.checked } })}
              />
              <span>{t(NEED_LABELS[need])}</span>
            </label>
          ))}
        </fieldset>
      ))}
      {TEMPLATES.map(name => (
        <fieldset key={name} className="settings-profile-grants">
          <legend>{t("settings.dispatcherCeilingLegend", { template: name })}</legend>
          {senders.length === 0 ? <p className="settings-assistants-note">{t("settings.dispatcherNone")}</p> : null}
          {senders.map(sender => (
            <label key={sender} className="settings-profile-grant">
              <input
                type="checkbox"
                checked={ceiling[name].includes(sender)}
                disabled={busy}
                onChange={() => setCeiling({ ...ceiling, [name]: toggle(ceiling[name], sender) })}
              />
              <span dir="ltr">{sender}</span>
            </label>
          ))}
        </fieldset>
      ))}
      <div className="session-actions">
        <button
          className="trust-action-button primary"
          type="button"
          disabled={busy || (!on && !canEnable)}
          onClick={() => onSubmit({ pool, templates, sender_ceiling: ceiling, socket_group: view.socket_group })}
        >
          {on ? t("settings.dispatcherSaveScope") : t("settings.dispatcherEnable")}
        </button>
      </div>
    </details>
  );
}

function TemplatePreview({
  preview,
  busy,
  onApply,
  onCancel
}: {
  preview: Preview;
  busy: boolean;
  onApply: () => void;
  onCancel: () => void;
}) {
  return (
    <section className="settings-assistants-status" aria-label={t("settings.dispatcherPreviewRegion")}>
      <p>{t("settings.dispatcherPreviewExplain")}</p>
      {preview.changes.length === 0 ? <p>{t("settings.dispatcherPreviewNone")}</p> : null}
      <ul>
        {preview.changes.map(change => (
          <li key={change.profile_id}>
            <strong dir="auto">{change.label}</strong>{" "}
            <span className="settings-toggle-description" dir="ltr">{userOf(change.account_id)} · {change.template}</span>
            <ul>
              {change.gained.map(need => <li key={`+${need}`}>+ {t(NEED_LABELS[need])}</li>)}
              {change.lost.map(need => <li key={`-${need}`}>− {t(NEED_LABELS[need])}</li>)}
            </ul>
          </li>
        ))}
      </ul>
      {preview.unchanged > 0 ? <p className="settings-toggle-description">{t("settings.dispatcherPreviewUnchanged", { count: preview.unchanged })}</p> : null}
      {preview.orphaned.length > 0 ? (
        <p className="settings-toggle-description">{t("settings.dispatcherPreviewOrphaned", { labels: preview.orphaned.join(", ") })}</p>
      ) : null}
      <div className="session-actions">
        {preview.changes.length > 0 ? (
          <button className="trust-action-button primary" type="button" disabled={busy} onClick={onApply}>
            {t("settings.dispatcherPreviewApply")}
          </button>
        ) : null}
        <button className="trust-action-button secondary" type="button" onClick={onCancel}>{t("action.cancel")}</button>
      </div>
    </section>
  );
}

const CALLERS: Record<OwnerAuditRow["caller"], MessageId> = {
  owner: "settings.dispatcherCallerOwner",
  dispatcher: "settings.dispatcherCallerDispatcher",
  unauthenticated: "settings.dispatcherCallerUnauthenticated"
};

/** The newest rows only: method, outcome, reason and caller; never a message or a secret. */
function AuditTable({ view }: { view: OwnerSurfaceView }) {
  const { audit } = view;
  return (
    <div>
      <strong>{t("settings.dispatcherAuditTitle")}</strong>
      {audit.unreadable ? <p className="settings-assistants-note" role="status">{t("settings.dispatcherAuditUnreadable")}</p> : null}
      {audit.rows.length === 0 ? (
        <p className="settings-assistants-note">{t("settings.dispatcherAuditNone")}</p>
      ) : (
        <table aria-label={t("settings.dispatcherAuditTitle")} className="settings-dispatcher-audit">
          <thead>
            <tr>
              <th scope="col">{t("settings.dispatcherAuditTime")}</th>
              <th scope="col">{t("settings.dispatcherAuditCaller")}</th>
              <th scope="col">{t("settings.dispatcherAuditRequest")}</th>
              <th scope="col">{t("settings.dispatcherAuditOutcome")}</th>
              <th scope="col">{t("settings.dispatcherAuditReason")}</th>
            </tr>
          </thead>
          <tbody>
            {audit.rows.map((row, index) => (
              <tr key={`${row.time_ms}:${index}`}>
                <td>{formatTime(row.time_ms)}</td>
                <td>{t(CALLERS[row.caller])}</td>
                <td dir="ltr">{row.method}</td>
                <td>{row.outcome}</td>
                <td dir="ltr">{row.reason}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {audit.dir ? <p className="settings-assistants-note" dir="auto">{t("settings.dispatcherAuditNote", { dir: audit.dir })}</p> : null}
    </div>
  );
}
