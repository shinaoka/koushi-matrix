import { type FormEvent, type RefObject } from "react";
import { KeyRound, ShieldAlert, ShieldCheck } from "lucide-react";
// Byte-identical mirror of the shipped app icon (src-tauri/icons/icon.svg),
// kept in sync by assets/koushiLogo.test.ts. Vite inlines it under the CSP `data:` img-src.
import koushiLogoUrl from "../assets/koushi-logo.svg";
import { t } from "../i18n/messages";
import type {
  AppError,
  AuthFailureKind,
  DelegatedAuthMethod,
  DesktopSnapshot,
  DisplayPlatform,
  LoginFlow,
  SessionState
} from "../domain/types";
import { ICON_SIZE } from "../app/uiShared";
import { ImeSafeForm, ImeTextField, SecureImeTextField } from "./ImeTextControl";
import { loginServerDisplayName } from "../app/loginServer";

export function RecoveryPanel({
  isBusy,
  secretFilled,
  secretInputRef,
  snapshot,
  onSecretPresenceChange,
  onSubmit
}: {
  isBusy: boolean;
  secretFilled: boolean;
  secretInputRef: RefObject<HTMLInputElement | null>;
  snapshot: DesktopSnapshot;
  onSecretPresenceChange: (value: boolean) => void;
  onSubmit: (event: FormEvent<HTMLFormElement>) => void;
}) {
  const primaryError = latestRecoveryError(snapshot.state.ui.errors);
  const session = snapshot.state.domain.session;

  return (
    <section className="recovery-panel-body" data-testid="recovery-panel">
      <ImeSafeForm className="recovery-panel-form" onSubmit={onSubmit}>
        <div className="auth-brand">
          <div className="auth-mark recovery-mark">
            <ShieldCheck size={ICON_SIZE.auth} />
          </div>
          <div>
            <h1>{t("auth.encryptionRecovery")}</h1>
            <p dir="auto">{session.user_id ?? t("auth.matrixAccount")}</p>
          </div>
        </div>
        <div className="recovery-summary">
          <KeyRound size={ICON_SIZE.control} />
          <div className="recovery-methods" aria-label={t("auth.supportedRecoveryMethods")}>
            {(session.recovery_methods ?? ["recoveryKey", "securityPhrase"]).map((method) => (
              <span className="recovery-chip" key={method}>
                {recoveryMethodLabel(method)}
              </span>
            ))}
          </div>
        </div>
        <label className="auth-field">
          <span>{t("auth.recoverySecret")}</span>
          <SecureImeTextField
            autoComplete="off"
            name="recoverySecret"
            ref={secretInputRef}
            spellCheck={false}
            onInput={(event) => onSecretPresenceChange(event.currentTarget.value.length > 0)}
          />
        </label>
        {primaryError ? (
          <div className="auth-error" role="alert">
            {primaryError.message}
          </div>
        ) : null}
        <button className="auth-submit" disabled={isBusy || !secretFilled} type="submit">
          {isBusy ? t("action.recovering") : t("action.recover")}
        </button>
      </ImeSafeForm>
    </section>
  );
}

export function SlidingSyncCapabilityBlockedScreen({
  isBusy,
  session,
  onRetry,
  onSignOut,
  onChangeHomeserver
}: {
  isBusy: boolean;
  session: Extract<SessionState, { kind: "capabilityBlocked" }>;
  onRetry: () => void;
  onSignOut: () => void;
  onChangeHomeserver: () => void;
}) {
  const message = slidingSyncCapabilityFailureLabel(session.failure);

  return (
    <main className="auth-screen" data-testid="sliding-sync-capability-blocked">
      <section className="auth-panel">
        <div className="auth-brand">
          <div className="auth-mark recovery-mark">
            <ShieldAlert size={ICON_SIZE.auth} />
          </div>
          <div>
            <h1>{t("slidingSync.blockedTitle")}</h1>
            <p dir="auto">{session.user_id ?? t("auth.matrixAccount")}</p>
          </div>
        </div>
        <div className="auth-error" role="alert">
          {message}
        </div>
        <div className="auth-session-summary">
          <span>{t("settings.homeserver")}</span>
          <strong dir="auto">{session.homeserver}</strong>
        </div>
        <button className="auth-submit" disabled={isBusy} type="button" onClick={onRetry}>
          {t("gate.retry")}
        </button>
        <button className="auth-secondary" disabled={isBusy} type="button" onClick={onChangeHomeserver}>
          {t("slidingSync.changeHomeserver")}
        </button>
        <button className="auth-secondary" disabled={isBusy} type="button" onClick={onSignOut}>
          {t("gate.signOut")}
        </button>
      </section>
    </main>
  );
}

