import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, test, vi } from "vitest";

import { setRendererSelectedAccountTabId, TauriDesktopApi } from "./client";
import { desktopEventPort } from "./desktopEventRuntime";
import { createTauriTimelineTransport } from "./tauriTimelineTransport";
import type { CoreEventPayload } from "../domain/coreEvents";
import { documentFromText } from "../domain/composerDocument";
import { parseComposerDraftRevision } from "../domain/composerDraftRevision";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => ({ ok: true }))
}));

describe("TauriDesktopApi", () => {
  afterEach(() => {
    setRendererSelectedAccountTabId(null);
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  test("history key recovery is explicitly scoped to its owning account", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    setRendererSelectedAccountTabId("account:one");
    const api = new TauriDesktopApi().forAccountTab("account:one");
    await api.requestHistoryKeys("!history:example.invalid");
    expect(invoke).toHaveBeenLastCalledWith("request_history_keys", { roomId: "!history:example.invalid", forceAll: false, accountTabId: "account:one" });
    await api.requestHistoryKeys("!history:example.invalid", true);
    expect(invoke).toHaveBeenLastCalledWith("request_history_keys", { roomId: "!history:example.invalid", forceAll: true, accountTabId: "account:one" });
    setRendererSelectedAccountTabId("account:two");
    await expect(api.requestHistoryKeys("!history:example.invalid")).rejects.toThrow("account tab is no longer selected");
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  test("observes reader avatars with stable IDs and lossless counters", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const request = {
      installed_revision: "18446744073709551615", sequence: "18446744073709551614",
      visible_user_ids: ["@visible:example.invalid"], prefetch_user_ids: []
    };
    await new TauriDesktopApi().observeReceiptReaderAvatars("9007199254740993", request);
    expect(invoke).toHaveBeenCalledWith("observe_receipt_reader_avatars", {
      scope: "9007199254740993", request
    });
  });

  test("passes raw room address drafts to Rust and returns its preview unchanged", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const preview = { localpart: "設計", full_alias: "#設計:example.invalid", error: null, server_name: "example.invalid" };
    vi.mocked(invoke).mockResolvedValueOnce(preview);
    const api = new TauriDesktopApi();
    expect(await api.previewRoomAddress(7, null)).toEqual(preview);
    expect(invoke).toHaveBeenCalledWith("preview_room_address", { createSessionId: 7, aliasLocalpart: null });
  });

  test("gets the diagnostic snapshot without private arguments", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.getDiagnosticSnapshot();

    expect(invoke).toHaveBeenCalledWith("get_diagnostic_snapshot");
  });

  test("saves the diagnostics report through the adapter-owned native dialog", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    vi.mocked(invoke).mockResolvedValueOnce("/downloads/koushi-diagnostics.txt");

    const api = new TauriDesktopApi();
    const report = "Koushi diagnostics\nsync=running\n";

    await expect(api.saveDiagnosticsReport(report, "Diagnostics")).resolves.toBe(
      "/downloads/koushi-diagnostics.txt"
    );
    expect(invoke).toHaveBeenCalledWith("save_diagnostics_report", {
      report,
      dialogTitle: "Diagnostics"
    });
  });

  test("starts the desktop update download only after confirmation", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    await new TauriDesktopApi().downloadDesktopUpdate(7);

    expect(invoke).toHaveBeenCalledWith("download_desktop_update", { expectedGeneration: 7 });
  });

  test("checks for desktop updates on demand", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    await new TauriDesktopApi().checkForDesktopUpdate();

    expect(invoke).toHaveBeenCalledWith("check_for_desktop_update");
  });

  test("ignores an exact desktop update version on request", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    await new TauriDesktopApi().ignoreDesktopUpdate("1.2.4");

    expect(invoke).toHaveBeenCalledWith("ignore_desktop_update", { version: "1.2.4" });
  });

  test("forwards MCP approval answers and permission changes by name", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const api = new TauriDesktopApi();

    await api.answerMcpApproval(3, true);
    await api.setMcpPermission("pi", "account:@member1:example.invalid", "send", false);
    await api.removeMcpAssistant("pi");

    expect(invoke).toHaveBeenCalledWith("answer_mcp_approval", { requestId: 3, allow: true });
    expect(invoke).toHaveBeenCalledWith("set_mcp_permission", {
      clientName: "pi",
      accountId: "account:@member1:example.invalid",
      need: "send",
      allowed: false
    });
    expect(invoke).toHaveBeenCalledWith("remove_mcp_assistant", { clientName: "pi" });
  });

  test("uses distinct state-only and state-plus-timeline resync commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.settlementSnapshot();
    await api.resyncSnapshot();

    expect(invoke).toHaveBeenNthCalledWith(1, "settlement_snapshot");
    expect(invoke).toHaveBeenNthCalledWith(2, "resync_snapshot");
  });

  test("opens a thread with the Rust-owned creation intent", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.openThread(
      "!room:example.invalid",
      "$root:example.invalid",
      "newThreadDraft"
    );

    expect(invoke).toHaveBeenCalledWith("open_thread", {
      roomId: "!room:example.invalid",
      rootEventId: "$root:example.invalid",
      intent: "newThreadDraft"
    });
  });

  test("passes the captured scheduled-sends scope to Rust and closes it by request", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.openScheduledSendsList({ kind: "space", space_id: "!space:example.invalid" });
    await api.openScheduledSendsList({ kind: "home" });
    await api.closeScheduledSendsList();

    expect(invoke).toHaveBeenNthCalledWith(1, "open_scheduled_sends_list", {
      scope: { kind: "space", space_id: "!space:example.invalid" }
    });
    expect(invoke).toHaveBeenNthCalledWith(2, "open_scheduled_sends_list", {
      scope: { kind: "home" }
    });
    expect(invoke).toHaveBeenNthCalledWith(3, "close_scheduled_sends_list");
  });

  test("invokes saved-messages Tauri commands with typed arguments (#60)", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.listSavedMessages();
    await api.saveMessage("!room:example.invalid", "$event-1:example.invalid");
    await api.unsaveMessage("!room:example.invalid", "$event-1:example.invalid");

    expect(invoke).toHaveBeenNthCalledWith(1, "list_saved_messages");
    expect(invoke).toHaveBeenNthCalledWith(2, "save_message", {
      roomId: "!room:example.invalid",
      eventId: "$event-1:example.invalid"
    });
    expect(invoke).toHaveBeenNthCalledWith(3, "unsave_message", {
      roomId: "!room:example.invalid",
      eventId: "$event-1:example.invalid"
    });
  });

  test("discovers login methods through typed Tauri command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.discoverLoginMethods("https://example.test");

    expect(invoke).toHaveBeenCalledWith("discover_login_methods", {
      homeserver: "https://example.test"
    });
  });

  test("refreshes current-session status with the Rust-owned trigger", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.refreshCurrentSessionStatus("manual");

    expect(invoke).toHaveBeenCalledWith("refresh_current_session_status", {
      trigger: "manual"
    });
  });

  test("passes OIDC login flow commands to Rust", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.startOidcLogin("https://example.test", "oauth");
    await api.completeOidcLogin(
      "https://example.test",
      "koushi-desktop://auth/callback?code=synthetic"
    );

    expect(invoke).toHaveBeenCalledWith("start_oidc_login", {
      homeserver: "https://example.test",
      method: "oauth"
    });
    expect(invoke).toHaveBeenCalledWith("complete_oidc_login", {
      homeserver: "https://example.test",
      callbackUrl: "koushi-desktop://auth/callback?code=synthetic"
    });
  });

  test("forwards trimmed chosen device display name on OIDC sign-in and omits blanks", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.startOidcLogin("https://example.test", "oauth", "  swarm:host-a:bot  ");
    await api.startOidcLogin("https://example.test", "oauth", "   ");

    expect(invoke).toHaveBeenNthCalledWith(1, "start_oidc_login", {
      homeserver: "https://example.test",
      method: "oauth",
      deviceDisplayName: "swarm:host-a:bot"
    });
    expect(invoke).toHaveBeenNthCalledWith(2, "start_oidc_login", {
      homeserver: "https://example.test",
      method: "oauth"
    });
  });

  test("binds OIDC login commands to the selected account tab", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    setRendererSelectedAccountTabId("add:2");

    const api = new TauriDesktopApi().forAccountTab("add:2");
    await api.startOidcLogin("https://example.test", "oauth");

    expect(invoke).toHaveBeenCalledWith("start_oidc_login", {
      homeserver: "https://example.test",
      method: "oauth",
      accountTabId: "add:2"
    });

    setRendererSelectedAccountTabId("account:other");
    await expect(api.startOidcLogin("https://example.test", "oauth")).rejects.toThrow(
      "account tab is no longer selected"
    );
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  test("binds account commands and no-argument calls to their owning tab", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    setRendererSelectedAccountTabId("add:2");

    const api = new TauriDesktopApi().forAccountTab("add:2");
    await api.discoverLoginMethods("https://example.test");
    await api.submitLogin(
      "https://example.test",
      "@alice:example.test",
      "synthetic-password",
      "",
      "linux"
    );
    await api.logout();
    await api.getSnapshot();
    await api.probeLocalEncryptionHealth();
    await api.resetLocalData();
    await api.previewRoomAddress(3, null);
    await api.settlementSnapshot();
    await api.resyncSnapshot();

    expect(invoke).toHaveBeenCalledWith("discover_login_methods", {
      homeserver: "https://example.test",
      accountTabId: "add:2"
    });
    expect(invoke).toHaveBeenCalledWith(
      "submit_login",
      expect.objectContaining({
        username: "@alice:example.test",
        accountTabId: "add:2"
      })
    );
    expect(invoke).toHaveBeenCalledWith("logout", { accountTabId: "add:2" });
    expect(invoke).toHaveBeenCalledWith("get_snapshot", { accountTabId: "add:2" });
    expect(invoke).toHaveBeenCalledWith("settlement_snapshot", { accountTabId: "add:2" });
    expect(invoke).toHaveBeenCalledWith("resync_snapshot", { accountTabId: "add:2" });
    expect(invoke).toHaveBeenCalledWith("probe_local_encryption_health", { accountTabId: "add:2" });
    expect(invoke).toHaveBeenCalledWith("reset_local_data", { accountTabId: "add:2" });
    expect(invoke).toHaveBeenCalledWith("preview_room_address", {
      createSessionId: 3,
      aliasLocalpart: null,
      accountTabId: "add:2"
    });
  });

  test("keeps an in-flight command bound after the selected tab changes", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolveInvoke!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(
      () => new Promise((resolve) => { resolveInvoke = resolve; }) as never
    );
    setRendererSelectedAccountTabId("account:alice");
    const api = new TauriDesktopApi().forAccountTab("account:alice");
    const pending = api.submitRecovery("synthetic-secret");

    expect(invoke).toHaveBeenCalledWith("submit_recovery", {
      secret: "synthetic-secret",
      accountTabId: "account:alice"
    });
    setRendererSelectedAccountTabId("account:bob");
    resolveInvoke({ ok: true });
    await expect(pending).resolves.toEqual({ ok: true });
  });

  test("timeline disposal fences event delivery before listener registration resolves", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let deliver!: (payload: CoreEventPayload) => void;
    let resolveRegistration!: (unlisten: () => void) => void;
    const registration = new Promise<() => void>((resolve) => { resolveRegistration = resolve; });
    const port = vi.spyOn(desktopEventPort, "listenCoreEvents").mockImplementation((listener) => {
      deliver = listener;
      return registration;
    });
    try {
      const listener = vi.fn();
      const unlisten = vi.fn();
      const dispose = createTauriTimelineTransport()!.listenCoreEvents(listener);
      deliver({ kind: "ResyncMarker" });
      dispose();
      deliver({ kind: "ResyncMarker" });
      resolveRegistration(unlisten);
      await registration;
      deliver({ kind: "ResyncMarker" });
      expect(listener).toHaveBeenCalledTimes(1);
      expect(unlisten).toHaveBeenCalledTimes(1);
    } finally {
      port.mockRestore();
    }
  });

  test("binds direct timeline transport calls to the current account tab", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    setRendererSelectedAccountTabId("account:alice");
    const transport = createTauriTimelineTransport("account:alice");
    expect(transport).not.toBeNull();

    await transport!.sendReaction("!room:example.test", "$event", "👍");
    expect(invoke).toHaveBeenCalledWith("send_reaction", {
      roomId: "!room:example.test",
      eventId: "$event",
      reactionKey: "👍",
      accountTabId: "account:alice"
    });

    setRendererSelectedAccountTabId("account:bob");
    await expect(
      transport!.sendReaction("!room:example.test", "$other", "👀")
    ).rejects.toThrow("account tab is no longer selected");
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  test("does not block a later command behind an unresolved settings request", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolveSettings!: (value: unknown) => void;
    const settings = new Promise<unknown>((resolve) => { resolveSettings = resolve; });
    vi.mocked(invoke).mockReturnValueOnce(settings as never);
    vi.mocked(invoke).mockResolvedValueOnce({ ok: true } as never);

    const api = new TauriDesktopApi();
    const pendingSettings = api.loadRoomSettings("!room:example.invalid");
    await expect(api.openThreadsList({ kind: "room", room_id: "!room:example.invalid" }))
      .resolves.toEqual({ ok: true });
    expect(invoke).toHaveBeenCalledTimes(2);

    resolveSettings({ ok: true });
    await expect(pendingSettings).resolves.toEqual({ ok: true });
  });

  test("passes soft logout reauth to the Rust session command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.submitSoftLogoutReauth("synthetic-password");

    expect(invoke).toHaveBeenCalledWith("submit_soft_logout_reauth", {
      password: "synthetic-password"
    });
  });

  test("passes explicit device cleanup stages to Rust without exposing remote policy", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.startDeviceCleanup();
    await api.submitDeviceCleanupUia(370, "synthetic-password");
    await api.eraseLocalDataAnyway();

    expect(invoke).toHaveBeenCalledWith("start_device_cleanup");
    expect(invoke).toHaveBeenCalledWith("submit_device_cleanup_uia", {
      flowId: 370,
      password: "synthetic-password"
    });
    expect(invoke).toHaveBeenCalledWith("erase_local_data_anyway");
  });

  test("passes settings patches to the Rust update_settings command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.updateSettings({ appearance: { theme: "dark", density: "comfortable" } });

    expect(invoke).toHaveBeenCalledWith("update_settings", {
      patch: { appearance: { theme: "dark", density: "comfortable" } }
    });
  });

  test("passes room URL-preview overrides to the dedicated Rust command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.setRoomUrlPreviewOverride("!room:example.invalid", false);

    expect(invoke).toHaveBeenCalledWith("set_room_url_preview_override", {
      roomId: "!room:example.invalid",
      enabled: false
    });
  });

  test("passes composer resolver facts to the Rust resolver command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.resolveComposerKeyAction(
      "main",
      {
        key: "enter",
        modifiers: { ctrl: false, meta: true, shift: false, alt: false },
        is_composing: false,
        selection: { start: 1, end: 3 }
      },
      { autocomplete_open: false, send_enabled: true }
    );

    expect(invoke).toHaveBeenCalledWith("resolve_composer_key_action", {
      surface: "main",
      keyEvent: {
        key: "enter",
        modifiers: { ctrl: false, meta: true, shift: false, alt: false },
        is_composing: false,
        selection: { start: 1, end: 3 }
      },
      autocompleteOpen: false,
      sendEnabled: true
    });
  });

  test("passes the renderer generation and composer draft lease to Rust", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const api = new TauriDesktopApi();
    const account = {
      homeserver: "https://example.invalid",
      userId: "@user:example.invalid",
      deviceId: "DEVICE"
    };
    const scope = {
      account: {
        homeserver: account.homeserver,
        user_id: account.userId,
        device_id: account.deviceId
      },
      target: { kind: "main" as const, room_id: "!room:example.invalid" }
    };

    await api.beginComposerDraftRendererGeneration();
    await api.acquireComposerDraftLease(scope, "renderer-7");
    await api.setComposerDraft(
      account,
      "lease-9",
      "renderer-7",
      "!room:example.invalid",
      documentFromText("body"),
      parseComposerDraftRevision("9007199254740993")
    );
    await api.releaseComposerDraftLease("lease-9", "renderer-7");

    expect(invoke).toHaveBeenCalledWith("begin_composer_draft_renderer_generation");
    expect(invoke).toHaveBeenCalledWith("acquire_composer_draft_lease", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      target: scope.target,
      rendererGeneration: "renderer-7"
    });
    expect(invoke).toHaveBeenCalledWith("set_composer_draft", {
      accountHomeserver: account.homeserver,
      accountUserId: account.userId,
      accountDeviceId: account.deviceId,
      leaseId: "lease-9",
      rendererGeneration: "renderer-7",
      roomId: "!room:example.invalid",
      document: documentFromText("body"),
      draftRevision: "9007199254740993"
    });
    expect(invoke).toHaveBeenCalledWith("release_composer_draft_lease", {
      leaseId: "lease-9",
      rendererGeneration: "renderer-7"
    });
  });

  test("passes a structured staged caption document through the Tauri command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const api = new TauriDesktopApi();
    const document = documentFromText("**caption**");

    await api.updateStagedUploadCaption(
      { kind: "main", room_id: "!room:example.invalid" },
      "staged-1",
      document
    );

    expect(invoke).toHaveBeenCalledWith("update_staged_upload_caption", {
      target: { kind: "main", room_id: "!room:example.invalid" },
      stagedId: "staged-1",
      document
    });
  });

  test("passes structured mention identity to send and edit commands without parallel text metadata", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const api = new TauriDesktopApi();
    const account = {
      homeserver: "https://example.invalid",
      userId: "@user:example.invalid",
      deviceId: "DEVICE"
    };
    const document = {
      version: 2 as const,
      inlines: [
        {
          kind: "mention" as const,
          target: {
            kind: "user" as const,
            user_id: "@alice:example.invalid",
            display_label: "Same Name"
          },
          display_label: "Same Name"
        }
      ]
    };

    await api.sendText(
      account,
      "lease",
      "renderer",
      "submission",
      "!room:example.invalid",
      document,
      parseComposerDraftRevision("1")
    );
    await api.scheduleSend(
      account,
      "lease",
      "renderer",
      { kind: "main", room_id: "!room:example.invalid" },
      document,
      1_900_000_000_000,
      parseComposerDraftRevision("1")
    );
    await api.editMessage("!room:example.invalid", "$event", document);

    expect(invoke).toHaveBeenCalledWith(
      "send_text",
      expect.objectContaining({ document })
    );
    expect(invoke).toHaveBeenCalledWith(
      "schedule_send",
      expect.objectContaining({
        target: { kind: "main", room_id: "!room:example.invalid" },
        document,
        sendAtMs: 1_900_000_000_000
      })
    );
    expect(invoke).toHaveBeenCalledWith("edit_message", {
      roomId: "!room:example.invalid",
      eventId: "$event",
      document
    });
    expect(
      vi.mocked(invoke).mock.calls.flatMap(([, args]) => Object.keys(args ?? {}))
    ).not.toContain("mentions");
  });

  test("passes E2EE trust actions to Rust-owned commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.bootstrapCrossSigning();
    await api.enableKeyBackup();
    await api.acceptVerification(41);
    await api.confirmSasVerification(42);
    await api.cancelVerification(43);
    await api.resetIdentity();
    await api.cancelIdentityReset(44);
    await api.submitIdentityResetPassword(44, "synthetic-password");
    await api.submitIdentityResetOAuth(45);

    expect(invoke).toHaveBeenCalledWith("bootstrap_cross_signing");
    expect(invoke).toHaveBeenCalledWith("enable_key_backup");
    expect(invoke).toHaveBeenCalledWith("accept_verification", { flowId: 41 });
    expect(invoke).toHaveBeenCalledWith("confirm_sas_verification", { flowId: 42 });
    expect(invoke).toHaveBeenCalledWith("cancel_verification", { flowId: 43 });
    expect(invoke).toHaveBeenCalledWith("reset_identity");
    expect(invoke).toHaveBeenCalledWith("cancel_identity_reset", { flowId: 44 });
    expect(invoke).toHaveBeenCalledWith("submit_identity_reset_password", {
      flowId: 44,
      password: "synthetic-password"
    });
    expect(invoke).toHaveBeenCalledWith("submit_identity_reset_oauth", { flowId: 45 });
  });

  test("passes E2EE key-management actions to Rust-owned commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.exportRoomKeys("/tmp/export.txt", "room-key-passphrase");
    await api.importRoomKeys("/tmp/import.txt", "room-key-passphrase");
    await api.chooseRoomKeyExportDestination("Room key export");
    await api.chooseRoomKeyImportSource("Room key import");
    await api.bootstrapSecureBackup("secure-backup-passphrase", { kind: "initialSetup" });
    await api.changeSecureBackupPassphrase(
      "old-secure-backup-passphrase",
      "new-secure-backup-passphrase"
    );
    await api.saveSecureBackupRecoveryKey(41, "/tmp/recovery.txt");
    await api.confirmSecureBackupRecoveryKeySaved(41);

    // The adapter owns the room-key file dialogs (debug QA can answer them).
    expect(invoke).toHaveBeenCalledWith("choose_room_key_export_destination", {
      dialogTitle: "Room key export"
    });
    expect(invoke).toHaveBeenCalledWith("choose_room_key_import_source", {
      dialogTitle: "Room key import"
    });
    expect(invoke).toHaveBeenCalledWith("export_room_keys", {
      destinationPath: "/tmp/export.txt",
      passphrase: "room-key-passphrase"
    });
    expect(invoke).toHaveBeenCalledWith("import_room_keys", {
      sourcePath: "/tmp/import.txt",
      passphrase: "room-key-passphrase"
    });
    // #927: setup and passphrase change reveal the key on screen; no
    // destination is part of either command.
    expect(invoke).toHaveBeenCalledWith("bootstrap_secure_backup", {
      passphrase: "secure-backup-passphrase",
      intent: { kind: "initialSetup" }
    });
    expect(invoke).toHaveBeenCalledWith("change_secure_backup_passphrase", {
      oldSecret: "old-secure-backup-passphrase",
      newPassphrase: "new-secure-backup-passphrase"
    });
    // The optional save and the explicit confirmation carry only the reveal
    // correlation (and the native path); the key never travels back.
    expect(invoke).toHaveBeenCalledWith("save_secure_backup_recovery_key", {
      revealRequestId: 41,
      recoveryKeyDestinationPath: "/tmp/recovery.txt"
    });
    expect(invoke).toHaveBeenCalledWith("confirm_secure_backup_recovery_key_saved", {
      revealRequestId: 41
    });
  });

  test("passes secure backup gate actions to their dedicated Rust commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.recoverSecureBackup("secure-backup-recovery-key");
    await api.bootstrapSecureBackup("secure-backup-passphrase", { kind: "initialSetup" });
    await api.bootstrapSecureBackup("reenable-passphrase", { kind: "reenable", confirmed: true });
    await api.retrySecureBackupInspection();

    expect(invoke).toHaveBeenCalledWith("recover_secure_backup", {
      secret: "secure-backup-recovery-key"
    });
    expect(invoke).toHaveBeenCalledWith("bootstrap_secure_backup", {
      passphrase: "secure-backup-passphrase",
      intent: { kind: "initialSetup" }
    });
    expect(invoke).toHaveBeenCalledWith("bootstrap_secure_backup", {
      passphrase: "reenable-passphrase",
      intent: { kind: "reenable", confirmed: true }
    });
    expect(invoke).toHaveBeenCalledWith("retry_secure_backup_inspection");
  });

  test("passes reaction actions to Rust-owned timeline commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.sendReaction("!room:example.invalid", "$event:example.invalid", "👍");
    await api.redactReaction(
      "!room:example.invalid",
      "$event:example.invalid",
      "👍",
      "$reaction:example.invalid"
    );

    expect(invoke).toHaveBeenCalledWith("send_reaction", {
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      reactionKey: "👍"
    });
    expect(invoke).toHaveBeenCalledWith("redact_reaction", {
      roomId: "!room:example.invalid",
      eventId: "$event:example.invalid",
      reactionKey: "👍",
      reactionEventId: "$reaction:example.invalid"
    });
  });

  test("passes poll actions to Rust-owned timeline commands (#50)", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.startPoll(
      "!room:example.invalid",
      "Favorite tea?",
      ["Sencha", "Hojicha"],
      "undisclosed",
      1
    );
    await api.castPollVote("!room:example.invalid", "$poll:example.invalid", ["opt-1"]);
    await api.endPoll("!room:example.invalid", "$poll:example.invalid");

    expect(invoke).toHaveBeenCalledWith("start_poll", {
      roomId: "!room:example.invalid",
      question: "Favorite tea?",
      options: ["Sencha", "Hojicha"],
      kind: "undisclosed",
      maxSelections: 1
    });
    expect(invoke).toHaveBeenCalledWith("cast_poll_vote", {
      roomId: "!room:example.invalid",
      pollEventId: "$poll:example.invalid",
      optionIds: ["opt-1"]
    });
    expect(invoke).toHaveBeenCalledWith("end_poll", {
      roomId: "!room:example.invalid",
      pollEventId: "$poll:example.invalid"
    });
  });

  test("passes send queue actions to Rust-owned timeline commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.retrySend("!room:example.invalid", "txn-retry");
    await api.cancelSend("!room:example.invalid", "txn-cancel");

    expect(invoke).toHaveBeenCalledWith("retry_send", {
      roomId: "!room:example.invalid",
      transactionId: "txn-retry"
    });
    expect(invoke).toHaveBeenCalledWith("cancel_send", {
      roomId: "!room:example.invalid",
      transactionId: "txn-cancel"
    });
  });

  test("passes profile actions to Rust-owned account commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.setDisplayName("Alice");
    await api.setAvatar("image/png", [1, 2, 3, 4]);
    await api.setLocalUserAlias("@target:example.invalid", "Desk Alias");
    await api.setLocalUserAlias("@target:example.invalid", null);

    expect(invoke).toHaveBeenCalledWith("set_display_name", { displayName: "Alice" });
    expect(invoke).toHaveBeenCalledWith("set_avatar", {
      mimeType: "image/png",
      bytes: [1, 2, 3, 4]
    });
    expect(invoke).toHaveBeenCalledWith("set_local_user_alias", {
      userId: "@target:example.invalid",
      alias: "Desk Alias"
    });
    expect(invoke).toHaveBeenCalledWith("set_local_user_alias", {
      userId: "@target:example.invalid",
      alias: null
    });
  });

  test("passes invite and DM actions to Rust-owned room commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.acceptInvite("!invite:example.invalid");
    await api.declineInvite("!decline:example.invalid");
    await api.joinRoom("!child:example.invalid");
    await api.startDirectMessage("@target:example.invalid", false);
    await api.startAdvisoryDirectMessage(
      "@target:example.invalid",
      documentFromText("advice"),
      false,
      "!open:example.invalid"
    );
    await api.inviteUser("!room:example.invalid", "@target:example.invalid");

    expect(invoke).toHaveBeenCalledWith("accept_invite", {
      roomId: "!invite:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("decline_invite", {
      roomId: "!decline:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("join_room", {
      roomId: "!child:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("start_direct_message", {
      userId: "@target:example.invalid",
      createIfMissing: false
    });
    expect(invoke).toHaveBeenCalledWith("start_advisory_direct_message", {
      userId: "@target:example.invalid",
      document: documentFromText("advice"),
      createIfMissing: false,
      occupiedEditorRoomId: "!open:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("invite_user", {
      roomId: "!room:example.invalid",
      userId: "@target:example.invalid"
    });
  });

  test("passes public directory actions to Rust-owned room commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.queryDirectory({
      term: "public rooms",
      server_name: "example.invalid",
      limit: 20,
      since: "page-2"
    });
    await api.joinDirectoryRoom("#public:example.invalid", ["example.invalid"]);

    expect(invoke).toHaveBeenCalledWith("query_directory", {
      term: "public rooms",
      serverName: "example.invalid",
      limit: 20,
      since: "page-2"
    });
    expect(invoke).toHaveBeenCalledWith("join_directory_room", {
      roomIdOrAlias: "#public:example.invalid",
      viaServers: ["example.invalid"]
    });
  });

  test("passes room management actions to Rust-owned room commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.loadRoomSettings("!room:example.invalid");
    await api.queryMentionCandidates("!room:example.invalid", "thread", "ali");
    await api.repairRoomTimeline("!room:example.invalid");
    await api.forceRotateOutboundSession("!room:example.invalid");
    await api.updateRoomSetting("!room:example.invalid", {
      topic: "Private topic"
    });
    await api.moderateRoomMember(
      "!room:example.invalid",
      "@target:example.invalid",
      "kick",
      "Private reason"
    );
    await api.updateRoomMemberRole("!room:example.invalid", "@target:example.invalid", 50);

    expect(invoke).toHaveBeenCalledWith("load_room_settings", {
      roomId: "!room:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("query_mention_candidates", {
      roomId: "!room:example.invalid",
      surface: "thread",
      query: "ali"
    });
    expect(invoke).toHaveBeenCalledWith("repair_room_timeline", {
      roomId: "!room:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("force_rotate_outbound_session", {
      roomId: "!room:example.invalid"
    });
    expect(invoke).toHaveBeenCalledWith("update_room_setting", {
      roomId: "!room:example.invalid",
      change: { topic: "Private topic" }
    });
    expect(invoke).toHaveBeenCalledWith("moderate_room_member", {
      roomId: "!room:example.invalid",
      targetUserId: "@target:example.invalid",
      action: "kick",
      reason: "Private reason"
    });
    expect(invoke).toHaveBeenCalledWith("update_room_member_role", {
      roomId: "!room:example.invalid",
      targetUserId: "@target:example.invalid",
      powerLevel: 50
    });
  });

  test("passes Space member audit actions with the generation fence", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.loadSpaceMembers("!space:example.invalid", 4);
    await api.inviteUserToSpace(
      "!space:example.invalid",
      "@target:example.invalid",
      4
    );

    expect(invoke).toHaveBeenCalledWith("load_space_members", {
      spaceId: "!space:example.invalid",
      generation: 4
    });
    expect(invoke).toHaveBeenCalledWith("invite_user_to_space", {
      spaceId: "!space:example.invalid",
      userId: "@target:example.invalid",
      generation: 4
    });

    await api.cancelSpaceInvite("!space:example.invalid", "@target:example.invalid", 4);

    expect(invoke).toHaveBeenCalledWith("cancel_space_invite", {
      spaceId: "!space:example.invalid",
      userId: "@target:example.invalid",
      generation: 4
    });

    await api.updateSpaceMemberRole(
      "!space:example.invalid",
      "@target:example.invalid",
      4,
      "revision-1",
      0,
      50,
      false
    );
    expect(invoke).toHaveBeenCalledWith("update_space_member_role", {
      spaceId: "!space:example.invalid",
      userId: "@target:example.invalid",
      generation: 4,
      expectedPowerLevelsRevision: "revision-1",
      expectedPowerLevel: 0,
      powerLevel: 50,
      confirmed: false
    });
  });

  test("reads receipt resources through the scoped installed revision", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.readReceiptReaderResource(
      "scope-7",
      "revision-9",
      "avatar/0000000000000001"
    );

    expect(invoke).toHaveBeenCalledWith("read_receipt_reader_resource", {
      scope: "scope-7",
      revision: "revision-9",
      sourceRef: "avatar/0000000000000001"
    });
  });

  test("passes activity actions to Rust-owned activity commands", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.openActivity();
    await api.setActivityTab("unread");
    await api.paginateActivity("recent", "recent-page-2");
    await api.retryActivityResolution();
    await api.markActivityRead({
      kind: "room",
      room_id: "!room:example.invalid",
      up_to_event_id: "$event:example.invalid"
    });
    await api.closeActivity();

    expect(invoke).toHaveBeenCalledWith("open_activity");
    expect(invoke).toHaveBeenCalledWith("set_activity_tab", { tab: "unread" });
    expect(invoke).toHaveBeenCalledWith("paginate_activity", {
      tab: "recent",
      cursor: "recent-page-2"
    });
    expect(invoke).toHaveBeenCalledWith("retry_activity_resolution");
    expect(invoke).toHaveBeenCalledWith("mark_activity_read", {
      target: {
        kind: "room",
        room_id: "!room:example.invalid",
        up_to_event_id: "$event:example.invalid"
      }
    });
    expect(invoke).toHaveBeenCalledWith("close_activity");
  });

  test("passes credential health probe to Rust-owned account command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });

    const api = new TauriDesktopApi();
    await api.probeLocalEncryptionHealth();

    expect(invoke).toHaveBeenCalledWith("probe_local_encryption_health");
  });
});
