/**
 * Headless spec: the desktop surface for the app-wide inactive room-history
 * limit (#2615, Phase B of #2614).
 *
 * The harness mirrors the Rust-projected settings snapshot and command
 * contract: the UI must render the Rust value, submit typed app-scoped
 * `update_settings` patches, keep an uncommitted/failed value out of the
 * effective display, and preserve the open room and its draft.
 */

import { expect, test, type Page } from "@playwright/test";

import { t } from "../src/i18n/messages";
import type { AccountTabsSnapshot, DesktopSnapshot } from "../src/domain/types";
import { gotoReadyShell, invocationCount } from "./support/basicOperations";

async function openAppPreferences(page: Page) {
  await page
    .getByRole("button", { name: t("settings.appSettings"), exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: t("settings.appSettings"),
    exact: true
  });
  await expect(dialog).toBeVisible();
  await dialog
    .getByRole("tab", { name: t("settings.categoryPreferences"), exact: true })
    .click();
  const section = dialog.getByRole("region", { name: t("settings.roomHistory") });
  await expect(section).toBeVisible();
  return { dialog, section };
}

function input(section: ReturnType<Page["locator"]>) {
  return section.getByTestId("room-history-input");
}

async function latestUpdateSettingsArgs(page: Page): Promise<unknown> {
  return page.evaluate(
    () =>
      (
        window as unknown as {
          __harness: { invocationsOf(c: string): { args: unknown }[] };
        }
      ).__harness.invocationsOf("update_settings").at(-1)?.args
  );
}

async function settingsSnapshot(page: Page) {
  return page.evaluate(
    () =>
      window.__harness.currentSnapshot().state.domain.settings.values
  );
}

test("fresh profile shows the effective default of 20 rooms and the zero/effects notes", async ({
  page
}) => {
  await gotoReadyShell(page);
  const { section } = await openAppPreferences(page);

  await expect(input(section)).toHaveValue("20");
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "20" })
  );
  await expect(section.getByText(t("settings.roomHistoryDefault", { count: "20" }))).toBeVisible();
  await expect(section.getByText(t("settings.roomHistoryDescription"))).toBeVisible();
  await expect(section.getByText(t("settings.roomHistoryZeroNote"))).toBeVisible();
  await expect(section.getByText(t("settings.roomHistoryEffectsNote"))).toBeVisible();
  await expect(section.getByTestId("room-history-reset")).toBeDisabled();
});

test("valid smaller and larger values dispatch typed app patches and preserve unrelated settings", async ({
  page
}) => {
  await gotoReadyShell(page);
  const before = await settingsSnapshot(page);
  await page.evaluate(() => window.__harness.clearInvocations());
  const { section } = await openAppPreferences(page);

  await input(section).fill("5");
  // A typed draft is not displayed as the effective limit before it saves.
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "20" })
  );
  await section.getByTestId("room-history-save").click();
  await expect.poll(() => invocationCount(page, "update_settings")).toBe(1);
  expect(await latestUpdateSettingsArgs(page)).toEqual({
    patch: { scope: "app", room_history: { inactive_room_capacity: 5 } }
  });
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "5" })
  );
  await expect(input(section)).toHaveValue("5");
  await expect(section.getByTestId("room-history-reset")).toBeEnabled();

  await input(section).fill("45");
  await section.getByTestId("room-history-save").click();
  await expect.poll(() => invocationCount(page, "update_settings")).toBe(2);
  expect(await latestUpdateSettingsArgs(page)).toEqual({
    patch: { scope: "app", room_history: { inactive_room_capacity: 45 } }
  });
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "45" })
  );

  const after = await settingsSnapshot(page);
  expect(after.room_history).toEqual({ inactive_room_capacity: 45 });
  expect(after.appearance).toEqual(before.appearance);
  expect(after.webview).toEqual(before.webview);
  expect(after.search_crawler).toEqual(before.search_crawler);
  expect(after.notifications).toEqual(before.notifications);
  expect(after.sidebar).toEqual(before.sidebar);
});

test("zero is accepted as the agreed zero behavior and reset returns to 20", async ({ page }) => {
  await gotoReadyShell(page);
  await page.evaluate(() => window.__harness.clearInvocations());
  const { section } = await openAppPreferences(page);

  await input(section).fill("0");
  await section.getByTestId("room-history-save").click();
  await expect.poll(() => invocationCount(page, "update_settings")).toBe(1);
  expect(await latestUpdateSettingsArgs(page)).toEqual({
    patch: { scope: "app", room_history: { inactive_room_capacity: 0 } }
  });
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "0" })
  );
  await expect(section.getByText(t("settings.roomHistoryZeroNote"))).toBeVisible();

  await section.getByTestId("room-history-reset").click();
  await expect.poll(() => invocationCount(page, "update_settings")).toBe(2);
  expect(await latestUpdateSettingsArgs(page)).toEqual({
    patch: { scope: "app", room_history: { inactive_room_capacity: 20 } }
  });
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "20" })
  );
  await expect(input(section)).toHaveValue("20");
  await expect(section.getByTestId("room-history-reset")).toBeDisabled();
});

