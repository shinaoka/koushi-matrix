// @vitest-environment jsdom
import { act, cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { setAppStoreSnapshot } from "../../domain/appStore";
import type { DesktopSnapshot, SettingsState } from "../../domain/types";
import { t } from "../../i18n/messages";
import { defaultSnapshotResponse } from "../../test/tauriIpcMock";
import { RoomHistorySection } from "./RoomHistorySection";

function pendingUpdate() {
  return vi.fn(() => new Promise<void>(() => undefined));
}

function settingsFixture(capacity = 20, persistence: SettingsState["persistence"] = { kind: "idle" }): SettingsState {
  const snapshot = defaultSnapshotResponse() as unknown as DesktopSnapshot;
  return {
    ...snapshot.state.domain.settings,
    values: {
      ...snapshot.state.domain.settings.values,
      room_history: { inactive_room_capacity: capacity }
    },
    persistence
  };
}

function snapshotWithPersistFailure(): DesktopSnapshot {
  const snapshot = defaultSnapshotResponse() as unknown as DesktopSnapshot;
  snapshot.state.ui.errors = [
    {
      code: "settings_persist_failed",
      message: "Settings could not be saved",
      recoverable: true
    }
  ];
  return snapshot;
}

describe("RoomHistorySection (#2615)", () => {
  afterEach(() => {
    cleanup();
    setAppStoreSnapshot(null);
  });

  test("shows the Rust-projected default and the zero/effects notes", () => {
    render(
      <RoomHistorySection
        settings={settingsFixture(20)}
        isSaving={false}
        onUpdateSettings={vi.fn()}
      />
    );
    expect((screen.getByTestId("room-history-input") as HTMLInputElement).value).toBe("20");
    expect(screen.getByTestId("room-history-effective").textContent).toContain(
      t("settings.roomHistoryEffective", { count: "20" })
    );
    expect(screen.getByText(t("settings.roomHistoryZeroNote"))).toBeTruthy();
    expect(screen.getByText(t("settings.roomHistoryEffectsNote"))).toBeTruthy();
    expect((screen.getByTestId("room-history-reset") as HTMLButtonElement).disabled).toBe(true);
  });

  test.each([
    ["smaller", "5"],
    ["larger", "45"],
    ["zero", "0"]
  ])("submits a %s value as an app-scoped room_history patch", (_kind, value) => {
    const onUpdateSettings = pendingUpdate();
    render(
      <RoomHistorySection
        settings={settingsFixture(20)}
        isSaving={false}
        onUpdateSettings={onUpdateSettings}
      />
    );
    const input = screen.getByTestId("room-history-input");
    fireEvent.change(input, { target: { value } });
    // Typing a draft never presents it as the confirmed effective value.
    expect(screen.getByTestId("room-history-effective").textContent).toContain(
      t("settings.roomHistoryEffective", { count: "20" })
    );
    fireEvent.click(screen.getByTestId("room-history-save"));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      scope: "app",
      room_history: { inactive_room_capacity: Number(value) }
    });
  });

  test("reset returns to the Rust default with an app-scoped patch", () => {
    const onUpdateSettings = pendingUpdate();
    render(
      <RoomHistorySection
        settings={settingsFixture(7)}
        isSaving={false}
        onUpdateSettings={onUpdateSettings}
      />
    );
    fireEvent.click(screen.getByTestId("room-history-reset"));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      scope: "app",
      room_history: { inactive_room_capacity: 20 }
    });
  });

  test.each(["", "abc", "-1", "201", "1.5", "999", "+5"])(
    "rejects invalid input %j without dispatching or changing the effective limit",
    (value) => {
      const onUpdateSettings = pendingUpdate();
      render(
        <RoomHistorySection
          settings={settingsFixture(20)}
          isSaving={false}
          onUpdateSettings={onUpdateSettings}
        />
      );
      const input = screen.getByTestId("room-history-input");
      fireEvent.change(input, { target: { value } });
      fireEvent.click(screen.getByTestId("room-history-save"));
      expect(onUpdateSettings).not.toHaveBeenCalled();
      expect(screen.getByTestId("room-history-validation-error")).toBeTruthy();
      expect(input.getAttribute("aria-invalid")).toBe("true");
      expect(screen.getByTestId("room-history-effective").textContent).toContain(
        t("settings.roomHistoryEffective", { count: "20" })
      );
    }
  );

  test("Enter submits a valid value and IME confirmation Enter does not", () => {
    vi.useFakeTimers();
    try {
      const onUpdateSettings = pendingUpdate();
      render(
        <RoomHistorySection
          settings={settingsFixture(20)}
          isSaving={false}
          onUpdateSettings={onUpdateSettings}
        />
      );
      const input = screen.getByTestId("room-history-input");
      const form = input.closest("form") as HTMLFormElement;
      fireEvent.change(input, { target: { value: "9" } });

      fireEvent.compositionStart(input);
      const imeEnter = createEvent.keyDown(input, {
        key: "Enter",
        code: "Enter",
        keyCode: 229,
        isComposing: true
      });
      fireEvent(input, imeEnter);
      fireEvent.submit(form);
      expect(imeEnter.defaultPrevented).toBe(false);
      expect(onUpdateSettings).not.toHaveBeenCalled();

      fireEvent.compositionEnd(input);
      vi.runAllTimers();
      fireEvent.keyDown(input, { key: "Enter", code: "Enter", keyCode: 13 });
      fireEvent.submit(form);
      expect(onUpdateSettings).toHaveBeenCalledWith({
        scope: "app",
        room_history: { inactive_room_capacity: 9 }
      });
    } finally {
      vi.useRealTimers();
    }
  });

  test("a failed save keeps the previous effective limit and clears retry when the draft changes", async () => {
    let resolveSave: (() => void) | null = null;
    const onUpdateSettings = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveSave = resolve;
        })
    );
    render(
      <RoomHistorySection
        settings={settingsFixture(20)}
        isSaving={false}
        onUpdateSettings={onUpdateSettings}
      />
    );
    const input = screen.getByTestId("room-history-input");
    fireEvent.change(input, { target: { value: "5" } });
    fireEvent.click(screen.getByTestId("room-history-save"));
    expect(onUpdateSettings).toHaveBeenCalledWith({
      scope: "app",
      room_history: { inactive_room_capacity: 5 }
    });

    // Core rolls a failed write back to the committed value and records the error.
    await act(async () => {
      setAppStoreSnapshot(snapshotWithPersistFailure());
      resolveSave?.();
    });

    expect(await screen.findByTestId("room-history-save-error")).toBeTruthy();
    expect(screen.getByTestId("room-history-effective").textContent).toContain(
      t("settings.roomHistoryEffective", { count: "20" })
    );
    expect((screen.getByTestId("room-history-input") as HTMLInputElement).value).toBe("5");
    expect(screen.getByTestId("room-history-retry")).toBeTruthy();

    fireEvent.change(input, { target: { value: "45" } });
    expect(screen.queryByTestId("room-history-retry")).toBeNull();
    expect(screen.queryByTestId("room-history-save-error")).toBeNull();
  });

  test("retry resubmits the failed target", async () => {
    let resolveFirst: (() => void) | null = null;
    const onUpdateSettings = vi
      .fn<() => Promise<void>>()
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve) => {
            resolveFirst = resolve;
          })
      )
      .mockResolvedValue(undefined);
    render(
      <RoomHistorySection
        settings={settingsFixture(20)}
        isSaving={false}
        onUpdateSettings={onUpdateSettings}
      />
    );
    const input = screen.getByTestId("room-history-input");
    fireEvent.change(input, { target: { value: "5" } });
    fireEvent.click(screen.getByTestId("room-history-save"));
    await act(async () => {
      setAppStoreSnapshot(snapshotWithPersistFailure());
      resolveFirst?.();
    });
    expect(await screen.findByTestId("room-history-retry")).toBeTruthy();

    fireEvent.click(screen.getByTestId("room-history-retry"));
    expect(onUpdateSettings).toHaveBeenLastCalledWith({
      scope: "app",
      room_history: { inactive_room_capacity: 5 }
    });
  });

  test("a rejected command clears the pending guard and offers retry", async () => {
    const onUpdateSettings = vi.fn(() => Promise.reject(new Error("ipc failed")));
    render(
      <RoomHistorySection
        settings={settingsFixture(20)}
        isSaving={false}
        onUpdateSettings={onUpdateSettings}
      />
    );
    fireEvent.change(screen.getByTestId("room-history-input"), { target: { value: "5" } });
    fireEvent.click(screen.getByTestId("room-history-save"));

    expect(await screen.findByTestId("room-history-save-error")).toBeTruthy();
    expect(screen.getByTestId("room-history-effective").textContent).toContain(
      t("settings.roomHistoryEffective", { count: "20" })
    );
    expect((screen.getByTestId("room-history-input") as HTMLInputElement).value).toBe("5");
    expect((screen.getByTestId("room-history-save") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByTestId("room-history-retry"));
    expect(onUpdateSettings).toHaveBeenCalledTimes(2);
  });
});
