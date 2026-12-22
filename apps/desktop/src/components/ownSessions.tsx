import { type FormEvent, useEffect, useRef, useState } from "react";

import { ImeSafeForm, SecureImeTextField } from "./ImeTextControl";
import { ModalDialog } from "./ModalDialog";
import { uiDateTimeFormat } from "../domain/intlFormatCache";
import type {
  AccountManagementState,
  AuthFailureKind,
  DeviceTrustLevel,
  DeviceTrustSummary,
  OtherSessionsSignOutAuth,
  UnverifiedOwnSessionsAlert
} from "../domain/types";
import { type MessageId, t } from "../i18n/messages";

const TRUST_LABEL: Record<DeviceTrustLevel, MessageId> = {
  unknown: "trust.deviceUnknown",
  unverified: "trust.deviceUnverified",
  verified: "trust.deviceVerified",
  blocked: "trust.deviceBlocked"
};

const EXPLAIN_BY_ROUTE: Record<OwnSessionsSignOutRoute, MessageId> = {
  server: "ownSessions.explain",
  koushi: "ownSessions.explainInKoushi",
  none: "ownSessions.explainOtherClient"
};

/** The account's other sessions, unverified first (#1505). */
export function otherOwnSessions(devices: readonly DeviceTrustSummary[]): DeviceTrustSummary[] {
  return devices
    .filter((device) => !device.is_current)
    .sort(
      (a, b) =>
        Number(a.trust_level === "verified") - Number(b.trust_level === "verified") ||
        (b.last_seen_ts ?? 0) - (a.last_seen_ts ?? 0)
    );
}

/**
 * Where an account's other sessions can be signed out (#2304): the server's
 * account-management page, Koushi itself (Rust-enabled for native sessions on
 * servers without that page), or neither.
 */
export type OwnSessionsSignOutRoute = "server" | "koushi" | "none";

export function ownSessionsSignOutRoute(
  hasServerDestination: boolean,
  signOutCapability: "unknown" | "enabled" | "disabled"
): OwnSessionsSignOutRoute {
  if (hasServerDestination) {
    return "server";
  }
  return signOutCapability === "enabled" ? "koushi" : "none";
}

function sessionName(device: DeviceTrustSummary): string {
  return device.display_name?.trim() || device.device_id;
}

function OwnSessionRow({
  device,
  onSignOut,
  signOutDisabled = false
}: {
  device: DeviceTrustSummary;
  onSignOut?: (device: DeviceTrustSummary) => void;
  signOutDisabled?: boolean;
}) {
  const name = sessionName(device);
  return (
    <li className="own-session-row" data-trust-level={device.trust_level}>
      <span className="own-session-name">{name}</span>
      {name !== device.device_id ? <code className="own-session-id">{device.device_id}</code> : null}
      <span className="own-session-trust">{t(TRUST_LABEL[device.trust_level])}</span>
      {device.last_seen_ts !== null ? (
        <span className="own-session-last-seen">
          {t("ownSessions.lastSeen", {
            time: uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" }).format(
              device.last_seen_ts
            )
          })}
        </span>
      ) : null}
      {onSignOut ? (
        <button
          type="button"
          className="own-session-sign-out"
          onClick={() => onSignOut(device)}
          disabled={signOutDisabled}
          data-testid="own-session-sign-out"
        >
          {t("ownSessions.signOut")}
        </button>
      ) : null}
    </li>
  );
}

/**
 * The account's other sessions for Settings → Sessions. With `onSignOut`
 * (#2304) each row and the unverified ones as a group can be signed out; the
 * caller supplies it only when Rust enables sign-out in Koushi.
 */
export function OtherOwnSessionsList({
  devices,
  label,
  onSignOut,
  signOutDisabled = false
}: {
  devices: readonly DeviceTrustSummary[];
  label: string;
  onSignOut?: (targets: DeviceTrustSummary[]) => void;
  signOutDisabled?: boolean;
}) {
  const others = otherOwnSessions(devices);
  if (devices.length === 0) {
    return <p className="profile-settings-hint">{t("ownSessions.notChecked")}</p>;
  }
  if (others.length === 0) {
    return <p className="profile-settings-hint">{t("ownSessions.none")}</p>;
  }
  const unverified = others.filter((device) => device.trust_level !== "verified");
  return (
    <>
      {onSignOut && unverified.length > 0 ? (
        <div className="session-actions">
          <button
            type="button"
            className="trust-action-button danger"
            onClick={() => onSignOut(unverified)}
            disabled={signOutDisabled}
            data-testid="own-sessions-sign-out-unverified"
          >
            {t("ownSessions.signOutUnverified", { count: unverified.length })}
          </button>
        </div>
      ) : null}
      <ul className="own-session-list" aria-label={label}>
        {others.map((device) => (
          <OwnSessionRow
            key={device.device_id}
            device={device}
            onSignOut={onSignOut ? (target) => onSignOut([target]) : undefined}
            signOutDisabled={signOutDisabled}
          />
        ))}
      </ul>
    </>
  );
}