test("invalid and out-of-range input is reported without dispatching or changing the effective limit", async ({
  page
}) => {
  await gotoReadyShell(page);
  await page.evaluate(() => window.__harness.clearInvocations());
  const { section } = await openAppPreferences(page);

  for (const value of ["", "abc", "-1", "201", "1.5"]) {
    await input(section).fill(value);
    await section.getByTestId("room-history-save").click();
    await expect(section.getByTestId("room-history-validation-error")).toBeVisible();
    await expect(input(section)).toHaveAttribute("aria-invalid", "true");
    await expect(section.getByTestId("room-history-effective")).toContainText(
      t("settings.roomHistoryEffective", { count: "20" })
    );
    expect(await invocationCount(page, "update_settings")).toBe(0);
  }
});

test("a failed save keeps the previous effective limit and retry succeeds", async ({ page }) => {
  await gotoReadyShell(page);
  await page.evaluate(() => {
    const harness = (window as unknown as {
      __harness: {
        currentSnapshot(): DesktopSnapshot;
        setCommandResponse(command: string, response: unknown): void;
      };
    }).__harness;
    let attempt = 0;
    harness.setCommandResponse("update_settings", ({ patch }: { patch?: { room_history?: { inactive_room_capacity?: number } } }) => {
      const snapshot = structuredClone(harness.currentSnapshot());
      const capacity = patch?.room_history?.inactive_room_capacity;
      snapshot.state.domain.settings.persistence = { kind: "idle" };
      attempt += 1;
      if (attempt === 1) {
        // Rust rolls a failed write back to the committed value.
        snapshot.state.ui.errors = [
          ...snapshot.state.ui.errors,
          {
            code: "settings_persist_failed",
            message: "Settings could not be saved",
            recoverable: true
          }
        ];
      } else {
        if (typeof capacity === "number") {
          snapshot.state.domain.settings.values.room_history = {
            inactive_room_capacity: capacity
          };
        }
        snapshot.state.ui.errors = snapshot.state.ui.errors.filter(
          (error) => error.code !== "settings_persist_failed"
        );
      }
      return snapshot;
    });
  });
  await page.evaluate(() => window.__harness.clearInvocations());
  const { section } = await openAppPreferences(page);

  await input(section).fill("5");
  await section.getByTestId("room-history-save").click();
  await expect(section.getByTestId("room-history-save-error")).toBeVisible();
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "20" })
  );
  await expect(input(section)).toHaveValue("5");
  await expect(section.getByTestId("room-history-retry")).toBeVisible();

  await section.getByTestId("room-history-retry").click();
  await expect(section.getByTestId("room-history-save-error")).toHaveCount(0);
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "5" })
  );
  expect(await invocationCount(page, "update_settings")).toBe(2);
  expect(await latestUpdateSettingsArgs(page)).toEqual({
    patch: { scope: "app", room_history: { inactive_room_capacity: 5 } }
  });
});

test("a saved custom value survives an app restart", async ({ page }) => {
  await gotoReadyShell(page);
  const { section } = await openAppPreferences(page);
  await input(section).fill("7");
  await section.getByTestId("room-history-save").click();
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "7" })
  );
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: t("settings.appSettings"), exact: true })).toHaveCount(0);

  // Model the next launch with the Rust-persisted value explicitly seeded into
  // the harness snapshot (the real disk round trip is covered by koushi-core).
  await page.goto("/appHarness.html?roomHistoryCapacity=7");
  await expect(page.getByRole("main", { name: t("timeline.conversation") })).toBeVisible();
  await expect(page.getByRole("button", { name: "Reply to message" }).first()).toBeVisible();

  const restarted = await openAppPreferences(page);
  await expect(input(restarted.section)).toHaveValue("7");
  await expect(restarted.section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "7" })
  );
});

