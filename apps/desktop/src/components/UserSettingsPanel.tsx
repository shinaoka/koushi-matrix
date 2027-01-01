import { SessionAccessTokenSection } from "./user-settings/SessionAccessTokenSection";
import { secureBackupGateOperational } from "./SessionVerificationGate";
import { type FormEvent, type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import {
  Bell,
  Code2,
  Check,
  Edit3,
  EyeOff,
  ExternalLink,
  Image,
  Link,
  LogOut,
  Monitor,
  Users
} from "lucide-react";

import { uiDateTimeFormat } from "../domain/intlFormatCache";
import { settingsCategories, type SettingsCategoryId } from "../domain/settingsNavigation";
import { HelpContent } from "./HelpDialog";
import { t, type MessageId } from "../i18n/messages";
import { ImeSafeForm, ImeTextField } from "./ImeTextControl";
import { KeyboardSettingsContent } from "./KeyboardSettingsPanel";
import { SearchHistorySection } from "./user-settings/SearchHistorySection";
import { AiAssistantsSection } from "./user-settings/AiAssistantsSection";
import { AccountManagementSection } from "./user-settings/AccountManagementSection";
import {
  type AccountNotificationActions,
  AccountNotificationsLoadStatus,
  EmailNotificationsSection,
  NotificationCategoriesSection,
  noopAccountNotificationActions
} from "./user-settings/AccountNotificationsSections";
import { EntityAvatar } from "./Shell";
import { SecuritySection } from "./user-settings/SecuritySection";
import { MigrationSection } from "./user-settings/MigrationSection";
import {
  type NotificationDeliveryActions,
  NotificationDeliverySection,
  noopNotificationDeliveryActions
} from "./user-settings/NotificationDeliverySection";
import { TrustSection } from "./user-settings/TrustSection";
import { AppearanceControls, LanguageControls } from "./user-settings/AppearanceControls";
import { EmojiPickerSizeRow } from "./user-settings/EmojiPickerSizeRow";
import { QuickReactionsSection } from "./user-settings/QuickReactionsSection";
import { GifPickerSection } from "./user-settings/GifPickerSection";
import { ImagePacksSection } from "./user-settings/ImagePacksSection";
import { RoomHistorySection } from "./user-settings/RoomHistorySection";
import { writeClipboardText } from "./timeline/TimelineMessageBody";
import { useImagePacksRuntime } from "./CustomEmojiImage";
import { useGifPickerRuntime } from "./GifPickerRuntimeContext";
import { useAppStore } from "../domain/appStore";
import { DetailRow } from "./user-settings/SettingsStatusPrimitives";
import type { DeviceTrustSummary, DisplayDensity } from "../domain/types";
import {
  notificationPermissionPrompt,
  type NotificationPermission
} from "../domain/desktopNotification";
import type { ShortcutLabelProfile } from "../domain/shortcuts";
import { renderableThumbnailSourceUrl } from "../backend/linkMediaRuntime";
import { avatarInitial, currentSavedSession } from "../app/uiShared";
import { currentSessionStatusDetails } from "../domain/currentSessionStatus";
import type { RuntimeAlert } from "./Shell";
import { ModalDialog } from "./ModalDialog";
import {
  type OwnSessionsSignOutRoute,
  OtherOwnSessionsList,
  SignOutOwnSessionsDialog,
  ownSessionsSignOutRoute
} from "./ownSessions";
import { toExternalHttpUrl } from "../domain/externalLinks";
import type {
  AccountTabSummary,
  AccountManagementCapabilities,
  AccountManagementState,
  CatalogLocale,
  DesktopSnapshot,
  AccountNotificationsState,
  CurrentSessionStatusState,
  DisplaySettings,
  E2eeTrustState,
  DisplayPlatform,
  LocalEncryptionState,
  NotificationSettings,
  NotificationDeliveryState,
  RoomSummary,
  SavedSessionInfo,
  SearchCrawlerState,
  SettingsPatch,
  SettingsState,
  SessionStatusRefreshCommandTrigger,
  SecureBackupGateState,
  SecureBackupSetupIntent,
  SpaceSummary,
  ProfileState,
  WebViewSettings,
  WindowSettings
} from "../domain/types";

/** #1468: the Notifications page's source tabs, one per owner of a notification path. */
type NotificationTabId = "os" | "device" | "homeserver";

const SIGN_OUT_HINT_BY_ROUTE: Record<OwnSessionsSignOutRoute, MessageId> = {
  server: "ownSessions.signOutHint",
  koushi: "ownSessions.signOutHintInKoushi",
  none: "ownSessions.signOutHintOtherClient"
};

export function UserSettingsPanel({
  initialCategory = "account",
  settingsScope = "account",
  onSettingsScopeChange,
  onOpenAccountSettings,
  currentSession,
  currentSessionStatus = { status: "idle" },
  displayDensity = "comfortable",
  settings,
  searchCrawlerState,
  profile,
  e2eeTrust,
  secureBackupGate,
  onRetrySecureBackupInspection,
  localEncryption,
  platform,
  accountManagement,
  accountManagementCapabilities,
  keyboardLabelProfile,
  onUpdateSettings,
  onRebuildSearchIndex,
  onSetDisplayName,
  onSetAvatar,
  onBootstrapCrossSigning,
  onEnableKeyBackup,
  onChooseRoomKeyExportDestination,
  onChooseRoomKeyImportSource,
  onExportRoomKeys,
  onImportRoomKeys,
  onBootstrapSecureBackup,
  onChangeSecureBackupPassphrase,
  onSaveSecureBackupRecoveryKey,
  onConfirmSecureBackupRecoveryKeySaved,
  onAcceptVerification,
  onConfirmSasVerification,
  onCancelVerification,
  onResetIdentity,
  onCancelIdentityReset,
  onSubmitIdentityResetPassword,
  onSubmitIdentityResetOAuth,
  onRetrieveSessionAccessToken,
  sessionAccessTokenAvailable = false,
  sessionAccessTokenEpoch = 0,
  onProbeLocalEncryption,
  onResetLocalData,
  onLogout,
  onOpenRecovery,
  onLoadAccountManagementCapabilities,
  onRefreshCurrentSessionStatus = (_trigger: SessionStatusRefreshCommandTrigger) => undefined,
  canRestartSync = false,
  onRestartSync = () => undefined,
  settingsBusy = false,
  runtimeAlerts = [],
  runtimeAlertRetrying = false,
  onRetryRuntimeAlert = () => undefined,
  catalogLocale = "en",
  onChangePassword,
  onDeactivateAccount,
  onSignOutOtherSessions = () => undefined,
  onSubmitAccountManagementUia,
  onStartCrawlRoom,
  onStopCrawlRoom,
  onDisplayDensityChange = () => undefined,
  accountManagementUrl = null,
  onManageAccount = () => undefined,
  accountNotifications = defaultAccountNotificationsState,
  accountNotificationActions = noopAccountNotificationActions,
  notificationDelivery = defaultNotificationDeliveryState,
  notificationDeliveryActions = noopNotificationDeliveryActions,
  notificationPermission,
  rooms,
  spaces,
  accountTabs = []
}: {
  initialCategory?: SettingsCategoryId;
  settingsScope?: "account" | "app";
  onSettingsScopeChange?: (scope: "account" | "app") => void;
  /** Selects that account's tab and opens its account settings. */
  onOpenAccountSettings?: (tabId: string) => void;
  currentSession: SavedSessionInfo | null;
  currentSessionStatus?: CurrentSessionStatusState;
  displayDensity?: DisplayDensity;
  /** @deprecated Account selection belongs to the persistent account tabs. */
  savedSessions?: SavedSessionInfo[];
  settings: SettingsState;
  searchCrawlerState?: SearchCrawlerState;
  profile: ProfileState;
  e2eeTrust: E2eeTrustState;
  /** Account-level secure-backup gate for the row's account truth (#1201). */
  secureBackupGate?: SecureBackupGateState;
  /**
   * #2086: re-check Secure Backup from Settings, the same command the
   * send-blocked notice offers, so both surfaces act on the same gate.
   */
  onRetrySecureBackupInspection?: () => void;
  localEncryption: LocalEncryptionState;
  platform: DisplayPlatform;
  /**
   * Rust-resolved effective catalog locale from the current snapshot. Production
   * callers pass `domain.locale_profile.catalog_locale`; the fallback only keeps
   * direct component tests simple. Never read the global catalog here.
   */
  catalogLocale?: CatalogLocale;
  accountManagement: AccountManagementState;
  accountManagementCapabilities: AccountManagementCapabilities;
  keyboardLabelProfile?: ShortcutLabelProfile;
  onUpdateSettings: (patch: SettingsPatch) => Promise<void>;
  onRebuildSearchIndex?: () => void;
  onSetDisplayName: (displayName: string | null) => void;
  onSetAvatar: (file: File) => void;
  onBootstrapCrossSigning: () => void;
  onEnableKeyBackup: () => void;
  onChooseRoomKeyExportDestination: () => Promise<string | null>;
  onChooseRoomKeyImportSource: () => Promise<string | null>;
  onExportRoomKeys: (destinationPath: string, passphrase: string) => void;
  onImportRoomKeys: (sourcePath: string, passphrase: string) => void;
  onBootstrapSecureBackup: (passphrase: string | null, intent: SecureBackupSetupIntent) => void;
  onChangeSecureBackupPassphrase: (oldSecret: string, newPassphrase: string) => void;
  onSaveSecureBackupRecoveryKey?: (revealRequestId: number) => Promise<void>;
  onConfirmSecureBackupRecoveryKeySaved?: (revealRequestId: number) => void | Promise<void>;
  onAcceptVerification: (flowId: number) => void;
  onConfirmSasVerification: (flowId: number) => void;
  onCancelVerification: (flowId: number) => void;
  onResetIdentity: () => void;
  onCancelIdentityReset: (flowId: number) => void;
  onSubmitIdentityResetPassword: (flowId: number, password: string) => void;
  onSubmitIdentityResetOAuth: (flowId: number) => void;
  onRetrieveSessionAccessToken?: () => Promise<import("../backend/desktopApi").SessionAccessTokenReply>;
  sessionAccessTokenAvailable?: boolean;
  sessionAccessTokenEpoch?: number;
  onProbeLocalEncryption: () => void;
  onResetLocalData: () => void;
  onLogout: () => void;
  onOpenRecovery: () => void;
  /** @deprecated Account selection belongs to the persistent account tabs. */
  onSwitchAccount?: (session: SavedSessionInfo) => void;
  onLoadAccountManagementCapabilities: () => void;
  onRefreshCurrentSessionStatus?: (trigger: SessionStatusRefreshCommandTrigger) => void;
  canRestartSync?: boolean;
  onRestartSync?: () => void;
  settingsBusy?: boolean;
  runtimeAlerts?: RuntimeAlert[];
  runtimeAlertRetrying?: boolean;
  onRetryRuntimeAlert?: (kind: RuntimeAlert["kind"]) => void;
  onChangePassword: (newPassword: string) => void;
  onDeactivateAccount: (eraseData: boolean, password: string) => void;
  onSignOutOtherSessions?: (deviceIds: string[], password?: string) => void;
  onSubmitAccountManagementUia: (flowId: number, password: string) => void;
  onStartCrawlRoom?: (roomId: string) => void;
  onStopCrawlRoom?: (roomId: string) => void;
  onDisplayDensityChange?: (density: DisplayDensity) => void;
  accountManagementUrl?: string | null;
  onManageAccount?: () => void;
  accountNotifications?: AccountNotificationsState;
  accountNotificationActions?: AccountNotificationActions;
  /** #1427: the selected account's runtime state for this device's notification delivery. */
  notificationDelivery?: NotificationDeliveryState;
  notificationDeliveryActions?: NotificationDeliveryActions;
  /** #1868: what the OS actually authorizes; the switch only stores the preference. */
  notificationPermission?: NotificationPermission;
  rooms?: RoomSummary[];
  spaces?: SpaceSummary[];
  /** App scope: the account tabs that label MCP assistant permissions (#1536). */
  accountTabs?: readonly AccountTabSummary[];
}) {
  const [signOutTargets, setSignOutTargets] = useState<DeviceTrustSummary[] | null>(null);
  const imagePacksRuntime = useImagePacksRuntime();
  const gifPickerRuntime = useGifPickerRuntime();
  const storeImagePacks = useAppStore((state) => state.snapshot?.state.domain.image_packs);
  const effectiveImagePacks = storeImagePacks ?? {
    load: { kind: "idle" as const },
    room_packs: {},
    thumbnails: {},
    operation: { kind: "idle" as const },
    pending_mutations: [],
    resolved: {
      default: { emoticon_sections: [], sticker_sections: [], mxc_lookup: {} },
      by_room: {}
    }
  };
  const signOutCapability = accountManagementCapabilities.sign_out_other_sessions;
  const signOutRoute = ownSessionsSignOutRoute(
    toExternalHttpUrl(accountManagementUrl) !== null,
    signOutCapability.kind
  );
  const signOutAuth =
    signOutRoute === "koushi" && signOutCapability.kind === "enabled"
      ? signOutCapability.auth
      : null;
  const closeSignOutDialog = useCallback(() => setSignOutTargets(null), []);
  const sessionStatusRefreshOwnerRef = useRef<string | null>(null);
  useEffect(() => {
    const owner = currentSession ? sessionKey(currentSession) : null;
    if (sessionStatusRefreshOwnerRef.current !== owner) {
      sessionStatusRefreshOwnerRef.current = null;
    }
    if (
      owner &&
      currentSessionStatus.status === "idle" &&
      sessionStatusRefreshOwnerRef.current !== owner
    ) {
      sessionStatusRefreshOwnerRef.current = owner;
      onRefreshCurrentSessionStatus("open");
    }
  }, [currentSession, currentSessionStatus.status, onRefreshCurrentSessionStatus]);
  const selectedTheme = settings.values.appearance.theme;
  const selectedLocale = settings.values.locale;
  const selectedFont = settings.values.typography.font;
  const selectedEmoji = settings.values.typography.emoji;
  const selectedNotifications = settings.values.notifications;
  const selectedDisplay = settings.values.display;
  const selectedWindow = settings.values.window;
  const selectedWebView = settings.values.webview;
  // macOS hides on close unconditionally (overview.md, "Desktop Window
  // Lifecycle And Tray"), so the setting has nothing to control there.
  const closeToTrayIsConfigurable = platform !== "macos";
  // Periodic (every 15 minutes) WKWebsiteDataTypeMemoryCache clearing is a
  // macOS WKWebView mitigation (#2394, #2466) and is not exposed on Windows or Linux.
  const webKitMemoryCacheClearIsConfigurable = platform === "macos";
  const isSaving = settings.persistence.kind === "saving";
  const [displayNameDraft, setDisplayNameDraft] = useState(profile.own.display_name ?? "");
  const visibleCategories = settingsCategories.filter((category) =>
    settingsScope === "app"
      ? ["appearance", "preferences", "keyboard", "search", "assistants", "help"].includes(category.id)
      : ["account", "sessions", "notifications", "privacy", "encryption", "search"].includes(category.id)
  );
  const initialVisibleCategory = visibleCategories.some((category) => category.id === initialCategory)
    ? initialCategory
    : visibleCategories[0]?.id ?? initialCategory;
  const [activeCategory, setActiveCategory] = useState<SettingsCategoryId>(initialVisibleCategory);
  // Source tabs for account notification settings. The homeserver tab requires
  // a current account session.
  const homeserverNotificationsAvailable = settingsScope !== "app" && Boolean(currentSession);
  const notificationTabs: { id: NotificationTabId; label: MessageId }[] = [
    { id: "os", label: "settings.notificationsOs" },
    { id: "device", label: "settings.notificationDelivery" },
    ...(homeserverNotificationsAvailable
      ? [{ id: "homeserver" as const, label: "settings.notificationsTabHomeserver" as const }]
      : [])
  ];
  const [notificationTab, setNotificationTab] = useState<NotificationTabId>("os");
  const activeNotificationTab = notificationTabs.some((tab) => tab.id === notificationTab)
    ? notificationTab
    : notificationTabs[0].id;
  function notificationPanelProps(id: NotificationTabId) {
    // With a single source there is no tablist, so the panel is a plain region.
    return notificationTabs.length > 1
      ? {
          role: "tabpanel",
          "aria-labelledby": `notifications-tab-${id}`,
          hidden: activeNotificationTab !== id,
          tabIndex: 0,
          className: "settings-notifications-panel"
        }
      : { className: "settings-notifications-panel" };
  }
  const contentRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!visibleCategories.some((category) => category.id === activeCategory)) {
      setActiveCategory(visibleCategories[0]?.id ?? initialCategory);
    }
  }, [activeCategory, initialCategory, settingsScope, visibleCategories]);
  useEffect(() => { if (contentRef.current) contentRef.current.scrollTop = 0; }, [activeCategory]);
  // Opening the Notifications page re-reads the account's server-owned
  // notification settings (read-only; it never writes rules or pushers), so
  // changes made in other clients are reflected on every visit.
  const notificationsOwner =
    activeCategory === "notifications" && currentSession ? sessionKey(currentSession) : null;
  const loadAccountNotifications = accountNotificationActions.load;
  useEffect(() => {
    if (notificationsOwner) {
      loadAccountNotifications();
    }
  }, [notificationsOwner, loadAccountNotifications]);
  const avatarInputRef = useRef<HTMLInputElement | null>(null);
  const profileBusy = profile.update.kind !== "idle";
  const displayNameBusy = profile.update.kind === "settingDisplayName";
  const avatarBusy = profile.update.kind === "settingAvatar";
  const profileAvatarUrl = avatarSourceUrl(profile.own.avatar);
  const profileInitial = avatarInitial(
    profile.own.display_name?.trim() || currentSession?.user_id
  );
  const currentSessionDetails = currentSessionStatusDetails(currentSessionStatus);

  useEffect(() => {
    setDisplayNameDraft(profile.own.display_name ?? "");
  }, [profile.own.display_name]);

  function submitDisplayName(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (profileBusy) {
      return;
    }
    const trimmed = displayNameDraft.trim();
    onSetDisplayName(trimmed.length > 0 ? trimmed : null);
  }

  function selectAvatarFile(file: File | null) {
    if (!file || avatarBusy) {
      return;
    }
    onSetAvatar(file);
  }

  return (
    <section
      className="settings-panel user-settings-panel"
      aria-label={t(settingsScope === "app" ? "settings.appSettings" : "settings.accountSettings")}
    >
      <nav className="settings-category-list" role="tablist" aria-label={t("settings.categories")} aria-orientation="vertical">
        <div className="settings-scope-heading">
          <strong>{t(settingsScope === "app" ? "settings.appSettings" : "settings.accountSettings")}</strong>
          {settingsScope !== "app" && currentSession ? (
            <div className="settings-account-owner">
              <EntityAvatar
                avatar={profile.own.avatar}
                className="settings-account-owner-avatar"
                colorSeed={currentSession.user_id}
                fallback={profileInitial}
                sourceUrl={profileAvatarUrl}
              />
              <span>{currentSession.user_id}</span>
            </div>
          ) : null}
        </div>
        {visibleCategories.map((category, index) => (
          <button
            key={category.id}
            id={`settings-tab-${category.id}`}
            role="tab"
            type="button"
            aria-selected={activeCategory === category.id}
            aria-controls={`settings-page-${category.id}`}
            tabIndex={activeCategory === category.id ? 0 : -1}
            onClick={() => setActiveCategory(category.id)}
            onKeyDown={(event) => {
              const next = event.key === "ArrowDown" ? (index + 1) % visibleCategories.length
                : event.key === "ArrowUp" ? (index + visibleCategories.length - 1) % visibleCategories.length
                : event.key === "Home" ? 0 : event.key === "End" ? visibleCategories.length - 1 : null;
              if (next !== null) {
                event.preventDefault();
                setActiveCategory(visibleCategories[next].id);
                document.getElementById(`settings-tab-${visibleCategories[next].id}`)?.focus();
              }
            }}
          >{t(category.label)}</button>
        ))}
        {onSettingsScopeChange ? (
          <button
            className="settings-scope-switch"
            type="button"
            disabled={settingsScope === "app" && !currentSession}
            onClick={() => onSettingsScopeChange(settingsScope === "app" ? "account" : "app")}
          >
            {t(settingsScope === "app" ? "settings.accountSettings" : "settings.appSettings")}
          </button>
        ) : null}
      </nav>
      <div className="settings-category-content" ref={contentRef}>
        <div id="settings-page-account" role="tabpanel" aria-labelledby="settings-tab-account" className="settings-category" hidden={activeCategory !== "account"} tabIndex={0}>
          <section id="settings-general" className="settings-section" aria-label={t("settings.profile")}>
            <h3>{t("settings.profile")}</h3>
            <div className="profile-settings">
              <EntityAvatar
                avatar={profile.own.avatar}
                className="profile-settings-avatar"
                colorSeed={currentSession?.user_id}
                fallback={profileInitial}
                sourceUrl={profileAvatarUrl}
              />
              <ImeSafeForm className="profile-settings-form" onSubmit={submitDisplayName}>
                <label className="profile-settings-field">
                  <span>{t("settings.profileDisplayName")}</span>
                  <ImeTextField
                    value={displayNameDraft}
                    syncKey={currentSession?.user_id ?? "profile-display-name"}
                    placeholder={t("settings.profileDisplayNamePlaceholder")}
                    disabled={profileBusy}
                    onChange={(event) => setDisplayNameDraft(event.currentTarget.value)}
                  />
                </label>
                <div className="profile-settings-actions">
                  <button
                    className="profile-settings-action"
                    type="submit"
                    disabled={profileBusy}
                  >
                    <Check size={14} />
                    <span>
                      {displayNameBusy ? t("settings.profileSavingDisplayName") : t("settings.profileUpdate")}
                    </span>
                  </button>
                  <input
                    ref={avatarInputRef}
                    className="sr-only"
                    type="file"
                    accept="image/png,image/jpeg,image/webp,image/gif"
                    onChange={(event) => {
                      selectAvatarFile(event.currentTarget.files?.[0] ?? null);
                      event.currentTarget.value = "";
                    }}
                  />
                  <button
                    className="profile-settings-action"
                    type="button"
                    disabled={profileBusy}
                    onClick={() => avatarInputRef.current?.click()}
                  >
                    <Image size={14} />
                    <span>
                      {avatarBusy ? t("settings.profileSavingAvatar") : t("settings.profileUploadAvatar")}
                    </span>
                  </button>
                </div>
              </ImeSafeForm>
            </div>
          </section>
          <AccountManagementSection
            accountManagement={accountManagement}
            accountManagementCapabilities={accountManagementCapabilities}
            accountManagementUrl={accountManagementUrl}
            currentSession={currentSession}
            onLoadAccountManagementCapabilities={onLoadAccountManagementCapabilities}
            onChangePassword={onChangePassword}
            onDeactivateAccount={onDeactivateAccount}
            onManageAccount={onManageAccount}
            onSubmitAccountManagementUia={onSubmitAccountManagementUia}
          />
          {settingsScope === "account" && imagePacksRuntime.createImagePack ? (
            <ImagePacksSection
              imagePacks={effectiveImagePacks}
              rooms={rooms ?? []}
              exportedPack={imagePacksRuntime.exportedPack ?? null}
              onRefresh={(roomId) => imagePacksRuntime.listImagePacks?.(roomId)}
              onLoadRoomPacks={(roomId) => imagePacksRuntime.loadRoomImagePacks?.(roomId)}
              onCreatePack={(scope, displayName, attribution, usage) =>
                imagePacksRuntime.createImagePack?.(scope, displayName, attribution, usage)
              }
              onDeletePack={(scope) => imagePacksRuntime.deleteImagePack?.(scope)}
              onAddImage={(scope, shortcode, body, usage, source) =>
                imagePacksRuntime.addImagePackImage?.(scope, shortcode, body, usage, source)
              }
              onRemoveImage={(scope, shortcode) =>
                imagePacksRuntime.removeImagePackImage?.(scope, shortcode)
              }
              onSetShortcode={(scope, oldShortcode, newShortcode) =>
                imagePacksRuntime.setImagePackShortcode?.(scope, oldShortcode, newShortcode)
              }
              onImportPack={(scope, json, replace) =>
                imagePacksRuntime.importImagePack?.(scope, json, replace)
              }
              onExportPack={(scope) => imagePacksRuntime.exportImagePack?.(scope)}
            />
          ) : null}
        </div>
        <div id="settings-page-sessions" role="tabpanel" aria-labelledby="settings-tab-sessions" className="settings-category" hidden={activeCategory !== "sessions"} tabIndex={0}>
          <section
            id="settings-session"
            className="settings-section"
            aria-label={t("settings.session")}
          >
            <h3>{t("settings.session")}</h3>
            <div className="settings-detail-list">
              <DetailRow label={t("settings.homeserver")} value={currentSession?.homeserver ?? t("settings.notRestored")} />
              <DetailRow label={t("settings.userId")} value={currentSession?.user_id ?? t("settings.notRestored")} />
              <DetailRow label={t("settings.device")} value={currentSession?.device_id ?? t("settings.notRestored")} />
              <DetailRow
                label={t("sessionStatus.authentication")}
                value={currentSessionAuthenticationLabel(currentSessionDetails?.authentication_method)}
              />
              <DetailRow
                label={t("sessionStatus.sync")}
                value={currentSessionSyncLabel(currentSessionDetails?.sync_state)}
              />
              <DetailRow
                label={t("sessionStatus.title")}
                value={currentSessionCheckLabel(currentSessionStatus)}
              />
              <DetailRow
                label={t("sessionStatus.deviceName")}
                value={currentSessionDetails?.device_display_name ?? t("sessionStatus.unavailable")}
              />
              <DetailRow
                label={t("sessionStatus.verification")}
                value={currentSessionVerificationLabel(currentSessionDetails?.verification)}
              />
              <DetailRow
                label={t("sessionStatus.ownerCrossSigning")}
                value={currentSessionCrossSigningLabel(currentSessionDetails?.is_cross_signed_by_owner)}
              />
              <DetailRow
                label={t("sessionStatus.identity")}
                value={currentSessionIdentityLabel(currentSessionDetails?.own_identity_verification)}
              />
              <DetailRow
                label={t("sessionStatus.keyBackup")}
                // #2086: the same truth as the send-blocked notice. A session
                // check can predate a failed inspection, so the gate decides
                // while it is not usable.
                value={
                  secureBackupGate && !secureBackupGateOperational(secureBackupGate)
                    ? t("sessionStatus.backupNotReady")
                    : currentSessionBackupLabel(currentSessionDetails?.key_backup)
                }
              />
              <DetailRow
                label={t("sessionStatus.lastChecked")}
                value={currentSessionDetails
                  ? uiDateTimeFormat({ dateStyle: "medium", timeStyle: "short" })
                      .format(currentSessionDetails.checked_at_ms)
                  : t("sessionStatus.unavailable")}
              />
              <DetailRow label={t("settings.localStoreLabel")} value={t("settings.localStore")} />
            </div>
            {settingsScope === "account" && activeCategory === "sessions" && currentSession && onRetrieveSessionAccessToken ? (
              <SessionAccessTokenSection
                sessionKey={`${sessionKey(currentSession)}:${sessionAccessTokenEpoch}`}
                homeserver={currentSession.homeserver} userId={currentSession.user_id}
                deviceId={currentSession.device_id} available={sessionAccessTokenAvailable}
                retrieve={onRetrieveSessionAccessToken}
              />
            ) : null}
            {currentSessionStatus.status === "failed" ? (
              <p className="session-status-failure">
                {currentSessionFailureLabel(currentSessionStatus.kind)}
              </p>
            ) : null}
            {runtimeAlerts.length ? (
              <section className="runtime-alerts" aria-label={t("sessionStatus.runtimeWarnings")}>
                <h4>{t("sessionStatus.runtimeWarnings")}</h4>
                <ul>
                  {runtimeAlerts.map((alert) => (
                    <li key={alert.kind} data-runtime-alert-severity={alert.severity}>
                      <strong>{alert.title}</strong>
                      <p>{alert.detail}</p>
                      {alert.retryable ? (
                        <button
                          type="button"
                          disabled={alert.kind === "secureBackup" ? runtimeAlertRetrying : settingsBusy}
                          onClick={() => onRetryRuntimeAlert(alert.kind)}
                        >
                          {alert.kind === "secureBackup" ? t("gate.secureBackupRetry") : t("sessionStatus.retry")}
                        </button>
                      ) : null}
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}
            <div className="profile-settings-actions">
              <button
                className="profile-settings-action"
                type="button"
                disabled={!currentSession || currentSessionStatus.status === "checking"}
                onClick={() => onRefreshCurrentSessionStatus("manual")}
              >
                <span>{currentSessionStatus.status === "checking"
                  ? t("sessionStatus.checking")
                  : currentSessionStatus.status === "failed"
                    ? t("sessionStatus.retry")
                    : t("sessionStatus.recheck")}</span>
              </button>
              {canRestartSync ? (
                <button
                  className="profile-settings-action"
                  type="button"
                  disabled={!currentSession || settingsBusy}
                  onClick={onRestartSync}
                >
                  <span>{t("action.restartSync")}</span>
                </button>
              ) : null}
              <button
                className="profile-settings-action"
                type="button"
                disabled={!currentSession?.device_id}
                onClick={() => {
                  if (currentSession?.device_id) {
                    void writeClipboardText(currentSession.device_id).catch(() => undefined);
                  }
                }}
              >
                <span>{t("sessionStatus.copyDeviceId")}</span>
              </button>
              {toExternalHttpUrl(accountManagementUrl) ? (
                <button
                  className="profile-settings-action"
                  type="button"
                  onClick={onManageAccount}
                  title={t("settings.manageAccountHint")}
                >
                  <ExternalLink size={14} aria-hidden="true" />
                  <span>{t("settings.manageAccount")}</span>
                </button>
              ) : null}
              <button
                className="profile-settings-action"
                type="button"
                disabled={!currentSession}
                onClick={onLogout}
              >
                <LogOut size={14} />
                {/* #1504: name the account so this can't read as "sign out of everything". */}
                <span>
                  {currentSession
                    ? t("settings.signOutAccount", { account: currentSession.user_id })
                    : t("settings.signOut")}
                </span>
              </button>
            </div>
          </section>
          <section
            id="settings-other-sessions"
            className="settings-section"
            aria-label={t("ownSessions.otherSessions")}
          >
            <h3>{t("ownSessions.otherSessions")}</h3>
            <OtherOwnSessionsList
              devices={e2eeTrust.devices}
              label={t("ownSessions.otherSessions")}
              onSignOut={signOutRoute === "koushi" ? setSignOutTargets : undefined}
              signOutDisabled={
                accountManagement.kind === "working" || accountManagement.kind === "awaitingUia"
              }
            />
            <p className="profile-settings-hint">{t(SIGN_OUT_HINT_BY_ROUTE[signOutRoute])}</p>
            {signOutTargets && currentSession && signOutAuth ? (
              <SignOutOwnSessionsDialog
                userId={currentSession.user_id}
                targets={signOutTargets}
                auth={signOutAuth}
                accountManagement={accountManagement}
                onCancel={closeSignOutDialog}
                onSignOut={onSignOutOtherSessions}
              />
            ) : null}
          </section>
        </div>
        <div id="settings-page-appearance" role="tabpanel" aria-labelledby="settings-tab-appearance" className="settings-category" hidden={activeCategory !== "appearance"} tabIndex={0}>
          <section className="settings-section" aria-label={t("settings.language")}>
            <LanguageControls catalogLocale={catalogLocale} selectedLocale={selectedLocale} onUpdateSettings={onUpdateSettings} />
          </section>
          <section id="settings-appearance" className="settings-section" aria-label={t("settings.appearance")}>
            <div className="settings-section-heading">
              <h3>{t("settings.appearance")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
            <AppearanceControls
              displayDensity={displayDensity}
              selectedEmoji={selectedEmoji}
              selectedFont={selectedFont}
              selectedTheme={selectedTheme}
              onDisplayDensityChange={onDisplayDensityChange}
              onUpdateSettings={onUpdateSettings}
            />
          </section>
        </div>
        <div id="settings-page-notifications" role="tabpanel" aria-labelledby="settings-tab-notifications" className="settings-category" hidden={activeCategory !== "notifications"} tabIndex={0}>
          <section id="settings-notifications" className="settings-section" aria-label={t("settings.notifications")}>
            <div className="settings-section-heading">
              <h3>{t("settings.notifications")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
          </section>
          {/*
            #1460, #1468: three owners, one tab each, in the order a notification leaves: the
            OS alert this device shows, what Koushi itself sends from this device, and what the
            homeserver sends for every device on the account. The app-scoped dialog has no
            account, so it has no homeserver tab. Every panel stays mounted; only the selected
            one is shown, and which one is selected is this panel's own ephemeral state.
          */}
          {notificationTabs.length > 1 ? (
            <div className="settings-subtab-list" role="tablist" aria-label={t("settings.notificationsTabList")}>
              {notificationTabs.map((tab, index) => (
                <button
                  key={tab.id}
                  id={`notifications-tab-${tab.id}`}
                  className="settings-subtab"
                  role="tab"
                  type="button"
                  aria-selected={activeNotificationTab === tab.id}
                  aria-controls={`notifications-panel-${tab.id}`}
                  tabIndex={activeNotificationTab === tab.id ? 0 : -1}
                  data-testid={`notifications-tab-${tab.id}`}
                  onClick={() => setNotificationTab(tab.id)}
                  onKeyDown={(event) => {
                    const count = notificationTabs.length;
                    const next = event.key === "ArrowRight" ? (index + 1) % count
                      : event.key === "ArrowLeft" ? (index + count - 1) % count
                      : event.key === "Home" ? 0 : event.key === "End" ? count - 1 : null;
                    if (next !== null) {
                      event.preventDefault();
                      setNotificationTab(notificationTabs[next].id);
                      document.getElementById(`notifications-tab-${notificationTabs[next].id}`)?.focus();
                    }
                  }}
                >{t(tab.label)}</button>
              ))}
            </div>
          ) : null}
          <div
            id="notifications-panel-os"
            {...notificationPanelProps("os")}
          >
            <section
              id="settings-notifications-os"
              className="settings-section"
              aria-label={t("settings.notificationsOs")}
              data-testid="notifications-os"
            >
              <div className="settings-section-heading">
                <div>
                  <h3>{t("settings.notificationsOs")}</h3>
                  <p>{t("settings.notificationsOsDescription")}</p>
                </div>
              </div>
              <div className="settings-toggle-list">
                {settingsScope !== "app" ? (
                  <>
                    <NotificationSettingToggle
                      label={t("settings.notificationDesktop")}
                      description={t("settings.notificationDesktopDescription")}
                      settingKey="desktop_notifications"
                      current={selectedNotifications}
                      onSelect={onUpdateSettings}
                      icon={<Bell size={15} aria-hidden="true" />}
                    />
                    {/* #1868: the switch is the stored preference; this says what the OS will do. */}
                    <NotificationOsPermissionNotice
                      notificationPermission={notificationPermission}
                      desktopNotificationsEnabled={selectedNotifications.desktop_notifications}
                    />
                    <NotificationSettingToggle
                      label={t("settings.notificationMessagePreviews")}
                      description={t("settings.notificationMessagePreviewsDescription")}
                      settingKey="message_previews"
                      current={selectedNotifications}
                      onSelect={onUpdateSettings}
                      icon={<Bell size={15} aria-hidden="true" />}
                    />
                  </>
                ) : null}
                {settingsScope === "account" ? (
                  <>
                    <NotificationSettingToggle
                      label={t("settings.notificationSound")}
                      settingKey="sound"
                      current={selectedNotifications}
                      onSelect={onUpdateSettings}
                      icon={<Bell size={15} aria-hidden="true" />}
                    />
                    <NotificationSettingToggle
                      label={t("settings.notificationBadges")}
                      settingKey="badges"
                      current={selectedNotifications}
                      onSelect={onUpdateSettings}
                      icon={<Bell size={15} aria-hidden="true" />}
                    />
                  </>
                ) : null}
              </div>
            </section>
          </div>
          <div
            id="notifications-panel-device"
            {...notificationPanelProps("device")}
          >
            {/*
              Delivery belongs to the selected account, like every other notification control.
            */}
            <NotificationDeliverySection
              delivery={settings.values.delivery}
              state={notificationDelivery}
              rooms={rooms}
              spaces={spaces}
              actions={notificationDeliveryActions}
              // #1427: the keyword rules are account state the page already loads, so the
              // device section renders that projection. No account snapshot (the app-scoped
              // dialog) means no editor.
              keywordRules={accountNotifications.snapshot?.keywords}
              keywordOperation={accountNotifications.operation}
              keywordActions={{
                add: accountNotificationActions.addKeyword,
                remove: accountNotificationActions.removeKeyword
              }}
            />
          </div>
          {homeserverNotificationsAvailable && currentSession ? (
            <div
              id="notifications-panel-homeserver"
              {...notificationPanelProps("homeserver")}
            >
              <section
                id="settings-notifications-homeserver"
                className="settings-section"
                aria-label={t("settings.notificationsHomeserver")}
                data-testid="notifications-homeserver"
              >
                <div className="settings-section-heading">
                  <div>
                    <h3>{t("settings.notificationsHomeserver")}</h3>
                    <p data-testid="notification-homeserver-source">
                      {t("settings.notificationHomeserverSource")}
                    </p>
                  </div>
                </div>
                <AccountNotificationsLoadStatus
                  state={accountNotifications}
                  onRetry={accountNotificationActions.load}
                />
                <EmailNotificationsSection
                  state={accountNotifications}
                  actions={accountNotificationActions}
                  syncKey={sessionKey(currentSession)}
                  accountManagementAvailable={Boolean(accountManagementUrl)}
                  onManageAccount={onManageAccount}
                />
                <NotificationCategoriesSection
                  state={accountNotifications}
                  actions={accountNotificationActions}
                />
              </section>
            </div>
          ) : null}
        </div>
        <div id="settings-page-preferences" role="tabpanel" aria-labelledby="settings-tab-preferences" className="settings-category" hidden={activeCategory !== "preferences"} tabIndex={0}>
          <section id="settings-display" className="settings-section" aria-label={t("settings.display")}>
            <div className="settings-section-heading">
              <h3>{t("settings.display")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
            <div className="settings-toggle-list">
              <DisplayToggle
                label={t("settings.codeBlockWrap")}
                settingKey="code_block_wrap"
                icon="code"
                current={selectedDisplay}
                onSelect={onUpdateSettings}
              />
              <DisplayToggle
                label={t("settings.hideRedacted")}
                settingKey="hide_redacted"
                icon="hideRedacted"
                current={selectedDisplay}
                onSelect={onUpdateSettings}
              />
              {closeToTrayIsConfigurable ? (
                <WindowToggle
                  label={t("settings.closeToTray")}
                  description={t("settings.closeToTrayDescription")}
                  settingKey="close_to_tray"
                  current={selectedWindow}
                  onSelect={onUpdateSettings}
                />
              ) : null}
              {webKitMemoryCacheClearIsConfigurable ? (
                <WebViewToggle
                  label={t("settings.clearWebKitMemoryCache")}
                  description={t("settings.clearWebKitMemoryCacheDescription")}
                  settingKey="clear_memory_cache_hourly"
                  current={selectedWebView}
                  onSelect={onUpdateSettings}
                />
              ) : null}
            </div>
            <EmojiPickerSizeRow />
          </section>
          <section id="settings-timeline" className="settings-section" aria-label={t("settings.timeline")}>
            <div className="settings-section-heading">
              <h3>{t("settings.timeline")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
            <div className="settings-toggle-list">
              <DisplayToggle
                label={t("settings.showRoomAndMemberChanges")}
                description={t("settings.showRoomAndMemberChangesDescription")}
                settingKey="show_room_and_member_changes"
                icon="roomChanges"
                current={selectedDisplay}
                onSelect={onUpdateSettings}
              />
            </div>
          </section>
          <RoomHistorySection
            settings={settings}
            isSaving={isSaving}
            onUpdateSettings={onUpdateSettings}
          />
          <QuickReactionsSection
            settings={settings}
            isSaving={isSaving}
            onUpdateSettings={onUpdateSettings}
          />
          <GifPickerSection
            settings={settings}
            isSaving={isSaving}
            onUpdateSettings={onUpdateSettings}
            onSetGifProviderApiKey={gifPickerRuntime.setGifProviderApiKey}
            onClearGifProviderApiKey={gifPickerRuntime.clearGifProviderApiKey}
          />
        </div>
        <div id="settings-page-keyboard" role="tabpanel" aria-labelledby="settings-tab-keyboard" className="settings-category" hidden={activeCategory !== "keyboard"} tabIndex={0}>
          <section id="settings-keyboard" className="settings-section" aria-label={t("settings.keyboard")}>
            <div className="settings-section-heading">
              <div>
                <h3>{t("settings.keyboard")}</h3>
                <p>{t("settings.keyboardDescription")}</p>
              </div>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
            <KeyboardSettingsContent
              isSaving={isSaving}
              labelProfile={keyboardLabelProfile}
              selectedSendShortcut={settings.values.keyboard.composer_send_shortcut}
              onUpdateSettings={onUpdateSettings}
            />
          </section>
        </div>
        <div id="settings-page-privacy" role="tabpanel" aria-labelledby="settings-tab-privacy" className="settings-category" hidden={activeCategory !== "privacy"} tabIndex={0}>
          <section
            id="settings-messaging-privacy"
            className="settings-section"
            aria-label={t("settings.messagingPrivacy")}
          >
            <div className="settings-section-heading">
              <h3>{t("settings.messagingPrivacy")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
            <div className="settings-toggle-list">
              <DisplayToggle
                label={t("settings.urlPreviewsUnencrypted")}
                description={t("settings.urlPreviewsUnencryptedDescription")}
                settingKey="url_previews_enabled"
                icon="link"
                current={selectedDisplay}
                onSelect={onUpdateSettings}
              />
              <DisplayToggle
                label={t("settings.urlPreviewsEncrypted")}
                description={t("settings.urlPreviewsEncryptedDescription")}
                settingKey="encrypted_url_previews_enabled"
                icon="link"
                current={selectedDisplay}
                onSelect={onUpdateSettings}
              />
              <NotificationSettingToggle
                label={t("settings.sendReadReceipts")}
                settingKey="send_read_receipts"
                current={selectedNotifications}
                onSelect={onUpdateSettings}
                icon={<Check size={15} aria-hidden="true" />}
              />
              <NotificationSettingToggle
                label={t("settings.sendTypingNotifications")}
                settingKey="send_typing_notifications"
                current={selectedNotifications}
                onSelect={onUpdateSettings}
                icon={<Edit3 size={15} aria-hidden="true" />}
              />
            </div>
          </section>
        </div>
        <div id="settings-page-encryption" role="tabpanel" aria-labelledby="settings-tab-encryption" className="settings-category" hidden={activeCategory !== "encryption"} tabIndex={0}>
          <TrustSection
            trust={e2eeTrust}
            currentSessionStatus={currentSessionStatus}
            secureBackupGate={secureBackupGate}
            onRetrySecureBackupInspection={onRetrySecureBackupInspection}
            onAcceptVerification={onAcceptVerification}
            onBootstrapCrossSigning={onBootstrapCrossSigning}
            onCancelVerification={onCancelVerification}
            onConfirmSasVerification={onConfirmSasVerification}
            onEnableKeyBackup={onEnableKeyBackup}
            onResetIdentity={onResetIdentity}
            onCancelIdentityReset={onCancelIdentityReset}
            onSubmitIdentityResetOAuth={onSubmitIdentityResetOAuth}
            onSubmitIdentityResetPassword={onSubmitIdentityResetPassword}
          />
          <MigrationSection
            roomKeyImport={e2eeTrust.key_management.room_key_import}
            onChooseRoomKeyImportSource={onChooseRoomKeyImportSource}
            onImportRoomKeys={onImportRoomKeys}
            onCreateSecureBackup={
              // Only when the Security section actually shows a setup form.
              secureBackupGate?.kind === "ready"
                ? undefined
                : () => {
                    document
                      .getElementById("settings-security")
                      ?.scrollIntoView?.({ block: "start" });
                  }
            }
          />
          <section id="settings-security" className="settings-section" aria-label={t("settings.security")}>
            <h3>{t("settings.security")}</h3>
            <SecuritySection
              keyManagement={e2eeTrust.key_management}
              secureBackupGate={secureBackupGate}
              localEncryption={localEncryption}
              platform={platform}
              onBootstrapSecureBackup={onBootstrapSecureBackup}
              onChangeSecureBackupPassphrase={onChangeSecureBackupPassphrase}
              onChooseRoomKeyExportDestination={onChooseRoomKeyExportDestination}
              onChooseRoomKeyImportSource={onChooseRoomKeyImportSource}
              onSaveSecureBackupRecoveryKey={onSaveSecureBackupRecoveryKey}
              onConfirmSecureBackupRecoveryKeySaved={onConfirmSecureBackupRecoveryKeySaved}
              onExportRoomKeys={onExportRoomKeys}
              onImportRoomKeys={onImportRoomKeys}
              onOpenRecovery={onOpenRecovery}
              onProbeLocalEncryption={onProbeLocalEncryption}
              onResetLocalData={onResetLocalData}
            />
          </section>
        </div>
        <div id="settings-page-search" role="tabpanel" aria-labelledby="settings-tab-search" className="settings-category" hidden={activeCategory !== "search"} tabIndex={0}>
          <section
            id="settings-search-history"
            className="settings-section"
            aria-label={t("settings.searchHistory")}
          >
            <div className="settings-section-heading">
              <h3>{t("settings.searchHistory")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
              <SearchHistorySection
                crawlerSettings={settings.values.search_crawler}
                crawlerState={searchCrawlerState ?? { rooms: {}, last_active: null }}
                settingsScope={settingsScope}
              rooms={rooms}
              isSaving={isSaving}
              onUpdateSettings={onUpdateSettings}
              onRebuildSearchIndex={onRebuildSearchIndex}
              onStartCrawlRoom={onStartCrawlRoom}
              onStopCrawlRoom={onStopCrawlRoom}
              onOpenAccountSettings={
                onSettingsScopeChange
                  ? () => onSettingsScopeChange("account")
                  : undefined
              }
            />
          </section>
        </div>
        <div id="settings-page-assistants" role="tabpanel" aria-labelledby="settings-tab-assistants" className="settings-category" hidden={activeCategory !== "assistants"} tabIndex={0}>
          <section
            id="settings-ai-assistants"
            className="settings-section"
            aria-label={t("settings.categoryAssistants")}
          >
            <div className="settings-section-heading">
              <h3>{t("settings.categoryAssistants")}</h3>
              {isSaving ? <span className="settings-save-state">{t("settings.saving")}</span> : null}
            </div>
            {activeCategory === "assistants" ? (
              <AiAssistantsSection
                settings={settings.values.mcp}
                agentAccounts={settings.values.agent_accounts}
                isSaving={isSaving}
                accountTabs={accountTabs}
                onUpdateSettings={onUpdateSettings}
                onOpenAccountSettings={onOpenAccountSettings}
              />
            ) : null}
          </section>
        </div>
        <div id="settings-page-help" role="tabpanel" aria-labelledby="settings-tab-help" className="settings-category" hidden={activeCategory !== "help"} tabIndex={0}>
          <HelpContent />
        </div>
      </div>
    </section>
  );
}

export function AppSettingsDialog({
  snapshot,
  initialCategory = "appearance",
  onUpdateSettings,
  accountTabs = [],
  onSettingsScopeChange,
  onOpenAccountSettings,
  onClose
}: {
  snapshot: DesktopSnapshot;
  initialCategory?: "appearance" | "preferences";
  onUpdateSettings: (patch: SettingsPatch) => Promise<void>;
  accountTabs?: readonly AccountTabSummary[];
  /** Same scope transition the account menu uses. */
  onSettingsScopeChange?: (scope: "account" | "app") => void;
  /** Selects that account's tab and opens its account settings. */
  onOpenAccountSettings?: (tabId: string) => void;
  onClose: () => void;
}) {
  const domain = snapshot.state.domain;
  const noop = () => undefined;
  return (
    <ModalDialog
      title={t("settings.appSettings")}
      className="user-settings-modal"
      onClose={onClose}
    >
      <UserSettingsPanel
        initialCategory={initialCategory}
        settingsScope="app"
        onSettingsScopeChange={onSettingsScopeChange}
        onOpenAccountSettings={onOpenAccountSettings}
        // #1921: the nav cross-link's disabled gate is "app scope and no current
        // session", so a hard-coded null made it inert in every shipped mount.
        currentSession={currentSavedSession(snapshot)}
        currentSessionStatus={domain.current_session_status}
        displayDensity={domain.settings.values.appearance.density}
        settings={domain.settings}
        searchCrawlerState={domain.search_crawler}
        onDisplayDensityChange={(density) => onUpdateSettings({
          appearance: { ...domain.settings.values.appearance, density }
        })}
        profile={domain.profile}
        e2eeTrust={domain.e2ee_trust}
        secureBackupGate={domain.secure_backup_gate}
        localEncryption={domain.local_encryption}
        platform={domain.locale_profile.platform}
        catalogLocale={domain.locale_profile.catalog_locale}
        accountManagement={domain.account_management}
        accountManagementCapabilities={domain.account_management_capabilities}
        rooms={domain.rooms}
        spaces={domain.spaces}
        accountTabs={accountTabs}
        onUpdateSettings={onUpdateSettings}
        onSetDisplayName={noop}
        onSetAvatar={noop}
        onBootstrapCrossSigning={noop}
        onEnableKeyBackup={noop}
        onChooseRoomKeyExportDestination={async () => null}
        onChooseRoomKeyImportSource={async () => null}
        onExportRoomKeys={noop}
        onImportRoomKeys={noop}
        onBootstrapSecureBackup={noop}
        onChangeSecureBackupPassphrase={noop}
        onAcceptVerification={noop}
        onConfirmSasVerification={noop}
        onCancelVerification={noop}
        onResetIdentity={noop}
        onCancelIdentityReset={noop}
        onSubmitIdentityResetPassword={noop}
        onSubmitIdentityResetOAuth={noop}
        onProbeLocalEncryption={noop}
        onResetLocalData={noop}
        onLogout={noop}
        onOpenRecovery={noop}
        onLoadAccountManagementCapabilities={noop}
        onChangePassword={noop}
        onDeactivateAccount={noop}
        onSubmitAccountManagementUia={noop}
      />
    </ModalDialog>
  );
}

function currentSessionVerificationLabel(
  state: "verified" | "unverified" | "unknown" | undefined
): string {
  if (state === undefined) return t("sessionStatus.unavailable");
  if (state === "unknown") return t("trust.statusUnknown");
  return state === "verified" ? t("sessionStatus.verified") : t("sessionStatus.unverified");
}

function currentSessionCrossSigningLabel(state: boolean | undefined): string {
  if (state === undefined) return t("sessionStatus.unavailable");
  return state ? t("sessionStatus.crossSigned") : t("sessionStatus.notCrossSigned");
}

function currentSessionIdentityLabel(
  state: "missing" | "unverified" | "verified" | undefined
): string {
  switch (state) {
    case "verified":
      return t("sessionStatus.identityVerified");
    case "unverified":
      return t("sessionStatus.identityUnverified");
    case "missing":
      return t("sessionStatus.identityMissing");
    case undefined:
      return t("sessionStatus.unavailable");
  }
}

function currentSessionBackupLabel(
  state: "ready" | "disabled" | "unknown" | undefined
): string {
  switch (state) {
    case "ready":
      return t("sessionStatus.backupReady");
    case "disabled":
      return t("sessionStatus.backupDisabled");
    case "unknown":
      return t("sessionStatus.unknown");
    case undefined:
      return t("sessionStatus.unavailable");
  }
}

function currentSessionAuthenticationLabel(method: string | undefined): string {
  switch (method) {
    case "password": return t("sessionStatus.authPassword");
    case "sso": return t("sessionStatus.authSso");
    case "oauth": return t("sessionStatus.authOauth");
    case "token": return t("sessionStatus.authToken");
    default: return t("sessionStatus.unknown");
  }
}

function currentSessionSyncLabel(sync: string | undefined): string {
  switch (sync) {
    case "running": return t("sessionStatus.syncRunning");
    case "starting": return t("sessionStatus.syncStarting");
    case "error": return t("sessionStatus.syncError");
    case "stopped": return t("sessionStatus.syncStopped");
    default: return t("sessionStatus.unavailable");
  }
}

function currentSessionCheckLabel(status: CurrentSessionStatusState): string {
  switch (status.status) {
    case "idle": return t("sessionStatus.notChecked");
    case "checking": return t("sessionStatus.checking");
    case "ready": return currentSessionVerificationLabel(status.details.verification);
    case "failed": return t("sessionStatus.failed");
  }
}

function currentSessionFailureLabel(kind: Extract<CurrentSessionStatusState, { status: "failed" }>["kind"]): string {
  switch (kind) {
    case "sdk": return t("sessionStatus.failureSdk");
    case "timed_out": return t("sessionStatus.failureTimedOut");
    case "unavailable": return t("sessionStatus.failureUnavailable");
    case "connectivity_unavailable": return t("sessionStatus.failureConnectivityUnavailable");
    case "authentication": return t("sessionStatus.failureAuthentication");
    case "network": return t("sessionStatus.failureNetwork");
    case "server": return t("sessionStatus.failureServer");
  }
}

function NotificationSettingToggle({
  label,
  description,
  settingKey,
  current,
  onSelect,
  icon
}: {
  label: string;
  description?: string;
  settingKey: keyof NotificationSettings;
  current: NotificationSettings;
  onSelect: (patch: SettingsPatch) => void;
  icon: ReactNode;
}) {
  const checked = current[settingKey];
  return (
    <button
      className="settings-toggle-row"
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => {
        onSelect({
          notifications: {
            ...current,
            [settingKey]: !checked
          }
        });
      }}
    >
      <span className="settings-toggle-copy">
        <span className="settings-toggle-label">
          {icon}
          <span>{label}</span>
        </span>
        {description ? (
          <span className="settings-toggle-description">{description}</span>
        ) : null}
      </span>
      <span className="settings-switch-track" aria-hidden="true">
        <span className="settings-switch-thumb" />
      </span>
    </button>
  );
}

function NotificationOsPermissionNotice({
  notificationPermission,
  desktopNotificationsEnabled
}: {
  notificationPermission?: NotificationPermission;
  desktopNotificationsEnabled: boolean;
}) {
  const prompt = notificationPermissionPrompt(
    notificationPermission?.authorization ?? null,
    desktopNotificationsEnabled
  );
  if (!prompt || !notificationPermission) {
    return null;
  }
  const openSystemSettings = prompt === "open_settings";
  return (
    <div className="settings-notification-permission" data-testid="notification-os-permission">
      <p className={`profile-settings-hint${openSystemSettings ? " error" : ""}`}>
        {t(
          openSystemSettings
            ? "settings.notificationOsPermissionDenied"
            : "settings.notificationOsPermissionNotDetermined"
        )}
      </p>
      <div className="profile-settings-actions">
        <button
          className="profile-settings-action"
          type="button"
          onClick={() => {
            if (openSystemSettings) {
              notificationPermission.openSystemSettings();
            } else {
              notificationPermission.request();
            }
          }}
        >
          {openSystemSettings ? (
            <ExternalLink size={14} aria-hidden="true" />
          ) : (
            <Bell size={14} aria-hidden="true" />
          )}
          <span>
            {t(
              openSystemSettings
                ? "settings.notificationOsPermissionOpenSettings"
                : "settings.notificationOsPermissionAllow"
            )}
          </span>
        </button>
      </div>
    </div>
  );
}

const DISPLAY_TOGGLE_ICONS = {
  code: Code2,
  hideRedacted: EyeOff,
  link: Link,
  roomChanges: Users
};

function DisplayToggle({
  label,
  description,
  settingKey,
  icon,
  current,
  onSelect
}: {
  label: string;
  description?: string;
  settingKey: keyof DisplaySettings;
  icon: keyof typeof DISPLAY_TOGGLE_ICONS;
  current: DisplaySettings;
  onSelect: (patch: SettingsPatch) => void;
}) {
  const checked = current[settingKey];
  const Icon = DISPLAY_TOGGLE_ICONS[icon];
  return (
    <button
      className="settings-toggle-row"
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => {
        onSelect({
          display: {
            ...current,
            [settingKey]: !checked
          }
        });
      }}
    >
      <span className="settings-toggle-copy">
        <span className="settings-toggle-label">
          <Icon size={15} aria-hidden="true" />
          <span>{label}</span>
        </span>
        {description ? (
          <span className="settings-toggle-description">{description}</span>
        ) : null}
      </span>
      <span className="settings-switch-track" aria-hidden="true">
        <span className="settings-switch-thumb" />
      </span>
    </button>
  );
}

function WindowToggle({
  label,
  description,
  settingKey,
  current,
  onSelect
}: {
  label: string;
  description?: string;
  settingKey: "close_to_tray";
  current: WindowSettings;
  onSelect: (patch: SettingsPatch) => void;
}) {
  const checked = current[settingKey];
  return (
    <button
      className="settings-toggle-row"
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => {
        onSelect({
          window: {
            ...current,
            [settingKey]: !checked
          }
        });
      }}
    >
      <span className="settings-toggle-copy">
        <span className="settings-toggle-label">
          <Monitor size={15} aria-hidden="true" />
          <span>{label}</span>
        </span>
        {description ? (
          <span className="settings-toggle-description">{description}</span>
        ) : null}
      </span>
      <span className="settings-switch-track" aria-hidden="true">
        <span className="settings-switch-thumb" />
      </span>
    </button>
  );
}

function WebViewToggle({
  label,
  description,
  settingKey,
  current,
  onSelect
}: {
  label: string;
  description?: string;
  settingKey: "clear_memory_cache_hourly";
  current: WebViewSettings;
  onSelect: (patch: SettingsPatch) => void;
}) {
  const checked = current[settingKey];
  return (
    <button
      className="settings-toggle-row"
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      onClick={() => {
        onSelect({
          webview: {
            ...current,
            [settingKey]: !checked
          }
        });
      }}
    >
      <span className="settings-toggle-copy">
        <span className="settings-toggle-label">
          <Monitor size={15} aria-hidden="true" />
          <span>{label}</span>
        </span>
        {description ? (
          <span className="settings-toggle-description">{description}</span>
        ) : null}
      </span>
      <span className="settings-switch-track" aria-hidden="true">
        <span className="settings-switch-thumb" />
      </span>
    </button>
  );
}


function sessionKey(session: SavedSessionInfo): string {
  return `${session.homeserver}|${session.user_id}|${session.device_id}`;
}

function avatarSourceUrl(avatar: ProfileState["own"]["avatar"]): string | null {
  if (avatar?.thumbnail.kind !== "ready") {
    return null;
  }
  return renderableThumbnailSourceUrl(avatar.thumbnail.source_ref);
}

const defaultAccountNotificationsState: AccountNotificationsState = {
  load: { kind: "notLoaded" },
  snapshot: null,
  pending_email: null,
  operation: { kind: "idle" }
};

/** An unconfigured app: no sink has a credential, and no preset list has arrived yet. */
const defaultNotificationDeliveryState: NotificationDeliveryState = {
  sinks: [],
  presets: []
};