function slidingSyncCapabilityFailureLabel(
  failure: Extract<SessionState, { kind: "capabilityBlocked" }>["failure"]
): string {
  switch (failure) {
    case "unreachable":
      return t("slidingSync.unreachable");
    case "invalidResponse":
      return t("slidingSync.invalidResponse");
    case "unsupported":
      return t("slidingSync.unsupported");
  }
}

export function AuthScreen({
  deviceName,
  effectiveServer,
  isBusy,
  matrixId,
  passwordFilled,
  passwordInputRef,
  serverOverride,
  snapshot,
  transportError,
  onCancel,
  onDeviceNameChange,
  onDiscoverLoginMethods,
  onMatrixIdChange,
  onPasswordPresenceChange,
  onServerOverrideChange,
  onStartOidcLogin,
  onCancelOidcLogin,
  browserAttemptPending,
  onSubmit
}: {
  deviceName: string;
  effectiveServer: string;
  isBusy: boolean;
  matrixId: string;
  passwordFilled: boolean;
  passwordInputRef: RefObject<HTMLInputElement | null>;
  serverOverride: string | null;
  snapshot: DesktopSnapshot;
  transportError?: string | null;
  onCancel?: () => void;
  onCancelOidcLogin: () => void;
  browserAttemptPending: boolean;
  onDeviceNameChange: (value: string) => void;
  onDiscoverLoginMethods: () => void;
  onMatrixIdChange: (value: string) => void;
  onPasswordPresenceChange: (value: boolean) => void;
  onServerOverrideChange: (value: string | null) => void;
  onStartOidcLogin: (method: DelegatedAuthMethod) => void;
  onSubmit: (event: FormEvent<HTMLFormElement>) => void;
}) {
  const primaryError = latestAuthError(snapshot.state.ui.errors);
  const session = snapshot.state.domain.session;
  const isLockedSession = session.kind === "locked";
  const auth = snapshot.state.domain.auth;
  // A locked session re-authenticates against its own homeserver; a new
  // sign-in only trusts discovery results for the server it currently targets,
  // so a stale result never offers single sign-on for a different server.
  const currentAuth =
    isLockedSession || (auth.kind !== "unknown" && auth.homeserver === effectiveServer)
      ? auth
      : null;
  const oidcFlow =
    currentAuth?.kind === "ready"
      ? currentAuth.flows.find((flow) => flow.kind === "oidc" || flow.kind === "sso")
      : undefined;
  const registrationUrl =
    currentAuth?.kind === "ready" ? currentAuth.delegated.registration_url : null;
  const passwordLoginAvailable =
    currentAuth?.kind !== "ready" || currentAuth.flows.some((flow) => flow.kind === "password");
  const defaultDeviceName = defaultDeviceNameForPlatform(
    snapshot.state.domain.locale_profile?.platform ?? "linux"
  );

  return (
    <main className="auth-screen" data-testid="auth-screen">
      <ImeSafeForm className="auth-panel" onSubmit={onSubmit}>
        <div className="auth-brand">
          <div className="auth-mark auth-logo-mark">
            {/* Decorative: the adjacent "Koushi" heading already names the brand. */}
            <img alt="" className="auth-logo" draggable={false} src={koushiLogoUrl} />
          </div>
          <div>
            <h1>{t("auth.matrixDesktop")}</h1>
            <p>{sessionLabel(session.kind)}</p>
          </div>
        </div>
        {transportError ? (
          <div className="auth-error" role="alert">
            {transportError}
          </div>
        ) : null}
        {isLockedSession ? (
          <>
            <div className="auth-session-summary">
              <span>{t("settings.matrixAccount")}</span>
              <strong dir="auto">{session.user_id ?? t("auth.matrixAccount")}</strong>
            </div>
            <label className="auth-field">
              <span>{t("auth.password")}</span>
              <SecureImeTextField
                autoComplete="current-password"
                name="password"
                ref={passwordInputRef}
                disabled={!passwordLoginAvailable}
                onInput={(event) => onPasswordPresenceChange(event.currentTarget.value.length > 0)}
              />
            </label>
            {primaryError ? (
              <div className="auth-error" role="alert">
                {authErrorMessage(primaryError)}
              </div>
            ) : null}
            <button
              className="auth-submit"
              disabled={isBusy || !passwordFilled || !passwordLoginAvailable}
              type="submit"
            >
              {isBusy ? t("auth.connecting") : t("auth.continue")}
            </button>
            {oidcFlow ? (
              <button
                className="auth-secondary"
                disabled={isBusy}
                type="button"
                onClick={() => onStartOidcLogin(oidcFlow.kind === "sso" ? "sso" : "oauth")}
              >
                {isBusy ? t("auth.connecting") : authFlowLabel(oidcFlow)}
              </button>
            ) : null}
          </>
        ) : (
          <>
            <label className="auth-field">
              <span>{t("auth.matrixId")}</span>
              <ImeTextField
                aria-label={t("auth.matrixId")}
                autoComplete="username"
                name="username"
                placeholder={t("auth.matrixIdPlaceholder")}
                spellCheck={false}
                value={matrixId}
                syncKey="login-username"
                onChange={(event) => onMatrixIdChange(event.target.value)}
              />
            </label>
            <p className="auth-field-help">{t("auth.matrixIdHelp")}</p>
            {serverOverride === null ? (
              <div className="auth-server-summary" data-testid="auth-server-summary">
                <div className="auth-server-summary-text">
                  <span>{t("auth.server")}</span>
                  <strong dir="auto">{loginServerDisplayName(effectiveServer)}</strong>
                </div>
                <button
                  className="auth-link-button auth-change-server"
                  type="button"
                  onClick={() => onServerOverrideChange(effectiveServer)}
                >
                  {t("auth.changeServer")}
                </button>
              </div>
            ) : (
              <div className="auth-server-override">
                <label className="auth-field">
                  <span>{t("settings.homeserver")}</span>
                  <ImeTextField
                    autoComplete="url"
                    name="homeserver"
                    spellCheck={false}
                    value={serverOverride}
                    syncKey="login-homeserver"
                    onChange={(event) => onServerOverrideChange(event.target.value)}
                  />
                </label>
                <button
                  className="auth-link-button"
                  type="button"
                  onClick={() => onServerOverrideChange(null)}
                >
                  {t("auth.useServerFromMatrixId")}
                </button>
              </div>
            )}
            <div className="auth-discovery" aria-live="polite">
              <div className="auth-flows">{authDiscoveryLabel(currentAuth ?? { kind: "unknown" })}</div>
              {currentAuth?.kind === "failed" ? (
                <button
                  className="auth-link-button"
                  disabled={isBusy || !effectiveServer}
                  type="button"
                  onClick={onDiscoverLoginMethods}
                >
                  {t("auth.checkLoginMethods")}
                </button>
              ) : null}
            </div>
            <label className="auth-field">
              <span>{t("auth.deviceName")}</span>
              <ImeTextField
                autoComplete="off"
                name="deviceName"
                placeholder={defaultDeviceName}
                spellCheck={false}
                value={deviceName}
                syncKey="login-device-name"
                onChange={(event) => onDeviceNameChange(event.target.value)}
              />
            </label>
            {oidcFlow ? (
              <div className="auth-sso">
                <button
                  className="auth-sso-button"
                  disabled={isBusy}
                  type="button"
                  onClick={() => onStartOidcLogin(oidcFlow.kind === "sso" ? "sso" : "oauth")}
                >
                  {isBusy
                    ? t("auth.connecting")
                    : t("auth.continueWithMethod", { method: authFlowLabel(oidcFlow) })}
                </button>
                <p className="auth-field-help">{t("auth.ssoHelp")}</p>
                {browserAttemptPending ? (
                  <button
                    className="auth-link-button auth-cancel-browser"
                    disabled={isBusy}
                    type="button"
                    onClick={onCancelOidcLogin}
                  >
                    {t("auth.cancelBrowserSignIn")}
                  </button>
                ) : null}
                {registrationUrl ? (
                  <a className="auth-create-account" href={registrationUrl}>
                    {t("auth.createAccount")}
                  </a>
                ) : null}
              </div>
            ) : null}
            {oidcFlow && passwordLoginAvailable ? (
              <div className="auth-divider" role="separator">
                <span>{t("auth.orSignInWithPassword")}</span>
              </div>
            ) : null}
            {passwordLoginAvailable ? (
              <label className="auth-field">
                <span>{t("auth.password")}</span>
                <SecureImeTextField
                  autoComplete="current-password"
                  name="password"
                  ref={passwordInputRef}
                  onInput={(event) => onPasswordPresenceChange(event.currentTarget.value.length > 0)}
                />
              </label>
            ) : (
              <p className="auth-field-help">{t("auth.passwordSignInUnavailable")}</p>
            )}
            {primaryError ? (
              <div className="auth-error" role="alert">
                {authErrorMessage(primaryError)}
                {primaryError.code === "login_failed" ? (
                  <p className="auth-error-help">{t("auth.loginFailureMatrixIdHint")}</p>
                ) : null}
              </div>
            ) : null}
            {passwordLoginAvailable ? (
              <button
                className={oidcFlow ? "auth-submit auth-submit-secondary" : "auth-submit"}
                disabled={isBusy || !effectiveServer || !matrixId.trim() || !passwordFilled}
                type="submit"
              >
                {isBusy ? t("auth.connecting") : t("auth.continue")}
              </button>
            ) : null}
            {onCancel ? (
              <button
                className="auth-secondary auth-cancel"
                disabled={isBusy}
                type="button"
                onClick={onCancel}
              >
                {t("action.cancel")}
              </button>
            ) : null}
          </>
        )}
      </ImeSafeForm>
    </main>
  );
}

