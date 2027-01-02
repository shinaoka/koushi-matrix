// @vitest-environment jsdom

import { useLayoutEffect } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { avatarColorClass } from "./Shell";
import { UserSettingsPanel, AppSettingsDialog } from "./UserSettingsPanel";
import { syncStatePresentation } from "../app/uiShared";
import { readyDesktopSnapshotFixture } from "../test/desktopApiFixture";
import type { NotificationAuthorization } from "../domain/desktopNotification";
import type {
  E2eeTrustState,
  NotificationDeliverySettings,
  ProfileState,
  RoomSummary,
  SecureBackupGateState,
  SyncState
} from "../domain/types";
import { setActiveLocaleProfile, t } from "../i18n/messages";
import {
  withRejectingClipboard
} from "../test/clipboardRejection";

describe("UserSettingsPanel", () => {
  // Mirrors the Rust default for the required `SettingsValues.delivery` field. Declared
  // separately so the readonly `as const` fixture below does not freeze `sinks`.
  const defaultDelivery: NotificationDeliverySettings = {
    sinks: []
  };
  const settings = {
    values: {
      locale: { language_tag: null, text_direction: "auto" },
      appearance: { theme: "dark", density: "comfortable" },
      typography: { font: "system", emoji: "system" },
      keyboard: { composer_send_shortcut: "enter" },
      composer: { math_mode: true, recent_emojis: [] as string[] },
      quick_reactions: { reactions: null as string[] | null },
      gif_picker: { enabled: false, provider: "giphy" as const, rating: "pg" as const },
      notifications: {
        desktop_notifications: true,
        sound: true,
        badges: true,
        message_previews: true,
        send_read_receipts: true,
        send_typing_notifications: true
      },
      delivery: defaultDelivery,
      display: {
        code_block_wrap: true,
        hide_redacted: false,
        show_room_and_member_changes: true,
        url_previews_enabled: true,
        encrypted_url_previews_enabled: false
      },
      window: { close_to_tray: true },
      webview: { clear_memory_cache_hourly: true },
      room_history: { inactive_room_capacity: 20 },
      updates: { auto_check: true, include_prereleases: false },
      mcp: { enabled: true, allowed_senders: { added: [], removed: [] } },
      agent_accounts: { accounts: {} },
      media: {
        image_upload_compression_policy: {
          threshold_bytes: 1048576,
          threshold_long_edge: 2560,
          target_long_edge: 2048,
          quality_percent: 82
        }
      },
      search_crawler: {
        speed: "standard" as const,
        include_media_captions: true,
        include_filenames: true
      },
      thread_list_order: { kind: "latestReply" },
      room_list_sort: { kind: "activity" },
      sidebar: {
        category: "rooms",
        collapsed: { favourites: false, low_priority: false, not_joined: false }
      },
      legacy_frontend_preferences_imported: false
    },
    persistence: { kind: "idle" }
  } as const;
  const keyManagement: E2eeTrustState["key_management"] = {
    room_key_export: { kind: "idle" },
    room_key_import: { kind: "idle" },
    secure_backup_setup: { kind: "idle" },
    passphrase_change: { kind: "idle" }
  };
  const e2eeTrust: E2eeTrustState = {
    verification: {
      kind: "sasPresented",
      request_id: 7,
      target: {
        user_id: "redacted-target-user",
        device_id: "TARGETDEVICE"
      },
      emojis: [
        { symbol: "🐶", description: "dog" },
        { symbol: "🐱", description: "cat" }
      ]
    },
    cross_signing: { kind: "trusted" },
    key_backup: { kind: "enabled", version: "backup-version" },
    identity_reset: { kind: "idle" },
    key_management: keyManagement,
    devices: [
      {
        user_id: "@demo-user:example.invalid",
        device_id: "FAKEDEVICE",
        trust_level: "verified",
        display_name: null,
        last_seen_ts: null,
        is_current: false
      },
      {
        user_id: "redacted-target-user",
        device_id: "TARGETDEVICE",
        trust_level: "unverified",
        display_name: null,
        last_seen_ts: null,
        is_current: false
      }
    ],
    unverified_own_sessions_alert: null,
    key_upload: "idle"
  };
  const idleE2eeTrust: E2eeTrustState = {
    verification: { kind: "idle" },
    cross_signing: { kind: "unknown" },
    key_backup: { kind: "unknown" },
    identity_reset: { kind: "idle" },
    key_management: keyManagement,
    devices: [],
    unverified_own_sessions_alert: null,
    key_upload: "idle"
  };
  const profile: ProfileState = {
    own: {
      display_name: "Demo User",
      avatar: {
        mxc_uri: "mxc://matrix.org/avatar",
        thumbnail: {
          kind: "ready",
          source_ref: "asset://profile-avatar",
          width: 64,
          height: 64,
          mime_type: "image/png"
        }
      }
    },
    users: {},
    room_users: {},
    local_aliases: {},
    local_alias_update: { kind: "idle" },
    ignored_user_ids: [],
    ignored_user_update: { kind: "idle" },
    update: { kind: "idle" }
  };
  const handlers = {
    onAcceptVerification: () => undefined,
    onBootstrapCrossSigning: () => undefined,
    onCancelVerification: () => undefined,
    onConfirmSasVerification: () => undefined,
    onEnableKeyBackup: () => undefined,
    onOpenRecovery: () => undefined,
    onChooseRoomKeyExportDestination: async () => null,
    onChooseRoomKeyImportSource: async () => null,
    onProbeLocalEncryption: () => undefined,
    onLogout: () => undefined,
    onResetLocalData: () => undefined,
    onResetIdentity: () => undefined,
    onCancelIdentityReset: () => undefined,
    onSetAvatar: () => undefined,
    onSetDisplayName: () => undefined,
    onSubmitIdentityResetOAuth: () => undefined,
    onSubmitIdentityResetPassword: () => undefined,
    onExportRoomKeys: () => undefined,
    onImportRoomKeys: () => undefined,
    onBootstrapSecureBackup: () => undefined,
    onChangeSecureBackupPassphrase: () => undefined,
    onSwitchAccount: () => undefined,
    onUpdateSettings: async () => undefined,
    onRebuildSearchIndex: () => undefined,
    onLoadAccountManagementCapabilities: () => undefined,
    onChangePassword: () => undefined,
    onDeactivateAccount: () => undefined,
    onSubmitAccountManagementUia: () => undefined
  };
  const idleAccountManagement: import("../domain/types").AccountManagementState = { kind: "idle" };
  const idleAccountManagementCapabilities: import("../domain/types").AccountManagementCapabilities =
    { change_password: { kind: "unknown" }, deactivate_account: { kind: "unknown" }, sign_out_other_sessions: { kind: "unknown" } };

  afterEach(() => {
    cleanup();
  });

  test("renders Account Settings without a second account selector", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[
          {
            homeserver: "https://matrix.org",
            user_id: "@demo-user:example.invalid",
            device_id: "FAKEDEVICE"
          },
          {
            homeserver: "https://matrix.org",
            user_id: "@second-user:example.invalid",
            device_id: "SECONDDEVICE"
          }
        ]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Account Settings");
    expect(markup).toContain("@demo-user:example.invalid");
    expect(markup).not.toContain("@second-user:example.invalid");
    expect(markup).not.toContain("account-switcher");
    const container = document.createElement("div");
    container.innerHTML = markup;
    // Scoped to the category nav: the Notifications page carries its own nested tab list
    // (#1427), which this assertion is not about.
    expect(
      Array.from(
        container.querySelectorAll('.settings-category-list [role="tab"]'),
        (tab) => tab.textContent
      )
    ).toEqual([
      "Account",
      "Sessions",
      "Notifications",
      "Security & Privacy",
      "Encryption",
      "Search history"
    ]);
    expect(markup).toContain("Session");
    expect(markup).toContain("Profile");
    expect(markup).toContain("Demo User");
    expect(markup).toContain("asset://profile-avatar");
    expect(markup).toContain("Upload");
    expect(markup).toContain("Homeserver");
    expect(markup).toContain("Device");
    expect(markup).toContain("Local store");
    // #305 retired the Media section: image output is chosen per attachment in
    // the upload staging dialog, so no compression preference is rendered here.
    expect(markup).not.toContain("Compress images");
    expect(markup).toContain("Notifications");
    expect(markup).toContain("Desktop notifications");
    expect(markup).toContain("Sound");
    expect(markup).toContain("Badges");
    expect(markup).toContain("Send read receipts");
    expect(markup).toContain("Send typing notifications");
    const notificationsSection = markup.match(
      /<section id="settings-notifications-os"[\s\S]*?<\/section>/
    )?.[0];
    const messagingPrivacySection = markup.match(
      /<section id="settings-messaging-privacy"[\s\S]*?<\/section>/
    )?.[0];
    expect(notificationsSection).toContain("Desktop notifications");
    expect(notificationsSection).toContain("Sound");
    expect(notificationsSection).toContain("Badges");
    // #1460: the verified preview switch (#994) sits beside the desktop switch.
    expect(notificationsSection).toContain("Show message content in notifications");
    expect(notificationsSection).not.toContain("Send read receipts");
    expect(notificationsSection).not.toContain("Send typing notifications");
    expect(messagingPrivacySection).toContain("Send read receipts");
    expect(messagingPrivacySection).toContain("Send typing notifications");
    expect(markup).toContain('role="switch"');
    expect(markup).toContain('aria-pressed="true"');
    expect(markup).toContain("Separate encrypted namespace");
    expect(markup).toContain("Secret Service");
    expect(markup).toContain("Protected");
    expect(markup).toContain("Encryption");
    expect(markup).toContain("Device verification");
    expect(markup).toContain("Compare emoji");
    expect(markup).toContain("🐶");
    expect(markup).toContain("Key backup");
    expect(markup).not.toContain("Device 1");
    expect(markup).not.toContain("Device 2");
    expect(markup).toContain("Trusted");
    expect(markup).not.toContain("redacted-target-user");
    // #1505: Settings → Sessions lists the account's other sessions by Device ID.
    expect(markup).toContain("TARGETDEVICE");
  });

  test("shows only app-owned categories in App Settings", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        settingsScope="app"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    const container = document.createElement("div");
    container.innerHTML = markup;

    expect(markup).toContain("App Settings");
    expect(
      Array.from(
        container.querySelectorAll('.settings-category-list [role="tab"]'),
        (tab) => tab.textContent
      )
    ).toEqual([
      "Appearance",
      "Preferences",
      "Keyboard",
      "Search history",
      "AI assistants",
      "Help & About"
    ]);
    const notificationsSection = markup.match(
      /<section id="settings-notifications-os"[\s\S]*?<\/section>/
    )?.[0];
    expect(notificationsSection).not.toContain("Sound");
    expect(notificationsSection).not.toContain("Badges");
    expect(notificationsSection).not.toContain("Desktop notifications");
    expect(notificationsSection).not.toContain("Show message content in notifications");
  });

  test("uses the shared single-grapheme initial for profile placeholders", () => {
    // #1055: the same rule as the timeline, People panel, and Space members.
    const renderInitials = (displayName: string | null) => {
      const markup = renderToStaticMarkup(
        <UserSettingsPanel
          currentSession={{
            homeserver: "https://matrix.org",
            user_id: "@demo-user:example.invalid",
            device_id: "FAKEDEVICE"
          }}
          e2eeTrust={e2eeTrust}
          localEncryption={{ kind: "healthy" }}
          platform="linux"
          accountManagement={idleAccountManagement}
          accountManagementCapabilities={idleAccountManagementCapabilities}
          savedSessions={[
            {
              homeserver: "https://matrix.org",
              user_id: "@émile:example.invalid",
              device_id: "SECONDDEVICE"
            }
          ]}
          profile={{ ...profile, own: { display_name: displayName, avatar: null } }}
          settings={settings}
          {...handlers}
        />
      );
      const container = document.createElement("div");
      container.innerHTML = markup;
      return container.querySelector(".profile-settings-avatar")?.textContent;
    };

    expect(renderInitials("Firstname Lastname")).toBe("F");
    expect(renderInitials("😀 Smile")).toBe("😀");
    expect(renderInitials(null)).toBe("D");
  });

  test("draws both Account Settings avatars as the person: their id's colour (#2199)", () => {
    const userId = "@émile:example.invalid";
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{ homeserver: "https://matrix.org", user_id: userId, device_id: "FAKEDEVICE" }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={{ ...profile, own: { display_name: "Émile", avatar: null } }}
        settings={settings}
        {...handlers}
      />
    );
    const container = document.createElement("div");
    container.innerHTML = markup;
    for (const site of [".profile-settings-avatar", ".settings-account-owner-avatar"]) {
      const fallback = container.querySelector(`${site} .avatar-fallback`);
      expect(fallback, site).not.toBeNull();
      expect(fallback?.classList.contains(avatarColorClass(userId)), site).toBe(true);
    }
  });

  test("renders Manage account & devices only when the active session has a safe URL", () => {
    const withoutUrl = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        accountManagementUrl={null}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    expect(withoutUrl).not.toContain("Manage account &amp; devices");
    expect(withoutUrl).not.toContain("manage-account-button");
    expect(withoutUrl).not.toContain("account-management destination is unavailable");

    const withUnsafeUrl = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        accountManagementUrl="javascript:alert(1)"
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    expect(withUnsafeUrl).not.toContain("Manage account &amp; devices");
    expect(withUnsafeUrl).not.toContain("manage-account-button");

    const withUrl = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        accountManagementUrl="https://account.example.test/account"
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    expect(withUrl).toContain("Manage account &amp; devices");
    expect(withUrl).toContain("account and device management page");
  });

  test("uses current-session facts and keeps account controls together without a misleading device count", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        currentSessionStatus={{
          status: "ready",
          request_id: 41,
          details: {
            device_display_name: "Koushi on macOS",
            device_id: "FAKEDEVICE",
            authentication_method: "password",
            sync_state: "running",
            is_cross_signed_by_owner: true,
            own_identity_verification: "unverified",
            key_backup: "ready",
            verification: "verified",
            checked_at_ms: 1_787_665_620_000
          }
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        accountManagementUrl="https://account.example.test/account"
        savedSessions={[
          {
            homeserver: "https://matrix.org",
            user_id: "@demo-user:example.invalid",
            device_id: "FAKEDEVICE"
          }
        ]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Koushi on macOS");
    expect(markup).toContain("Cross-signed");
    expect(markup).toContain("Identity unverified");
    expect(markup).toContain("Ready");
    expect(markup).toContain("Verified");
    expect(markup).not.toContain("Needs attention");
    expect(markup).not.toContain("0 devices");
    expect(markup).not.toContain("No devices");

    const sessionPosition = markup.indexOf('aria-label="Session"');
    const accountsPosition = markup.indexOf('aria-label="Account switcher"');
    const remoteSessionsPosition = markup.indexOf('aria-label="Sessions"');
    const accountManagementPosition = markup.indexOf('aria-label="Account management"');
    const keyboardPosition = markup.indexOf('aria-label="Keyboard"');
    expect(sessionPosition).toBeGreaterThanOrEqual(0);
    expect(sessionPosition).toBeGreaterThan(accountManagementPosition);
    expect(remoteSessionsPosition).toBe(-1);
    expect(accountManagementPosition).toBeGreaterThan(accountsPosition);
    expect(keyboardPosition).toBeGreaterThan(accountManagementPosition);

    const degradedMarkup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        currentSessionStatus={{
          status: "failed",
          request_id: 42,
          kind: "connectivity_unavailable",
          checked_at_ms: 1_787_665_621_000,
          last_known_details: {
            device_display_name: "Koushi on macOS",
            device_id: "FAKEDEVICE",
            authentication_method: "password",
            sync_state: "running",
            is_cross_signed_by_owner: true,
            own_identity_verification: "unverified",
            key_backup: "ready",
            verification: "verified",
            checked_at_ms: 1_787_665_620_000
          },
          consecutive_failures: 1
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    expect(degradedMarkup).toContain("Koushi on macOS");
    expect(degradedMarkup).toContain("Cross-signed");
    expect(degradedMarkup).toContain("Verified");
    expect(degradedMarkup).not.toContain("Needs attention");
  });

  test("clears a revealed token in the Account-to-App settings commit before passive category reset", async () => {
    const session = { homeserver: "https://example.invalid", user_id: "@fixture:example.invalid", device_id: "FIXTURE" };
    const retrieve = vi.fn().mockResolvedValue({ ...session, access_token: "synthetic-scope-switch-token" });
    let revealedNode: HTMLElement | null = null;
    let clearedBeforePassiveEffects = false;
    function CommitProbe({ scope }: { scope: "account" | "app" }) {
      useLayoutEffect(() => {
        if (scope === "app") clearedBeforePassiveEffects = revealedNode?.textContent === "";
      }, [scope]);
      return null;
    }
    const view = (scope: "account" | "app") => <>
      <UserSettingsPanel initialCategory="sessions" settingsScope={scope} currentSession={session}
        currentSessionStatus={{ status: "idle" }} e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }} platform="linux"
        accountManagement={idleAccountManagement} accountManagementCapabilities={idleAccountManagementCapabilities}
        profile={profile} settings={settings} {...handlers}
        onRetrieveSessionAccessToken={retrieve} sessionAccessTokenAvailable sessionAccessTokenEpoch={42} />
      <CommitProbe scope={scope} />
    </>;
    const { container, rerender } = render(view("account"));
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Reveal" })); });
    revealedNode = container.querySelector<HTMLElement>("code");
    expect(Boolean(revealedNode?.textContent)).toBe(true);
    rerender(view("app"));
    expect(clearedBeforePassiveEffects).toBe(true);
    expect(retrieve).toHaveBeenCalledTimes(1);
  });

  test("keeps session health and recovery actions in Sessions", () => {
    const onRefreshCurrentSessionStatus = vi.fn();
    const onRestartSync = vi.fn();
    const onRetryRuntimeAlert = vi.fn();
    const view = (runtimeAlertRetrying: boolean, settingsBusy = false) => (
      <UserSettingsPanel
        initialCategory="sessions"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        currentSessionStatus={{
          status: "ready",
          request_id: 41,
          details: {
            device_display_name: "Koushi on macOS",
            device_id: "FAKEDEVICE",
            authentication_method: "password",
            sync_state: "running",
            is_cross_signed_by_owner: true,
            own_identity_verification: "unverified",
            key_backup: "ready",
            verification: "verified",
            checked_at_ms: 1_787_665_620_000
          }
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        runtimeAlerts={[{
          kind: "secureBackup",
          severity: "warning",
          title: "Backup retry available",
          detail: "The runtime could not inspect backup state.",
          retryable: true
        }, {
          kind: "sync",
          severity: "warning",
          title: t("sessionStatus.sync"),
          detail: t("sync.reasonStalled"),
          retryable: true
        }]}
        runtimeAlertRetrying={runtimeAlertRetrying}
        settingsBusy={settingsBusy}
        canRestartSync
        onRefreshCurrentSessionStatus={onRefreshCurrentSessionStatus}
        onRestartSync={onRestartSync}
        onRetryRuntimeAlert={onRetryRuntimeAlert}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    const { rerender } = render(view(false));

    expect(screen.getByText("Koushi on macOS")).toBeTruthy();
    expect(screen.getByText(t("sessionStatus.authPassword"))).toBeTruthy();
    expect(screen.getByText(t("sessionStatus.syncRunning"))).toBeTruthy();
    expect(screen.getAllByText(t("sessionStatus.verified")).length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole("button", { name: t("sessionStatus.recheck") }));
    expect(onRefreshCurrentSessionStatus).toHaveBeenCalledWith("manual");
    fireEvent.click(screen.getByRole("button", { name: t("action.restartSync") }));
    expect(onRestartSync).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: t("gate.secureBackupRetry") }));
    expect(onRetryRuntimeAlert).toHaveBeenCalledWith("secureBackup");
    // #2894: a backup recheck waits for sync, so it must not block the sync retry.
    rerender(view(true));
    fireEvent.click(screen.getByRole("button", { name: t("sessionStatus.retry") }));
    expect(onRetryRuntimeAlert).toHaveBeenLastCalledWith("sync");
    // A restart in flight disables it, like the restart button.
    rerender(view(false, true));
    const syncRetry = screen.getByRole("button", { name: t("sessionStatus.retry") });
    expect((syncRetry as HTMLButtonElement).disabled).toBe(true);
  });

  // #2894: the panel gets the sync alert and `canRestartSync` the way App builds
  // them from the sync state.
  test.each([
    { name: "stalled", sync: { reconnecting: "sync_stalled" }, retry: true, restart: true },
    { name: "failed", sync: { failed: "sync_failed_internal" }, retry: true, restart: true },
    { name: "failed on HTTP", sync: { failed: "sync_failed_http" }, retry: true, restart: true },
    { name: "offline", sync: { reconnecting: "network_offline" }, retry: false, restart: true },
    { name: "failed authentication", sync: { failed: "sync_failed_auth" }, retry: false, restart: false },
    { name: "reconnecting on authentication", sync: { reconnecting: "sync_failed_auth" }, retry: false, restart: false }
  ] satisfies { name: string; sync: SyncState; retry: boolean; restart: boolean }[])(
    "offers the sync recovery actions that can help: $name",
    ({ sync, retry, restart }) => {
      const status = syncStatePresentation(sync);
      const onRetryRuntimeAlert = vi.fn();
      render(
        <UserSettingsPanel
          initialCategory="sessions"
          currentSession={{
            homeserver: "https://example.invalid",
            user_id: "@demo-user:example.invalid",
            device_id: "FAKEDEVICE"
          }}
          currentSessionStatus={{ status: "idle" }}
          e2eeTrust={idleE2eeTrust}
          localEncryption={{ kind: "healthy" }}
          platform="linux"
          accountManagement={idleAccountManagement}
          accountManagementCapabilities={idleAccountManagementCapabilities}
          runtimeAlerts={[{
            kind: "sync",
            severity: "error",
            title: t("sessionStatus.sync"),
            detail: status.ariaLabel,
            retryable: status.offersRetry
          }]}
          canRestartSync={status.restartable}
          onRetryRuntimeAlert={onRetryRuntimeAlert}
          profile={profile}
          settings={settings}
          {...handlers}
        />
      );

      // The alert is always shown, with a translated reason.
      expect(screen.getByText(status.ariaLabel)).toBeTruthy();
      expect(status.ariaLabel).not.toMatch(/sync_|network_/);
      const retryButton = screen.queryByRole("button", { name: t("sessionStatus.retry") });
      expect(retryButton !== null).toBe(retry);
      if (retryButton) {
        fireEvent.click(retryButton);
        expect(onRetryRuntimeAlert).toHaveBeenCalledExactlyOnceWith("sync");
      }
      expect(screen.queryByRole("button", { name: t("action.restartSync") }) !== null).toBe(restart);
    }
  );

  // #2537: the device ID copy must not turn a denied clipboard into an unhandled
  // rejection.
  test("handles clipboard rejection when copying the device ID (#2537)", async () => {
    const { calls, rejections } = await withRejectingClipboard(() => {
      render(
        <UserSettingsPanel
          initialCategory="sessions"
          currentSession={{
            homeserver: "https://matrix.org",
            user_id: "@demo-user:example.invalid",
            device_id: "FAKEDEVICE"
          }}
          currentSessionStatus={{ status: "idle" }}
          e2eeTrust={idleE2eeTrust}
          localEncryption={{ kind: "healthy" }}
          platform="linux"
          accountManagement={idleAccountManagement}
          accountManagementCapabilities={idleAccountManagementCapabilities}
          profile={profile}
          settings={settings}
          {...handlers}
        />
      );

      fireEvent.click(screen.getByRole("button", { name: t("sessionStatus.copyDeviceId") }));
    });

    expect(calls).toEqual(["FAKEDEVICE"]);
    expect(rejections).toEqual([]);
    expect(screen.getByRole("button", { name: t("sessionStatus.copyDeviceId") })).toBeTruthy();
  });

  test("dispatches the manage-account open action from the account section", () => {
    const onManageAccount = vi.fn();

    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        accountManagementUrl="https://account.example.test/account"
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onManageAccount={onManageAccount}
      />
    );

    fireEvent.click(screen.getByTestId("manage-account-button"));

    expect(onManageAccount).toHaveBeenCalledTimes(1);
  });

  test("dispatches logout from the session settings section", () => {
    const onLogout = vi.fn();

    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onLogout={onLogout}
      />
    );

    fireEvent.click(screen.getByRole("tab", { name: "Sessions" }));
    fireEvent.click(
      screen.getByRole("button", { name: "Sign out of @demo-user:example.invalid" })
    );

    expect(onLogout).toHaveBeenCalledTimes(1);
  });

  test("shows the destructive local data reset action even when local encryption is healthy", () => {
    const onResetLocalData = vi.fn();

    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={e2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onResetLocalData={onResetLocalData}
      />
    );

    fireEvent.click(screen.getByRole("tab", { name: "Encryption" }));
    fireEvent.click(screen.getByRole("button", { name: "Reset local data" }));

    expect(onResetLocalData).toHaveBeenCalledTimes(1);
  });

  // #2086: the notice beside the composer and this page disagreed — the gate had
  // recorded a failed inspection while the row still read "Ready" from an older
  // session-status reading. One truth: the gate wins while it is not usable.
  test("Encryption reads the Secure Backup gate instead of a stale ready reading", () => {
    const onRetrySecureBackupInspection = vi.fn();
    const readyDetails = {
      device_display_name: "Koushi on macOS",
      device_id: "FAKEDEVICE",
      authentication_method: "password" as const,
      sync_state: "running" as const,
      is_cross_signed_by_owner: true,
      own_identity_verification: "unverified" as const,
      key_backup: "ready" as const,
      verification: "verified" as const,
      checked_at_ms: 1_787_665_620_000
    };
    const view = () => (
      <UserSettingsPanel
        initialCategory="encryption"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        currentSessionStatus={{ status: "ready", request_id: 41, details: readyDetails }}
        e2eeTrust={e2eeTrust}
        secureBackupGate={{
          kind: "blockedFailed",
          failure: "serverResponse",
          detail: {
            stage: "inspectServerTrust",
            transport: "httpResponse",
            httpStatus: 503,
            matrixErrorKind: null,
            retryable: true
          }
        }}
        onRetrySecureBackupInspection={onRetrySecureBackupInspection}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    const { rerender } = render(view());
    expect(screen.queryByText(t("sessionStatus.backupReady"))).toBeNull();
    expect(screen.getAllByText(t("sessionStatus.backupNotReady")).length).toBeGreaterThan(0);
    fireEvent.click(
      screen.getByRole("button", { name: t("composer.sendBlockedSecureBackupRecheck") })
    );
    expect(onRetrySecureBackupInspection).toHaveBeenCalledTimes(1);

    // Once the gate reports an operational backup, the same row follows it
    // again, and no re-check is offered because there is nothing to re-check.
    rerender(
      <UserSettingsPanel
        initialCategory="encryption"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        currentSessionStatus={{ status: "ready", request_id: 41, details: readyDetails }}
        e2eeTrust={e2eeTrust}
        secureBackupGate={{ kind: "ready" }}
        onRetrySecureBackupInspection={onRetrySecureBackupInspection}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    expect(screen.getAllByText(t("sessionStatus.backupReady")).length).toBeGreaterThan(0);
    expect(screen.queryByText(t("sessionStatus.backupNotReady"))).toBeNull();
    expect(
      screen.queryByRole("button", { name: t("composer.sendBlockedSecureBackupRecheck") })
    ).toBeNull();
  });

  test("hides the account switcher when there are no saved accounts", () => {
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(screen.queryByRole("heading", { name: "Accounts" })).toBeNull();
  });

  // #2041: the preference belongs to the Timeline section of app settings, and
  // it only ever leaves the panel as a settings patch. Hiding the rows is Core's
  // job through the display-policy path, not the renderer's.
  test("offers the room-and-member-change preference in the Timeline section", () => {
    const onUpdateSettings = vi.fn();
    render(
      <UserSettingsPanel
        settingsScope="app"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onUpdateSettings={onUpdateSettings}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Preferences" }));

    const timelineSection = document.getElementById("settings-timeline");
    expect(timelineSection).not.toBeNull();
    const toggle = within(timelineSection!).getByRole("switch", {
      name: t("settings.showRoomAndMemberChanges")
    });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(
      within(timelineSection!).getByText(t("settings.showRoomAndMemberChangesDescription"))
    ).toBeTruthy();

    fireEvent.click(toggle);

    expect(onUpdateSettings).toHaveBeenCalledWith({
      display: { ...settings.values.display, show_room_and_member_changes: false }
    });
  });

  test("exposes the shared background-work budget and pause/resume actions", () => {
    const onUpdateSettings = vi.fn();
    const { rerender } = render(
      <UserSettingsPanel
        settingsScope="app"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onUpdateSettings={onUpdateSettings}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Search history" }));

    expect(screen.queryByRole("button", { name: "Off" })).toBeNull();
    expect(screen.getByText("Search crawling and media prefetch share this budget across all accounts; Off pauses both.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Pause background work" }));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      search_crawler: { ...settings.values.search_crawler, speed: "paused" }
    });

    rerender(
      <UserSettingsPanel
        settingsScope="app"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={{
          ...settings,
          values: {
            ...settings.values,
            search_crawler: { ...settings.values.search_crawler, speed: "paused" }
          }
        }}
        {...handlers}
        onUpdateSettings={onUpdateSettings}
      />
    );

    const resumeButton = screen.getByRole("button", { name: "Resume background work" });
    expect(resumeButton.getAttribute("aria-pressed")).toBe("true");
    expect(resumeButton.getAttribute("data-active")).toBe("true");

    fireEvent.click(resumeButton);
    expect(onUpdateSettings).toHaveBeenCalledWith({
      search_crawler: { ...settings.values.search_crawler, speed: "standard" }
    });
  });

  test("omits the retired thread placement preference", () => {
    render(
      <UserSettingsPanel
        settingsScope="app"
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    fireEvent.click(screen.getByRole("tab", { name: "Preferences" }));
    expect(screen.queryByRole("switch", {
      name: "Place threaded conversations at their latest reply"
    })).toBeNull();
  });

  test("shows active crawler progress copy and raw counts in the activity section", () => {
    const rooms = [
      {
        room_id: "!queued:example.invalid",
        display_name: "Queued room",
        display_label: "Queued room",
        original_display_label: "Queued room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      },
      {
        room_id: "!running:example.invalid",
        display_name: "Running room",
        display_label: "Running room",
        original_display_label: "Running room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      },
      {
        room_id: "!complete:example.invalid",
        display_name: "Complete room",
        display_label: "Complete room",
        original_display_label: "Complete room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      },
      {
        room_id: "!failed:example.invalid",
        display_name: "Failed room",
        display_label: "Failed room",
        original_display_label: "Failed room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      }
    ] satisfies RoomSummary[];

    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={{
          ...settings,
          persistence: { kind: "saving", request_id: 42 }
        }}
        searchCrawlerState={{
          rooms: {
            "!failed:example.invalid": { kind: "failed", failureKind: "sdk" },
            "!complete:example.invalid": { kind: "completed", indexed: 10 },
            "!running:example.invalid": { kind: "running", processed: 4, indexed: 3 },
            "!queued:example.invalid": { kind: "queued" }
          },
          last_active: null
        }}
        rooms={rooms}
        {...handlers}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Search history" }));

    const crawlerActivity = screen.getByRole("region", { name: "Search crawler activity" });
    const crawlerStatus = screen.getByRole("region", { name: "Room index status" });
    const activityScope = within(crawlerActivity);
    const statusScope = within(crawlerStatus);

    expect(crawlerActivity).toBeTruthy();
    expect(crawlerStatus).toBeTruthy();
    expect(activityScope.getByText("Indexing message history... 1 of 4 rooms")).toBeTruthy();
    expect(screen.getByText("1 running, 1 queued, 1 complete, 1 failed")).toBeTruthy();
    expect(activityScope.getByText("Running room")).toBeTruthy();
    expect(statusScope.getByText("Queued room")).toBeTruthy();
    expect(
      screen
        .getAllByText("Saving")
        .some((element) => element.classList.contains("crawler-control-status"))
    ).toBe(true);
    expect(statusScope.getByText("Complete room")).toBeTruthy();
    expect(statusScope.getByText("Failed room")).toBeTruthy();
  });

  test("shows paused crawler progress copy and raw counts in the activity section", () => {
    const rooms = [
      {
        room_id: "!queued:example.invalid",
        display_name: "Queued room",
        display_label: "Queued room",
        original_display_label: "Queued room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      },
      {
        room_id: "!complete:example.invalid",
        display_name: "Complete room",
        display_label: "Complete room",
        original_display_label: "Complete room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      },
      {
        room_id: "!failed:example.invalid",
        display_name: "Failed room",
        display_label: "Failed room",
        original_display_label: "Failed room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      },
      {
        room_id: "!idle:example.invalid",
        display_name: "Idle room",
        display_label: "Idle room",
        original_display_label: "Idle room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      }
    ] satisfies RoomSummary[];

    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={{
          ...settings,
          values: {
            ...settings.values,
            search_crawler: { ...settings.values.search_crawler, speed: "paused" }
          }
        }}
        searchCrawlerState={{
          rooms: {
            "!idle:example.invalid": { kind: "idle" },
            "!failed:example.invalid": { kind: "failed", failureKind: "sdk" },
            "!complete:example.invalid": { kind: "completed", indexed: 10 },
            "!queued:example.invalid": { kind: "queued" }
          },
          last_active: null
        }}
        rooms={rooms}
        {...handlers}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Search history" }));

    const crawlerActivity = screen.getByRole("region", { name: "Search crawler activity" });
    const crawlerStatus = screen.getByRole("region", { name: "Room index status" });
    const activityScope = within(crawlerActivity);
    const statusScope = within(crawlerStatus);

    expect(activityScope.getByText("Message history indexing is paused. 1 of 4 rooms indexed")).toBeTruthy();
    expect(screen.getByText("0 running, 1 queued, 1 complete, 1 failed")).toBeTruthy();
    expect(activityScope.getByText("Queued room")).toBeTruthy();
    expect(statusScope.getByText("Queued room")).toBeTruthy();
    expect(statusScope.getByText("Complete room")).toBeTruthy();
    expect(statusScope.getByText("Failed room")).toBeTruthy();
    expect(statusScope.getByText("Idle room")).toBeTruthy();
  });

  test("shows the Rust-owned last indexed room when crawler activity is idle", () => {
    const rooms = [
      {
        room_id: "!complete:example.invalid",
        display_name: "Complete room",
        display_label: "Complete room",
        original_display_label: "Complete room",
        avatar: null,
        is_dm: false,
        dm_user_ids: [],
        tags: { favourite: null, low_priority: null },
        unread_count: 0,
        parent_space_ids: [],
        dm_space_ids: [],
        is_encrypted: true
      }
    ] satisfies RoomSummary[];

    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        searchCrawlerState={{
          rooms: {
            "!complete:example.invalid": { kind: "completed", indexed: 10 }
          },
          last_active: {
            room_id: "!complete:example.invalid",
            updated_at_ms: Date.now(),
            status: "completed",
            processed: 10,
            indexed: 10
          }
        }}
        rooms={rooms}
        {...handlers}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Search history" }));

    const crawlerActivity = screen.getByRole("region", { name: "Search crawler activity" });
    const activityScope = within(crawlerActivity);
    expect(activityScope.getByText(/Last indexed Complete room just now\./)).toBeTruthy();
    expect(activityScope.queryByText("No room is indexing right now.")).toBeNull();
  });

  test("confirms search index rebuild before invoking the destructive action", () => {
    // #1100: the guard is an in-app confirmation. A native `window.confirm`
    // never renders in the Tauri macOS webview.
    const onRebuildSearchIndex = vi.fn();
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onRebuildSearchIndex={onRebuildSearchIndex}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Search history" }));

    fireEvent.click(screen.getByRole("button", { name: "Rebuild search database" }));
    // Nothing runs until the in-app guard is confirmed.
    expect(onRebuildSearchIndex).not.toHaveBeenCalled();
    expect(
      screen.getByText(
        "Rebuild the search database? This clears the local search index and re-crawls room history."
      )
    ).toBeTruthy();

    const dialog = screen.getByRole("dialog");
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Rebuild search database" })
    );
    expect(onRebuildSearchIndex).toHaveBeenCalledTimes(1);
  });

  test("renders the Rust-owned code block wrap display setting", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={{
          ...settings,
          values: {
            ...settings.values,
            display: {
              code_block_wrap: false,
              hide_redacted: true,
              show_room_and_member_changes: true,
              url_previews_enabled: true,
              encrypted_url_previews_enabled: false
            }
          }
        }}
        {...handlers}
      />
    );

    expect(markup).toContain("Display");
    expect(markup).toContain("Wrap long lines in code blocks");
    expect(markup).toContain("URL previews in non-encrypted rooms");
    expect(markup).toContain("URL previews in encrypted rooms");
    expect(markup).toContain("Hide deleted messages");
    expect(markup).not.toContain("Automatically load older messages");
    expect(markup).toContain('role="switch"');
    expect(markup).toContain('aria-checked="false"');
  });

  test("does not render a second account selector when the current session is unavailable", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={null}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "unknown" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[
          {
            homeserver: "https://matrix.org",
            user_id: "@second-user:example.invalid",
            device_id: "SECONDDEVICE"
          }
        ]}
        profile={{
          own: { display_name: null, avatar: null },
          users: {},
          room_users: {},
          local_aliases: {},
          local_alias_update: { kind: "idle" },
          ignored_user_ids: [],
          ignored_user_update: { kind: "idle" },
          update: { kind: "idle" }
        }}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Account Settings");
    expect(markup).toContain("Not restored");
    expect(markup).not.toContain("@second-user:example.invalid");
    expect(markup).not.toContain("account-switcher");
  });

  test("renders Rust-owned E2EE key-management controls and status", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          key_management: {
            room_key_export: {
              kind: "exported",
              request_id: 10,
              exported_sessions: null
            },
            room_key_import: {
              kind: "imported",
              request_id: 11,
              imported_count: 1,
              total_count: 1
            },
            secure_backup_setup: {
              kind: "recoveryKeyReady",
              request_id: 12,
              recovery_key: "synthetic-settings-setup-key",
              delivery: { kind: "written" },
              confirmation_failed: false
            },
            passphrase_change: {
              kind: "changed",
              request_id: 13,
              recovery_key: "synthetic-settings-changed-key",
              delivery: { kind: "notWritten" }
            }
          }
        }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Room key export");
    expect(markup).toContain("Room key import");
    expect(markup).toContain("Secure backup");
    expect(markup).toContain("Change secure backup passphrase");
    expect(markup).toContain("Choose export file");
    expect(markup).toContain("Choose import file");
    expect(markup).toContain("Export room keys");
    expect(markup).toContain("Import room keys");
    // #927: a revealed key replaces the setup / change forms until confirmed.
    expect(markup).not.toContain("Set up secure backup");
    expect(markup).toContain("Recovery key saved");
    // #1997: a pending Secure Backup delivery closes cached reading, so that
    // reveal belongs to the full-window prompt and never reaches this panel; the
    // passphrase-change reveal is the one Settings owns.
    expect(markup).not.toContain("synthetic-settings-setup-key");
    expect(markup).toContain("synthetic-settings-changed-key");
    expect(markup).toContain("I saved the recovery key");
    expect(markup).toContain("1 of 1 imported");
    expect(markup).not.toContain("Key export destination");
    expect(markup).not.toContain("Key import source");
    expect(markup).not.toContain("Room key passphrase");
    expect(markup).not.toContain("private-room-key-passphrase");
    expect(markup).not.toContain("private-secure-backup-passphrase");
    expect(markup).not.toContain("/tmp/");
  });

  test("secure backup setup and passphrase change need no file destination; only confirmation dismisses the revealed key", async () => {
    const onBootstrapSecureBackup = vi.fn();
    const onChangeSecureBackupPassphrase = vi.fn();
    const onSaveSecureBackupRecoveryKey = vi.fn(async () => undefined);
    const onConfirmSecureBackupRecoveryKeySaved = vi.fn();
    const renderPanel = (keyManagement: E2eeTrustState["key_management"]) => (
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={{ ...idleE2eeTrust, key_management: keyManagement }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onBootstrapSecureBackup={onBootstrapSecureBackup}
        onChangeSecureBackupPassphrase={onChangeSecureBackupPassphrase}
        onSaveSecureBackupRecoveryKey={onSaveSecureBackupRecoveryKey}
        onConfirmSecureBackupRecoveryKeySaved={onConfirmSecureBackupRecoveryKeySaved}
      />
    );
    const { rerender } = render(renderPanel(idleE2eeTrust.key_management));
    fireEvent.click(screen.getByRole("tab", { name: "Encryption" }));

    const setupForm = screen.getByRole("form", { name: "Secure backup" });
    const [setupPassphrase] = setupForm.querySelectorAll("input");
    fireEvent.change(setupPassphrase!, { target: { value: "synthetic-setup-passphrase" } });
    fireEvent.submit(setupForm);
    await vi.waitFor(() =>
      expect(onBootstrapSecureBackup).toHaveBeenCalledWith("synthetic-setup-passphrase", {
        kind: "initialSetup"
      })
    );

    const changeForm = screen.getByRole("form", { name: "Change secure backup passphrase" });
    const [oldSecret, newPassphrase] = changeForm.querySelectorAll("input");
    fireEvent.change(oldSecret!, { target: { value: "synthetic-old-secret" } });
    fireEvent.change(newPassphrase!, { target: { value: "synthetic-new-passphrase" } });
    fireEvent.submit(changeForm);
    await vi.waitFor(() =>
      expect(onChangeSecureBackupPassphrase).toHaveBeenCalledWith(
        "synthetic-old-secret",
        "synthetic-new-passphrase"
      )
    );

    rerender(
      renderPanel({
        ...idleE2eeTrust.key_management,
        passphrase_change: {
          kind: "changed",
          request_id: 13,
          recovery_key: "synthetic-settings-changed-key",
          delivery: { kind: "notWritten" }
        }
      })
    );
    const reveal = screen.getByRole("region", { name: "Your recovery key" });
    expect(within(reveal).getByText("synthetic-settings-changed-key").tagName).toBe("CODE");
    fireEvent.click(within(reveal).getByRole("button", { name: "Save to file…" }));
    await vi.waitFor(() => expect(onSaveSecureBackupRecoveryKey).toHaveBeenCalledWith(13));
    expect(onConfirmSecureBackupRecoveryKeySaved).not.toHaveBeenCalled();
    fireEvent.click(within(reveal).getByRole("button", { name: "I saved the recovery key" }));
    await vi.waitFor(() => expect(onConfirmSecureBackupRecoveryKeySaved).toHaveBeenCalledWith(13));

    rerender(renderPanel(idleE2eeTrust.key_management));
    expect(screen.queryByText("synthetic-settings-changed-key")).toBeNull();
  });

  // #1997: Settings starts the gate's own `resetRecoveryKey` intent, so an
  // account with a healthy backup can replace a lost key without walking into
  // the verification gate first.
  test("starts the gate's recovery-key reset from Settings after explicit confirmation", async () => {
    const onBootstrapSecureBackup = vi.fn();
    const { rerender } = render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        secureBackupGate={{ kind: "ready" }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onBootstrapSecureBackup={onBootstrapSecureBackup}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Encryption" }));

    // No key is revealable here: Koushi never stores one, so Settings explains
    // that instead of pretending it can show the account's current key.
    expect(screen.getByText(t("settings.recoveryKeyShowHint"))).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Your recovery key" })).toBeNull();

    // Cancelling the explicit confirmation changes nothing.
    fireEvent.click(screen.getByRole("button", { name: t("settings.createNewRecoveryKey") }));
    const confirmation = screen.getByRole("region", {
      name: t("gate.secureBackupResetRecoveryKeyTitle")
    });
    // The warning says the previous key AND passphrase stop working elsewhere.
    expect(within(confirmation).getByText(t("gate.secureBackupResetRecoveryKeyWarning"))).toBeTruthy();
    expect(t("gate.secureBackupResetRecoveryKeyWarning")).toContain("other Matrix clients");
    fireEvent.click(within(confirmation).getByRole("button", { name: t("action.cancel") }));
    expect(
      screen.queryByRole("region", { name: t("gate.secureBackupResetRecoveryKeyTitle") })
    ).toBeNull();
    expect(onBootstrapSecureBackup).not.toHaveBeenCalled();

    // Confirming sends exactly what the gate sends; no new command exists.
    fireEvent.click(screen.getByRole("button", { name: t("settings.createNewRecoveryKey") }));
    fireEvent.click(
      within(screen.getByRole("region", { name: t("gate.secureBackupResetRecoveryKeyTitle") })).getByRole(
        "button",
        { name: t("gate.secureBackupResetRecoveryKeyConfirm") }
      )
    );
    await vi.waitFor(() =>
      expect(onBootstrapSecureBackup).toHaveBeenCalledWith(null, {
        kind: "resetRecoveryKey",
        confirmed: true
      })
    );
    expect(onBootstrapSecureBackup).toHaveBeenCalledTimes(1);

    // A pending delivery closes cached reading, so the Secure Backup prompt owns
    // the new key; Settings keeps its explanation and offers no second reset.
    rerender(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          key_management: {
            ...idleE2eeTrust.key_management,
            secure_backup_setup: {
              kind: "recoveryKeyReady",
              request_id: 21,
              recovery_key: "synthetic-new-recovery-key",
              delivery: { kind: "notWritten" },
              confirmation_failed: false
            }
          }
        }}
        secureBackupGate={{ kind: "recoveryKeyDeliveryRequired" }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onBootstrapSecureBackup={onBootstrapSecureBackup}
      />
    );
    expect(screen.getByText(t("settings.recoveryKeyGateBlocks"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("settings.createNewRecoveryKey") })).toBeNull();
    expect(screen.queryByText(t("settings.recoveryKeyShowHint"))).toBeNull();
    expect(screen.queryByText("synthetic-new-recovery-key")).toBeNull();
  });

  // The reachable reveal: a passphrase change creates a key without touching the
  // gate, so Settings shows and confirms it in one place (#927/#1997).
  test("shows and confirms the passphrase-change recovery key in the Recovery key section", async () => {
    const onSaveSecureBackupRecoveryKey = vi.fn(async () => undefined);
    const onConfirmSecureBackupRecoveryKeySaved = vi.fn();
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          key_management: {
            ...idleE2eeTrust.key_management,
            passphrase_change: {
              kind: "changed",
              request_id: 13,
              recovery_key: "synthetic-settings-changed-key",
              delivery: { kind: "notWritten" }
            }
          }
        }}
        secureBackupGate={{ kind: "ready" }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSaveSecureBackupRecoveryKey={onSaveSecureBackupRecoveryKey}
        onConfirmSecureBackupRecoveryKeySaved={onConfirmSecureBackupRecoveryKeySaved}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Encryption" }));

    // The key is rendered where the section owns it, not through the gate, and
    // a second key flow is not offered while this one awaits confirmation.
    const section = screen.getByRole("region", { name: t("settings.recoveryKey") });
    const reveal = within(section).getByRole("region", { name: "Your recovery key" });
    expect(within(reveal).getByText("synthetic-settings-changed-key").tagName).toBe("CODE");
    expect(screen.queryByRole("button", { name: t("settings.createNewRecoveryKey") })).toBeNull();
    expect(screen.queryByText(t("settings.recoveryKeyShowHint"))).toBeNull();

    fireEvent.click(within(reveal).getByRole("button", { name: "Save to file…" }));
    await vi.waitFor(() => expect(onSaveSecureBackupRecoveryKey).toHaveBeenCalledWith(13));
    expect(onConfirmSecureBackupRecoveryKeySaved).not.toHaveBeenCalled();
    fireEvent.click(within(reveal).getByRole("button", { name: "I saved the recovery key" }));
    await vi.waitFor(() =>
      expect(onConfirmSecureBackupRecoveryKeySaved).toHaveBeenCalledWith(13)
    );
  });

  test("offers no recovery-key action while the gate needs attention (#1997)", () => {
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        secureBackupGate={{ kind: "existingBackupNeedsRecovery", failure: null }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Encryption" }));

    expect(screen.getByText(t("settings.recoveryKeyGateBlocks"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("settings.createNewRecoveryKey") })).toBeNull();
    expect(screen.queryByText(t("settings.recoveryKeyShowHint"))).toBeNull();
  });

  test("secure backup row follows the account gate, not this session's setup request (#1201)", () => {
    const renderWithGate = (gate: SecureBackupGateState) =>
      renderToStaticMarkup(
        <UserSettingsPanel
          currentSession={{
            homeserver: "https://matrix.org",
            user_id: "@demo-user:example.invalid",
            device_id: "FAKEDEVICE"
          }}
          e2eeTrust={idleE2eeTrust}
          secureBackupGate={gate}
          localEncryption={{ kind: "healthy" }}
          platform="linux"
          accountManagement={idleAccountManagement}
          accountManagementCapabilities={idleAccountManagementCapabilities}
          savedSessions={[]}
          profile={profile}
          settings={settings}
          {...handlers}
        />
      );

    // The account already has secure backup; this session never ran a setup.
    const ready = renderWithGate({ kind: "ready" });
    expect(ready).toContain(
      `<small data-testid="secure-backup-state">${t("settings.secureBackupEnabled")}</small>`
    );
    expect(ready).not.toContain(t("settings.setupSecureBackup"));

    // A sign-in on an account without backup still offers the setup form.
    const setup = renderWithGate({ kind: "setupRequired" });
    expect(setup).toContain(
      `<small data-testid="secure-backup-state">${t("settings.secureBackupIdle")}</small>`
    );
    expect(setup).toContain(t("settings.setupSecureBackup"));
  });

  test("lists other sessions read-only unless Rust reports the server has no destination", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    // #1505 / #2304: the list is read-only; sign-out of other sessions is
    // offered in-app only when Rust reports the server has no destination.
    expect(markup).toContain("Other sessions");
    expect(markup).toContain(t("ownSessions.notChecked").replaceAll("'", "&#x27;"));
    expect(markup).not.toContain("Sign out all other sessions");
    expect(markup).not.toContain("Rename device");
  });

  test("does not show a password field in Settings -> Sessions for an SSO session (#2307)", () => {
    const onSignOutOtherSessions = vi.fn();
    render(
      <UserSettingsPanel
        initialCategory="sessions"
        currentSession={{
          homeserver: "https://matrix.example.invalid",
          user_id: "@demo-user:example.invalid",
          device_id: "CURRENTSSO"
        }}
        currentSessionStatus={{
          status: "ready",
          request_id: 1,
          details: {
            device_display_name: "Koushi SSO",
            device_id: "CURRENTSSO",
            authentication_method: "sso",
            sync_state: "running",
            is_cross_signed_by_owner: true,
            own_identity_verification: "verified",
            key_backup: "ready",
            verification: "verified",
            checked_at_ms: 1_722_000_000_000
          }
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          devices: [
            {
              user_id: "@demo-user:example.invalid",
              device_id: "CURRENTSSO",
              trust_level: "verified",
              display_name: "Koushi SSO",
              last_seen_ts: 5_000,
              is_current: true
            },
            {
              user_id: "@demo-user:example.invalid",
              device_id: "STALEOTHER",
              trust_level: "unverified",
              display_name: "Old session",
              last_seen_ts: 1_000,
              is_current: false
            }
          ]
        }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={{
          change_password: { kind: "disabled" },
          deactivate_account: { kind: "disabled" },
          sign_out_other_sessions: { kind: "enabled", auth: "noPassword" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSignOutOtherSessions={onSignOutOtherSessions}
      />
    );

    fireEvent.click(screen.getByTestId("own-session-sign-out"));
    expect(screen.getByTestId("sign-out-own-sessions-dialog")).toBeTruthy();
    expect(screen.queryByTestId("sign-out-own-sessions-password")).toBeNull();
    expect(screen.getByTestId("sign-out-own-sessions-no-password").textContent).toBe(
      "No password is needed for this session."
    );
    const confirm = screen.getByTestId("sign-out-own-sessions-confirm") as HTMLButtonElement;
    expect(confirm.disabled).toBe(false);
    fireEvent.click(confirm);
    expect(onSignOutOtherSessions).toHaveBeenCalledTimes(1);
    expect(onSignOutOtherSessions).toHaveBeenCalledWith(["STALEOTHER"]);
  });

  test("asks an SSO session for the password after the server challenges (#2634)", () => {
    const onSignOutOtherSessions = vi.fn();
    const panel = (accountManagement: typeof idleAccountManagement | {
      kind: "failed";
      request_id: number;
      operation: "signOutOtherSessions";
      failureKind: "forbidden";
    }) => (
      <UserSettingsPanel
        initialCategory="sessions"
        currentSession={{
          homeserver: "https://matrix.example.invalid",
          user_id: "@demo-user:example.invalid",
          device_id: "CURRENTSSO"
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          devices: [
            {
              user_id: "@demo-user:example.invalid",
              device_id: "STALEOTHER",
              trust_level: "unverified",
              display_name: "Old session",
              last_seen_ts: 1_000,
              is_current: false
            }
          ]
        }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={accountManagement}
        accountManagementCapabilities={{
          change_password: { kind: "disabled" },
          deactivate_account: { kind: "disabled" },
          sign_out_other_sessions: { kind: "enabled", auth: "noPassword" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSignOutOtherSessions={onSignOutOtherSessions}
      />
    );
    const { rerender } = render(panel(idleAccountManagement));
    fireEvent.click(screen.getByTestId("own-session-sign-out"));
    fireEvent.click(screen.getByTestId("sign-out-own-sessions-confirm"));
    rerender(
      panel({
        kind: "failed",
        request_id: 2,
        operation: "signOutOtherSessions",
        failureKind: "forbidden"
      })
    );

    expect(screen.getByTestId("sign-out-own-sessions-error").textContent).toContain(
      "asks for your account password"
    );
    const password = screen.getByTestId("sign-out-own-sessions-password");
    fireEvent.input(password, { target: { value: "synthetic-password" } });
    fireEvent.click(screen.getByTestId("sign-out-own-sessions-confirm"));
    expect(onSignOutOtherSessions).toHaveBeenLastCalledWith(["STALEOTHER"], "synthetic-password");
  });

  test("never asks for a password after an SSO-only challenge, also on retry (#2634)", () => {
    const onSignOutOtherSessions = vi.fn();
    const panel = (accountManagement: typeof idleAccountManagement | {
      kind: "failed";
      request_id: number;
      operation: "signOutOtherSessions";
      failureKind: "unsupported";
    }) => (
      <UserSettingsPanel
        initialCategory="sessions"
        currentSession={{
          homeserver: "https://matrix.example.invalid",
          user_id: "@demo-user:example.invalid",
          device_id: "CURRENTSSO"
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          devices: [
            {
              user_id: "@demo-user:example.invalid",
              device_id: "STALEOTHER",
              trust_level: "unverified",
              display_name: "Old session",
              last_seen_ts: 1_000,
              is_current: false
            }
          ]
        }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={accountManagement}
        accountManagementCapabilities={{
          change_password: { kind: "disabled" },
          deactivate_account: { kind: "disabled" },
          sign_out_other_sessions: { kind: "enabled", auth: "noPassword" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSignOutOtherSessions={onSignOutOtherSessions}
      />
    );
    const { rerender } = render(panel(idleAccountManagement));
    fireEvent.click(screen.getByTestId("own-session-sign-out"));

    for (const [attempt, requestId] of [[1, 2], [2, 3]]) {
      fireEvent.click(screen.getByTestId("sign-out-own-sessions-confirm"));
      rerender(
        panel({
          kind: "failed",
          request_id: requestId,
          operation: "signOutOtherSessions",
          failureKind: "unsupported"
        })
      );

      expect(screen.getByTestId("sign-out-own-sessions-error").textContent).toContain(
        "These sessions can't be signed out here."
      );
      expect(screen.queryByTestId("sign-out-own-sessions-password")).toBeNull();
      // One request per click: the failure triggers no automatic resend.
      expect(onSignOutOtherSessions).toHaveBeenCalledTimes(attempt);
      expect(onSignOutOtherSessions).toHaveBeenLastCalledWith(["STALEOTHER"]);
    }
  });

  test("renders UIA password prompt when account management awaits UIA", () => {
    const onSubmitAccountManagementUia = vi.fn();
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={{
          kind: "awaitingUia",
          request_id: 42,
          flow_id: 7,
          operation: "deactivateAccount"
        }}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSubmitAccountManagementUia={onSubmitAccountManagementUia}
      />
    );

    expect(markup).toContain("Password");
    expect(markup).toContain("Continue");
  });

  test("disables other-session sign-out while another account-management operation is active", () => {
    render(
      <UserSettingsPanel
        initialCategory="sessions"
        currentSession={{
          homeserver: "https://matrix.example.invalid",
          user_id: "@demo-user:example.invalid",
          device_id: "CURRENTSSO"
        }}
        e2eeTrust={{
          ...idleE2eeTrust,
          devices: [
            {
              user_id: "@demo-user:example.invalid",
              device_id: "CURRENTSSO",
              trust_level: "verified",
              display_name: "Koushi SSO",
              last_seen_ts: 5_000,
              is_current: true
            },
            {
              user_id: "@demo-user:example.invalid",
              device_id: "OTHERACTIVE",
              trust_level: "unverified",
              display_name: "Old session",
              last_seen_ts: 1_000,
              is_current: false
            }
          ]
        }}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={{
          kind: "awaitingUia",
          request_id: 44,
          flow_id: 9,
          operation: "changePassword"
        }}
        accountManagementCapabilities={{
          change_password: { kind: "enabled" },
          deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "enabled", auth: "noPassword" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    const signOut = screen.getByTestId("own-session-sign-out") as HTMLButtonElement;
    expect(signOut.disabled).toBe(true);
  });

  test("renders account management section with change password and deactivate buttons", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={{
          change_password: { kind: "enabled" }, deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "unknown" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Account management");
    expect(markup).toContain("Change password");
    expect(markup).toContain("Deactivate account");
  });

  test("disables change password button when the server capability is disabled", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={{
          change_password: { kind: "disabled" }, deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "unknown" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain('data-testid="change-password-button"');
    expect(markup).toContain("disabled");
  });

  test("renders password-changed success state", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={{
          kind: "succeeded",
          request_id: 50,
          operation: "changePassword"
        }}
        accountManagementCapabilities={{
          change_password: { kind: "enabled" }, deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "unknown" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Password changed");
  });

  test("renders account-deactivated success state", () => {
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={{
          kind: "succeeded",
          request_id: 51,
          operation: "deactivateAccount"
        }}
        accountManagementCapabilities={{
          change_password: { kind: "enabled" }, deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "unknown" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    expect(markup).toContain("Account deactivated");
  });

  test("renders UIA password prompt for change password awaiting UIA", () => {
    const onSubmitAccountManagementUia = vi.fn();
    const markup = renderToStaticMarkup(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={{
          kind: "awaitingUia",
          request_id: 52,
          flow_id: 8,
          operation: "changePassword"
        }}
        accountManagementCapabilities={{
          change_password: { kind: "enabled" }, deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "unknown" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSubmitAccountManagementUia={onSubmitAccountManagementUia}
      />
    );

    expect(markup).toContain("Password");
    expect(markup).toContain("Continue");
  });

  test("submits and clears a UIA password through the secure DOM ref", () => {
    const onSubmitAccountManagementUia = vi.fn();
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={{
          kind: "awaitingUia",
          request_id: 53,
          flow_id: 9,
          operation: "changePassword"
        }}
        accountManagementCapabilities={{
          change_password: { kind: "enabled" }, deactivate_account: { kind: "enabled" },
          sign_out_other_sessions: { kind: "unknown" }
        }}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        onSubmitAccountManagementUia={onSubmitAccountManagementUia}
      />
    );
    const password = screen.getByLabelText("Password") as HTMLInputElement;
    const form = password.closest("form");

    fireEvent.input(password, { target: { value: "synthetic-secret" } });
    fireEvent.submit(form!);

    expect(onSubmitAccountManagementUia).toHaveBeenCalledWith(9, "synthetic-secret");
    expect(password.value).toBe("");
  });
  test("starts the message preview switch off for an account that never chose it", () => {
    const onUpdateSettings = vi.fn();
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={{
          ...settings,
          values: {
            ...settings.values,
            notifications: { ...settings.values.notifications, message_previews: false }
          }
        }}
        {...handlers}
        onUpdateSettings={onUpdateSettings}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: "Notifications" }));

    const previews = screen.getByRole("switch", { name: "Show message content in notifications" });
    expect(previews.getAttribute("aria-checked")).toBe("false");
    expect(onUpdateSettings).not.toHaveBeenCalled();
  });
  test("opening the Notifications page performs one read-only account notifications load", () => {
    const load = vi.fn();
    const setCategory = vi.fn();
    const noop = () => undefined;
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
        accountNotificationActions={{
          load,
          setCategory,
          setAccountPush: noop,
          requestEmailToken: noop,
          resendEmailToken: noop,
          confirmEmail: noop,
          submitUia: noop,
          cancelEmail: noop,
          enableEmail: noop,
          disableEmail: noop,
          addKeyword: noop,
          removeKeyword: noop
        }}
      />
    );
    expect(load).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("tab", { name: "Notifications" }));
    expect(load).toHaveBeenCalledTimes(1);
    expect(setCategory).not.toHaveBeenCalled();
    expect(screen.getAllByText("Loading notification settings…")).toHaveLength(1);
  });

  // #1427: the two notification sources are different owners, so the Notifications page
  // offers them as a nested tab list rather than one list of controls.
  const renderNotificationsPage = (
    overrides: {
      settingsScope?: "account" | "app";
      session?: boolean;
      locale?: "en" | "ja";
    } = {}
  ) => {
    const account = overrides.session ?? true;
    const accountNotificationActions = {
      load: vi.fn(),
      setCategory: vi.fn(),
      setAccountPush: vi.fn(),
      requestEmailToken: vi.fn(),
      resendEmailToken: vi.fn(),
      confirmEmail: vi.fn(),
      submitUia: vi.fn(),
      cancelEmail: vi.fn(),
      enableEmail: vi.fn(),
      disableEmail: vi.fn()
    };
    const onUpdateSettings = vi.fn();
    render(
      <UserSettingsPanel
        currentSession={
          account
            ? {
                homeserver: "https://matrix.org",
                user_id: "@demo-user:example.invalid",
                device_id: "FAKEDEVICE"
              }
            : null
        }
        settingsScope={overrides.settingsScope ?? "account"}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        notificationDelivery={{ sinks: [], presets: [] }}
        {...handlers}
        onUpdateSettings={onUpdateSettings}
      />
    );
    // The category tab is named by the active catalog, so this works in either locale.
    if (overrides.settingsScope !== "app") {
      fireEvent.click(screen.getByRole("tab", { name: t("settings.notifications") }));
    }
    return { accountNotificationActions, onUpdateSettings };
  };

  test("offers OS, this-device, and homeserver as tabs in that order, OS first", () => {
    renderNotificationsPage();

    const list = screen.getByRole("tablist", { name: "Notification sources" });
    const tabs = within(list).getAllByRole("tab");
    expect(tabs.map((tab) => tab.textContent)).toEqual([
      "OS notifications",
      "Sent from this device",
      "Homeserver notifications"
    ]);
    expect(tabs.map((tab) => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
    expect(tabs.map((tab) => tab.tabIndex)).toEqual([0, -1, -1]);

    // Every panel stays mounted; only the selected one is shown.
    const os = screen.getByTestId("notifications-os");
    const device = screen.getByTestId("notification-delivery");
    const homeserver = screen.getByTestId("notifications-homeserver");
    expect(homeserver.id).toBe("settings-notifications-homeserver");
    const panel = (node: HTMLElement) => node.closest('[role="tabpanel"]') as HTMLElement;
    expect(panel(os).hidden).toBe(false);
    expect(panel(device).hidden).toBe(true);
    expect(panel(homeserver).hidden).toBe(true);
    expect(panel(os).getAttribute("aria-labelledby")).toBe(tabs[0].id);
    expect(tabs[0].getAttribute("aria-controls")).toBe(panel(os).id);
    expect(within(os).getByRole("heading", { name: "OS notifications" })).toBeTruthy();

    fireEvent.click(screen.getByTestId("notifications-tab-homeserver"));
    expect(panel(os).hidden).toBe(true);
    expect(panel(homeserver).hidden).toBe(false);
    expect(within(homeserver).getByRole("heading", { name: "Homeserver notifications" })).toBeTruthy();
    expect(within(homeserver).getByText("Loading notification settings…")).toBeTruthy();
  });

  test("moves between notification tabs with the arrow, Home, and End keys", () => {
    renderNotificationsPage();
    const tab = (id: string) => screen.getByTestId(`notifications-tab-${id}`);
    tab("os").focus();

    fireEvent.keyDown(tab("os"), { key: "ArrowRight" });
    expect(tab("device").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("device"));

    fireEvent.keyDown(tab("device"), { key: "End" });
    expect(tab("homeserver").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("homeserver"));

    // The ends wrap.
    fireEvent.keyDown(tab("homeserver"), { key: "ArrowRight" });
    expect(tab("os").getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(tab("os"), { key: "ArrowLeft" });
    expect(tab("homeserver").getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(tab("homeserver"), { key: "Home" });
    expect(tab("os").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("os"));
    expect((screen.getByTestId("notification-delivery").closest('[role="tabpanel"]') as HTMLElement).hidden).toBe(
      true
    );
  });

  test("offers the message preview switch in the OS section, mirroring the account setting", () => {
    const { onUpdateSettings } = renderNotificationsPage();
    const os = screen.getByTestId("notifications-os");
    const previews = within(os).getByRole("switch", { name: /Show message content in notifications/ });
    expect(previews.getAttribute("aria-checked")).toBe("true");
    expect(os.textContent).toContain("Off by default");
    expect(os.textContent).toContain("notification history");

    fireEvent.click(previews);
    expect(onUpdateSettings).toHaveBeenCalledWith(
      expect.objectContaining({ notifications: expect.objectContaining({ message_previews: false }) })
    );
  });

  test("keeps all notification editors out of app settings", () => {
    renderNotificationsPage({ settingsScope: "app", session: true });
    expect(screen.queryByRole("tab", { name: t("settings.notifications") })).toBeNull();
    expect(screen.queryByRole("switch", { name: /Show message content/ })).toBeNull();
    expect(screen.queryByRole("switch", { name: "Sound" })).toBeNull();
    expect(screen.queryByRole("switch", { name: "Badges" })).toBeNull();
  });

  test("edits sound and badge policy for the current account beside OS notifications", () => {
    const { onUpdateSettings } = renderNotificationsPage();
    fireEvent.click(screen.getByRole("switch", { name: "Sound" }));
    expect(onUpdateSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      notifications: expect.objectContaining({ sound: false })
    }));
    fireEvent.click(screen.getByRole("switch", { name: "Badges" }));
    expect(onUpdateSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      notifications: expect.objectContaining({ badges: false })
    }));
  });

  test("ships the section headings in Japanese", () => {
    setActiveLocaleProfile("ja", "none");
    try {
      renderNotificationsPage();
      expect(
        within(screen.getByRole("tablist", { name: "通知の種類" }))
          .getAllByRole("tab")
          .map((tab) => tab.textContent)
      ).toEqual(["OS通知", "この端末から送信", "ホームサーバー通知"]);
      expect(screen.getByRole("heading", { name: "OS通知" })).toBeTruthy();
      fireEvent.click(screen.getByTestId("notifications-tab-device"));
      expect(screen.getByRole("heading", { name: "この端末から送信" })).toBeTruthy();
      fireEvent.click(screen.getByTestId("notifications-tab-homeserver"));
      expect(screen.getByRole("heading", { name: "ホームサーバーの通知" })).toBeTruthy();
      expect(screen.getByTestId("notification-homeserver-source").textContent).toContain(
        "アカウントのすべての端末に適用されます"
      );
    } finally {
      setActiveLocaleProfile("en", "none");
    }
  });

  // #1868: an ON switch is a stored preference, not proof that the OS will show
  // a banner. The OS authorization must be visible where the switch is.
  const renderOsPermission = (
    notificationAuthorization: NotificationAuthorization | null,
    options: { desktopNotifications?: boolean; settingsScope?: "account" | "app" } = {}
  ) => {
    const request = vi.fn();
    const openSystemSettings = vi.fn();
    render(
      <UserSettingsPanel
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        settingsScope={options.settingsScope ?? "account"}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="macos"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={
          options.desktopNotifications === false
            ? {
                ...settings,
                values: {
                  ...settings.values,
                  notifications: { ...settings.values.notifications, desktop_notifications: false }
                }
              }
            : settings
        }
        {...handlers}
        notificationPermission={{
          authorization: notificationAuthorization,
          request,
          openSystemSettings,
          refresh: vi.fn()
        }}
      />
    );
    fireEvent.click(screen.getByRole("tab", { name: t("settings.notifications") }));
    return { request, openSystemSettings };
  };

  test("warns under the switch and offers System Settings when macOS denied notifications", () => {
    const { request, openSystemSettings } = renderOsPermission("denied");
    const warning = screen.getByTestId("notification-os-permission");

    expect(warning.textContent).toContain("macOS");
    expect(warning.textContent).toContain("System Settings");
    expect(within(warning).queryByRole("button", { name: "Allow notifications" })).toBeNull();

    fireEvent.click(within(warning).getByRole("button", { name: "Open System Settings" }));
    expect(openSystemSettings).toHaveBeenCalledTimes(1);
    expect(request).not.toHaveBeenCalled();
  });

  test("offers to ask macOS when the OS never decided, and asks on click", () => {
    const { request, openSystemSettings } = renderOsPermission("not_determined");
    const warning = screen.getByTestId("notification-os-permission");

    expect(warning.textContent).toContain("has not confirmed");
    fireEvent.click(within(warning).getByRole("button", { name: "Allow notifications" }));
    expect(request).toHaveBeenCalledTimes(1);
    expect(openSystemSettings).not.toHaveBeenCalled();
  });

  test.each(["authorized", "provisional", "ephemeral", "unsupported", "unavailable", null] as const)(
    "keeps the OS warning out of the way when authorization is %s",
    (authorization) => {
      renderOsPermission(authorization);
      expect(screen.queryByTestId("notification-os-permission")).toBeNull();
    }
  );

  test("says nothing about the OS while Desktop notifications is off", () => {
    renderOsPermission("denied", { desktopNotifications: false });
    expect(screen.queryByTestId("notification-os-permission")).toBeNull();
  });

  test("ships the OS warning in Japanese", () => {
    setActiveLocaleProfile("ja", "none");
    try {
      renderOsPermission("denied");
      const warning = screen.getByTestId("notification-os-permission");
      expect(warning.textContent).toContain("システム設定で許可");
      expect(within(warning).getByRole("button", { name: "システム設定を開く" })).toBeTruthy();
    } finally {
      setActiveLocaleProfile("en", "none");
    }
  });

  // App Settings shows the search crawl status read-only, so its shortcut must
  // take the same transition as the settings scope switch in the nav.
  test("opens account settings from the app-settings search history summary", () => {
    const onSettingsScopeChange = vi.fn();
    render(
      <UserSettingsPanel
        initialCategory="search"
        settingsScope="app"
        onSettingsScopeChange={onSettingsScopeChange}
        currentSession={{
          homeserver: "https://matrix.org",
          user_id: "@demo-user:example.invalid",
          device_id: "FAKEDEVICE"
        }}
        e2eeTrust={idleE2eeTrust}
        localEncryption={{ kind: "healthy" }}
        platform="linux"
        accountManagement={idleAccountManagement}
        accountManagementCapabilities={idleAccountManagementCapabilities}
        savedSessions={[]}
        profile={profile}
        settings={settings}
        {...handlers}
      />
    );

    const section = document.getElementById("settings-search-history") as HTMLElement;
    fireEvent.click(
      within(section).getByRole("button", { name: t("settings.accountSettings") })
    );

    expect(onSettingsScopeChange).toHaveBeenCalledTimes(1);
    expect(onSettingsScopeChange).toHaveBeenCalledWith("account");
  });

  // #1921: the nav cross-link is the App Settings -> Account Settings route. The
  // dialog hard-coded `currentSession={null}`, so its disabled gate was on in every
  // real mount, while the Search history page next to it had a live button.
  test("App Settings offers a live account-scope cross-link when an account is signed in", () => {
    const { container } = render(
      <AppSettingsDialog
        snapshot={readyDesktopSnapshotFixture()}
        onUpdateSettings={vi.fn()}
        onClose={vi.fn()}
        onSettingsScopeChange={vi.fn()}
      />
    );

    const link = container.querySelector<HTMLButtonElement>("button.settings-scope-switch");
    expect(link?.textContent).toBe(t("settings.accountSettings"));
    expect(link?.disabled).toBe(false);
  });

  test("the App Settings cross-link switches to the account scope", () => {
    const onSettingsScopeChange = vi.fn();
    const { container } = render(
      <AppSettingsDialog
        snapshot={readyDesktopSnapshotFixture()}
        onUpdateSettings={vi.fn()}
        onClose={vi.fn()}
        onSettingsScopeChange={onSettingsScopeChange}
      />
    );

    const link = container.querySelector<HTMLButtonElement>("button.settings-scope-switch")!;
    fireEvent.click(link);

    expect(onSettingsScopeChange).toHaveBeenCalledTimes(1);
    expect(onSettingsScopeChange).toHaveBeenCalledWith("account");
  });

  test("the App Settings cross-link is disabled when no account is signed in", () => {
    const snapshot = readyDesktopSnapshotFixture();
    snapshot.state.domain.session = { kind: "signedOut" };
    const { container } = render(
      <AppSettingsDialog
        snapshot={snapshot}
        onUpdateSettings={vi.fn()}
        onClose={vi.fn()}
        onSettingsScopeChange={vi.fn()}
      />
    );

    const link = container.querySelector<HTMLButtonElement>("button.settings-scope-switch");
    expect(link?.disabled).toBe(true);
  });

  // App Settings is the AppSettingsDialog, a different entry point from the
  // account surface, so the shortcut must be wired there as well.
  test("App Settings dialog switches to the account scope from the search history summary", () => {
    const onSettingsScopeChange = vi.fn();
    render(
      <AppSettingsDialog
        snapshot={readyDesktopSnapshotFixture()}
        onUpdateSettings={vi.fn()}
        onClose={vi.fn()}
        onSettingsScopeChange={onSettingsScopeChange}
      />
    );

    fireEvent.click(screen.getByRole("tab", { name: t("settings.searchHistory") }));
    const section = document.getElementById("settings-search-history") as HTMLElement;
    fireEvent.click(
      within(section).getByRole("button", { name: t("settings.accountSettings") })
    );

    expect(onSettingsScopeChange).toHaveBeenCalledWith("account");
  });

  test("shows 15-minute WebKit memory cache clear switch on macOS only and dispatches compatible settings patch (#2394, #2466)", () => {
    const onUpdateSettings = vi.fn();
    const macSnapshot = readyDesktopSnapshotFixture();
    macSnapshot.state.domain.locale_profile.platform = "macos";
    macSnapshot.state.domain.settings.values.webview = { clear_memory_cache_hourly: true };

    render(
      <AppSettingsDialog
        snapshot={macSnapshot}
        onUpdateSettings={onUpdateSettings}
        onClose={vi.fn()}
      />
    );

    fireEvent.click(screen.getByRole("tab", { name: t("settings.categoryPreferences") }));
    const toggle = screen.getByRole("switch", {
      name: t("settings.clearWebKitMemoryCache")
    });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(
      screen.getByText(t("settings.clearWebKitMemoryCacheDescription"))
    ).toBeTruthy();

    fireEvent.click(toggle);
    expect(onUpdateSettings).toHaveBeenCalledWith({
      webview: { clear_memory_cache_hourly: false }
    });
    cleanup();

    for (const nonMacPlatform of ["linux", "windows"] as const) {
      const snapshot = readyDesktopSnapshotFixture();
      snapshot.state.domain.locale_profile.platform = nonMacPlatform;
      render(
        <AppSettingsDialog
          snapshot={snapshot}
          onUpdateSettings={vi.fn()}
          onClose={vi.fn()}
        />
      );
      fireEvent.click(screen.getByRole("tab", { name: t("settings.categoryPreferences") }));
      expect(
        screen.queryByRole("switch", {
          name: t("settings.clearWebKitMemoryCache")
        })
      ).toBeNull();
      cleanup();
    }
  });
});
