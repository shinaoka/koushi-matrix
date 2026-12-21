import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, test } from "vitest";

import { KeyboardSettingsPanel } from "./KeyboardSettingsPanel";
import type { NotificationDeliverySettings } from "../domain/types";

// Mirrors the Rust default for the required `SettingsValues.delivery` field.
const defaultDelivery: NotificationDeliverySettings = {
  sinks: []
};

describe("KeyboardSettingsPanel", () => {
  test("renders Element-like shortcut groups and parity statuses", () => {
    const markup = renderToStaticMarkup(
      <KeyboardSettingsPanel
        labelProfile={{ platform: "windows", modLabel: "Ctrl" }}
        settings={{
          values: {
            locale: { language_tag: null, text_direction: "auto" },
            appearance: { theme: "system", density: "comfortable" },
            typography: { font: "system", emoji: "system" },
            keyboard: { composer_send_shortcut: "enter" },
            composer: { math_mode: true, recent_emojis: [] },
            quick_reactions: { reactions: null },
            gif_picker: { enabled: false, provider: "giphy", rating: "pg" },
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
        }}
        onUpdateSettings={() => undefined}
      />
    );

    expect(markup).toContain("Keyboard");
    expect(markup).toContain("Composer");
    expect(markup).toContain("Room List");
    expect(markup).toContain("Ctrl/Cmd");
    expect(markup).not.toContain("Keyboard settings");
    expect(markup).toContain("same");
    expect(markup).toContain("deferred");
  });

  test("renders the Rust-owned composer send shortcut selection", () => {
    const markup = renderToStaticMarkup(
      <KeyboardSettingsPanel
        labelProfile={{ platform: "macos", modLabel: "Cmd" }}
        settings={{
          values: {
            locale: { language_tag: null, text_direction: "auto" },
            appearance: { theme: "system", density: "comfortable" },
            typography: { font: "system", emoji: "system" },
            keyboard: { composer_send_shortcut: "modEnter" },
            composer: { math_mode: true, recent_emojis: [] },
            quick_reactions: { reactions: null },
            gif_picker: { enabled: false, provider: "giphy", rating: "pg" },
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
              speed: "standard",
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
          persistence: { kind: "saving", request_id: 7 }
        } as const}
        onUpdateSettings={() => undefined}
      />
    );

    expect(markup).toContain("Composer send shortcut");
    expect(markup).toContain("Enter sends");
    expect(markup).toContain("Cmd+Enter sends");
    expect(markup).toContain('aria-pressed="true"');
    expect(markup).toContain("Saving");
  });
});