// Prefer the Rust-classified reason so the visible copy names the cause
// (wrong credentials, rate limit, transport, store) instead of the generic
// fallback message (#1268).
function authErrorMessage(error: AppError): string {
  return error.reason ? authFailureLabel(error.reason) : error.message;
}

function latestAuthError(errors: AppError[]): AppError | undefined {
  return [...errors]
    .reverse()
    .find((error) =>
      error.code === "login_failed" ||
      error.code === "restore_failed" ||
      error.code === "sync_auth_required"
    );
}

function latestRecoveryError(errors: AppError[]): AppError | undefined {
  return [...errors].reverse().find((error) => error.code === "e2ee_recovery_failed");
}

function authDiscoveryLabel(auth: DesktopSnapshot["state"]["domain"]["auth"]) {
  switch (auth.kind) {
    case "discovering":
      return t("auth.checking");
    case "ready": {
      const labels = auth.flows.map(authFlowLabel);
      return labels.length ? labels.join(" / ") : t("auth.noLoginMethods");
    }
    case "failed":
      return authFailureLabel(auth.failureKind);
    case "unknown":
    default:
      return t("auth.notChecked");
  }
}

function authFlowLabel(flow: LoginFlow): string {
  if (flow.display_name) {
    return flow.display_name;
  }

  switch (flow.kind) {
    case "password":
      return t("auth.flowPassword");
    case "sso":
      return t("auth.flowSso");
    case "oidc":
      return t("auth.flowOidc");
    case "token":
      return t("auth.flowToken");
    default:
      return t("auth.flowUnknown");
  }
}