function signOutFailureText(kind: AuthFailureKind): string {
  switch (kind) {
    case "forbidden":
      return t("ownSessions.signOutWrongPassword");
    case "unsupported":
      return t("ownSessions.signOutUnsupported");
    case "rateLimited":
      return t("ownSessions.signOutRateLimited");
    default:
      return t("settings.accountManagementFailed");
  }
}

/**
 * #2304 / #2307: confirm signing out other sessions. When Rust reports the
 * session has password capability (`auth === "password"`), collect the account
 * password up front for the server's password challenge; when the session has
 * no password (`auth === "noPassword"`, SSO/token login), skip the password
 * field and go straight to `/delete_devices`. #2634: if Rust reports that the
 * server refused that bare request with a password challenge (`forbidden`),
 * show the field and submit again. The Device IDs come from the Rust-projected
 * list; the core re-validates them.
 */
export function SignOutOwnSessionsDialog({
  userId,
  targets,
  auth,
  accountManagement,
  onCancel,
  onSignOut
}: {
  userId: string;
  targets: readonly DeviceTrustSummary[];
  auth: OtherSessionsSignOutAuth;
  accountManagement: AccountManagementState;
  onCancel: () => void;
  onSignOut: (deviceIds: string[], password?: string) => void;
}) {
  const [serverAskedPassword, setServerAskedPassword] = useState(false);
  const [sentPassword, setSentPassword] = useState(false);
  const needsPassword = auth === "password" || serverAskedPassword;
  const passwordRef = useRef<HTMLInputElement>(null);
  const [hasPassword, setHasPassword] = useState(false);
  // The request id the store held when this dialog last submitted. Only a
  // newer request's state belongs to this attempt: a terminal state left by
  // an earlier sign-out must neither close nor unlock the dialog.
  const [baselineRequestId, setBaselineRequestId] = useState<number | null | undefined>(
    undefined
  );
  // Remounting the field clears the password without writing to the
  // IME-owned control.
  const [fieldGeneration, setFieldGeneration] = useState(0);

  const currentRequestId =
    accountManagement.kind === "idle" ? null : accountManagement.request_id;
  const submitted = baselineRequestId !== undefined;
  const ownAttempt =
    submitted &&
    accountManagement.kind !== "idle" &&
    accountManagement.operation === "signOutOtherSessions" &&
    (baselineRequestId === null || accountManagement.request_id > baselineRequestId);
  const working = ownAttempt && accountManagement.kind === "working";
  const succeeded = ownAttempt && accountManagement.kind === "succeeded";
  const failure =
    ownAttempt && accountManagement.kind === "failed" ? accountManagement.failureKind : null;
  const failedRequestId =
    ownAttempt && accountManagement.kind === "failed" ? accountManagement.request_id : null;
  // Waiting for this attempt to settle: the confirm button stays locked.
  // Cancel stays available, so a rejected or dropped request never traps
  // the user.
  const attemptSettled =
    ownAttempt &&
    (accountManagement.kind === "succeeded" || accountManagement.kind === "failed");
  const pending = submitted && !attemptSettled;
  const anotherOperationActive =
    !ownAttempt &&
    (accountManagement.kind === "working" || accountManagement.kind === "awaitingUia");

  useEffect(() => {
    if (failedRequestId !== null) {
      setBaselineRequestId(undefined);
      setHasPassword(false);
      setFieldGeneration((generation) => generation + 1);
    }
  }, [failedRequestId]);

  useEffect(() => {
    if (succeeded) {
      onCancel();
    }
  }, [succeeded, onCancel]);

  function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (pending) {
      return;
    }
    if (needsPassword) {
      const password = passwordRef.current?.value ?? "";
      if (!password) {
        return;
      }
      setHasPassword(false);
      setFieldGeneration((generation) => generation + 1);
      setBaselineRequestId(currentRequestId);
      setSentPassword(true);
      onSignOut(
        targets.map((device) => device.device_id),
        password
      );
      return;
    }
    setBaselineRequestId(currentRequestId);
    onSignOut(targets.map((device) => device.device_id));
  }

  const [lastFailure, setLastFailure] = useState<AuthFailureKind | null>(null);
  useEffect(() => {
    if (failure) {
      setLastFailure(failure);
    }
    if (failure === "forbidden") {
      setServerAskedPassword(true);
    }
  }, [failure]);
  useEffect(() => {
    if (pending) {
      setLastFailure(null);
    }
  }, [pending]);

  return (
    <ModalDialog
      title={t("ownSessions.signOutTitle", { userId })}
      className="confirmation-modal sign-out-own-sessions-modal"
      showCloseButton={false}
      onClose={onCancel}
    >
      <ImeSafeForm
        className="confirmation-content"
        onSubmit={submit}
        data-testid="sign-out-own-sessions-dialog"
      >
        <p>{t("ownSessions.signOutIntro", { count: targets.length })}</p>
        <ul className="own-session-list" aria-label={t("ownSessions.signOutList")}>
          {targets.map((device) => (
            <OwnSessionRow key={device.device_id} device={device} />
          ))}
        </ul>
        <p>{t("ownSessions.signOutConsequence")}</p>
        {needsPassword ? (
          <label className="profile-settings-field">
            <span>{t("ownSessions.signOutPassword")}</span>
            <SecureImeTextField
              key={fieldGeneration}
              ref={passwordRef}
              autoComplete="current-password"
              autoFocus
              disabled={pending}
              onInput={() => setHasPassword(Boolean(passwordRef.current?.value))}
              data-testid="sign-out-own-sessions-password"
            />
          </label>
        ) : (
          <p data-testid="sign-out-own-sessions-no-password">
            {t("ownSessions.signOutNoPassword")}
          </p>
        )}
        {working ? (
          <p className="settings-status-text" role="status">
            {t("ownSessions.signOutWorking")}
          </p>
        ) : null}
        {lastFailure ? (
          <p className="settings-status-text" role="alert" data-testid="sign-out-own-sessions-error">
            {lastFailure === "forbidden" && auth === "noPassword" && !sentPassword
              ? t("ownSessions.signOutPasswordRequired")
              : signOutFailureText(lastFailure)}
          </p>
        ) : null}
        <div className="dialog-actions">
          <button type="button" className="dialog-button" onClick={onCancel}>
            {t("action.cancel")}
          </button>
          <button
            type="submit"
            className="dialog-button danger"
            disabled={(needsPassword && !hasPassword) || pending || anotherOperationActive}
            data-testid="sign-out-own-sessions-confirm"
          >
            {t("ownSessions.signOutAction")}
          </button>
        </div>
      </ImeSafeForm>
    </ModalDialog>
  );
}

