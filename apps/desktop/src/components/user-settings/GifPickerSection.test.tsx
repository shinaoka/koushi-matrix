// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import type { DesktopSnapshot, SettingsState } from "../../domain/types";
import { defaultSnapshotResponse } from "../../test/tauriIpcMock";
import { GifPickerSection } from "./GifPickerSection";

function settingsFixture(enabled = false): SettingsState {
  const snapshot = defaultSnapshotResponse() as unknown as DesktopSnapshot;
  return {
    ...snapshot.state.domain.settings,
    values: {
      ...snapshot.state.domain.settings.values,
      gif_picker: { enabled, provider: "giphy", rating: "pg" }
    }
  };
}

describe("GifPickerSection (#2202)", () => {
  afterEach(() => {
    cleanup();
  });

  test("defaults to off, updates settings with app scope, and clears API key input on submit", () => {
    const onUpdateSettings = vi.fn();
    const onSetKey = vi.fn();
    const onClearKey = vi.fn();

    render(
      <GifPickerSection
        settings={settingsFixture(false)}
        gifPickerState={{
          api_key_configured: false,
          key_mutation: { kind: "idle" },
          search: { kind: "idle" },
          media_cache: {}
        }}
        isSaving={false}
        onUpdateSettings={onUpdateSettings}
        onSetGifProviderApiKey={onSetKey}
        onClearGifProviderApiKey={onClearKey}
      />
    );

    const toggle = screen.getByTestId("settings-gif-picker-enabled-toggle") as HTMLInputElement;
    expect(toggle.checked).toBe(false);
    fireEvent.click(toggle);
    expect(onUpdateSettings).toHaveBeenCalledWith({
      scope: "app",
      gif_picker: { enabled: true, provider: "giphy", rating: "pg" }
    });

    fireEvent.click(screen.getByTestId("settings-gif-rating-g"));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      scope: "app",
      gif_picker: { enabled: false, provider: "giphy", rating: "g" }
    });

    const input = screen.getByTestId("settings-gif-api-key-input") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "synthetic-test-key-xyz" } });
    fireEvent.click(screen.getByTestId("settings-gif-api-key-save"));
    expect(onSetKey).toHaveBeenCalledWith("giphy", "synthetic-test-key-xyz");
    // Input is cleared immediately so the secret never lingers in the DOM.
    expect(input.value).toBe("");
  });

  test("offers Remove key when configured and surfaces typed key errors", () => {
    const onClearKey = vi.fn();
    render(
      <GifPickerSection
        settings={settingsFixture(true)}
        gifPickerState={{
          api_key_configured: true,
          key_mutation: { kind: "failed", failure_kind: "invalid_secret" },
          search: { kind: "idle" },
          media_cache: {}
        }}
        isSaving={false}
        onUpdateSettings={vi.fn()}
        onSetGifProviderApiKey={vi.fn()}
        onClearGifProviderApiKey={onClearKey}
      />
    );

    expect(screen.getByTestId("settings-gif-api-key-error")).toBeTruthy();
    fireEvent.click(screen.getByTestId("settings-gif-api-key-remove"));
    expect(onClearKey).toHaveBeenCalledWith("giphy");
  });
});