function authFailureLabel(kind: AuthFailureKind): string {
  switch (kind) {
    case "network":
      return t("auth.failureNetwork");
    case "unsupported":
      return t("auth.failureUnsupported");
    case "cancelled":
      return t("auth.notChecked");
    case "forbidden":
      return t("auth.failureForbidden");
    case "invalidCredentials":
      return t("auth.failureInvalidCredentials");
    case "rateLimited":
      return t("auth.failureRateLimited");
    case "store":
      return t("auth.failureStore");
    case "timeout":
      return t("auth.failureTimeout");
    case "sdk":
      return t("auth.failureSdk");
  }
}

function sessionLabel(kind: DesktopSnapshot["state"]["domain"]["session"]["kind"]) {
  switch (kind) {
    case "authenticating":
      return t("auth.connecting");
    case "needsRecovery":
      return t("auth.encryptionRecovery");
    case "recovering":
      return t("action.recovering");
    case "locked":
      return t("auth.sessionLocked");
    case "signedOut":
    default:
      return t("auth.signIn");
  }
}

function recoveryMethodLabel(
  method: NonNullable<DesktopSnapshot["state"]["domain"]["session"]["recovery_methods"]>[number]
) {
  switch (method) {
    case "recoveryKey":
      return t("auth.recoveryKey");
    case "securityPhrase":
      return t("auth.securityPhrase");
  }
}

function defaultDeviceNameForPlatform(platform: DisplayPlatform): string {
  switch (platform) {
    case "macos":
      return "Koushi on macOS";
    case "windows":
      return "Koushi on Windows";
    case "linux":
      return "Koushi on Linux";
  }
}