/**
 * #1505: the popup raised by an own-session check that found unverified
 * sessions. It names the account (display name, user ID, homeserver) so that,
 * with several accounts, the warning cannot be read as about another one.
 */
export function UnverifiedOwnSessionsDialog({
  account,
  userId,
  homeserver,
  alert,
  devices,
  signOutRoute,
  onReview,
  onLater
}: {
  account: string;
  userId: string;
  homeserver: string;
  alert: UnverifiedOwnSessionsAlert;
  devices: readonly DeviceTrustSummary[];
  signOutRoute: OwnSessionsSignOutRoute;
  onReview: () => void;
  onLater: () => void;
}) {
  const unverified = otherOwnSessions(devices).filter(
    (device) => device.trust_level !== "verified"
  );
  return (
    <ModalDialog
      title={t("ownSessions.title", { account })}
      className="confirmation-modal unverified-own-sessions-modal"
      showCloseButton={false}
      onClose={onLater}
    >
      <div className="confirmation-content">
        <p className="own-sessions-account">{t("ownSessions.account", { userId, homeserver })}</p>
        <p>
          {t("ownSessions.counts", {
            total: alert.total_sessions,
            unverified: alert.unverified_sessions
          })}
        </p>
        <ul className="own-session-list" aria-label={t("ownSessions.unverifiedList")}>
          {unverified.map((device) => (
            <OwnSessionRow key={device.device_id} device={device} />
          ))}
        </ul>
        <p>{t(EXPLAIN_BY_ROUTE[signOutRoute])}</p>
        <div className="dialog-actions">
          <button type="button" className="dialog-button" onClick={onLater}>
            {t("ownSessions.later")}
          </button>
          <button type="button" className="dialog-button is-primary" autoFocus onClick={onReview}>
            {t("ownSessions.review")}
          </button>
        </div>
      </div>
    </ModalDialog>
  );
}