test("the app-wide value is consistent when switching accounts", async ({ page }) => {
  const accountTabs: AccountTabsSnapshot = {
    selectedTabId: "account:@harness-user:example.invalid",
    tabs: [
      {
        id: "account:@harness-user:example.invalid",
        accountKey: "@harness-user:example.invalid",
        homeserver: "https://harness.example.invalid",
        displayName: "Harness",
        avatarSourceRef: null,
        avatarMxcUri: null,
        status: "ready",
        unreadCount: 0
      },
      {
        id: "account:@bob:example.invalid",
        accountKey: "@bob:example.invalid",
        homeserver: "https://bob.example.invalid",
        displayName: "Bob",
        avatarSourceRef: null,
        avatarMxcUri: null,
        status: "ready",
        unreadCount: 0
      }
    ],
    badgeCount: 0
  };
  await gotoReadyShell(page);
  await page.evaluate(async (tabs) => {
    const harness = (window as unknown as {
      __harness: {
        setCommandResponse(command: string, response: unknown): void;
        pushAccountTabs(snapshot: AccountTabsSnapshot): Promise<void>;
        currentSnapshot(): DesktopSnapshot;
        setSnapshot(snapshot: DesktopSnapshot): void;
        pushStateUpdate(): void;
      };
    }).__harness;
    harness.setCommandResponse("list_account_tabs", tabs);
    harness.setCommandResponse("select_account_tab", ({ tabId }: { tabId: string }) => {
      const selected = { ...tabs, selectedTabId: tabId };
      const current = harness.currentSnapshot();
      harness.setSnapshot({
        ...current,
        state: {
          ...current.state,
          domain: {
            ...current.state.domain,
            session: {
              ...current.state.domain.session,
              homeserver: "https://bob.example.invalid",
              user_id: "@bob:example.invalid",
              device_id: "BOBDEVICE"
            }
          }
        }
      });
      harness.pushStateUpdate();
      return selected;
    });
    await harness.pushAccountTabs(tabs);
  }, accountTabs);
  await expect(page.getByRole("button", { name: "Bob: Ready", exact: true })).toBeVisible();

  const first = await openAppPreferences(page);
  await input(first.section).fill("7");
  await first.section.getByTestId("room-history-save").click();
  await expect(first.section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "7" })
  );
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "Bob: Ready", exact: true }).click();
  await expect(page.getByRole("button", { name: "Bob: Ready", exact: true })).toHaveAttribute(
    "aria-current",
    "page"
  );
  const second = await openAppPreferences(page);
  await expect(input(second.section)).toHaveValue("7");
  await expect(second.section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "7" })
  );
  expect((await settingsSnapshot(page)).room_history).toEqual({ inactive_room_capacity: 7 });
});

test("reducing the limit while a room is open keeps its timeline and draft intact", async ({
  page
}) => {
  await gotoReadyShell(page);
  const composer = page.getByRole("textbox", { name: t("composer.messageComposer") });
  await composer.fill("draft kept while changing memory limit");
  await expect(composer).toHaveText("draft kept while changing memory limit");

  const { section } = await openAppPreferences(page);
  await input(section).fill("0");
  await section.getByTestId("room-history-save").click();
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "0" })
  );
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: t("settings.appSettings"), exact: true })).toHaveCount(0);

  await expect(composer).toHaveText("draft kept while changing memory limit");
  await expect(page.getByRole("button", { name: "Reply to message" }).first()).toBeVisible();
  expect(
    await page.evaluate(
      () => window.__harness.currentSnapshot().state.ui.timeline.room_id
    )
  ).toBe("!harness-room:example.invalid");
});

test("localized labels and narrow settings layouts stay usable", async ({ page }) => {
  await page.setViewportSize({ width: 700, height: 480 });
  await gotoReadyShell(page);
  await page
    .getByRole("button", { name: t("settings.appSettings"), exact: true })
    .click();
  const dialog = page.locator("dialog.user-settings-modal");
  await expect(dialog).toBeVisible();
  const languageSelect = page.locator(
    "dialog.user-settings-modal #settings-page-appearance .profile-settings-field select"
  );
  await languageSelect.selectOption("ja-JP");
  await expect.poll(() => page.evaluate(() => document.documentElement.lang)).toBe("ja");

  await page.locator("#settings-tab-preferences").click();
  const section = page.locator("#settings-room-history");
  await expect(section).toBeVisible();
  await expect(section.locator("h3")).toHaveText(t("settings.roomHistory", {}, "ja"));
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "20" }, "ja")
  );
  await section.scrollIntoViewIfNeeded();
  const box = await dialog.boundingBox();
  expect(box!.x).toBeGreaterThanOrEqual(0);
  expect(box!.y).toBeGreaterThanOrEqual(0);
  expect(box!.x + box!.width).toBeLessThanOrEqual(700);
  expect(box!.y + box!.height).toBeLessThanOrEqual(480);
  await expect(section.getByTestId("room-history-save")).toBeVisible();
  await expect(section.getByTestId("room-history-reset")).toBeVisible();
  await input(section).fill("5");
  await section.getByTestId("room-history-save").click();
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "5" }, "ja")
  );
  await section.getByTestId("room-history-reset").click();
  await expect(section.getByTestId("room-history-effective")).toContainText(
    t("settings.roomHistoryEffective", { count: "20" }, "ja")
  );
});
