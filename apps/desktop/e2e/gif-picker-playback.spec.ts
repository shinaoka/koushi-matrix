/**
 * Headless DOM-tier GUI QA spec: GIF playback & opt-in GIF picker (#2202).
 *
 * Proves:
 *  1. Animated `image/gif` attachment renders inline with `data-gif-playback="animated"`
 *     and opens in the Media Viewer with animation intact.
 *  2. Emulating `prefers-reduced-motion: reduce` switches both inline and viewer
 *     GIFs to static first-frame playback (`data-gif-playback="reduced-motion"`,
 *     requesting `gif-still` / static first frame).
 *  3. GIF picker is off by default (no GIF trigger button in the composer).
 *  4. Enabling in App Settings → Preferences and saving a synthetic API key
 *     exposes the GIF button (key is redacted from IPC logs and absent from
 *     frontend snapshots), picking a fake-provider GIF previews it in the
 *     composer before sending, and pressing Send posts the provider URL via
 *     `send_text` with zero upload commands.
 *  5. Offline/error state in the picker displays a clear error without blocking
 *     normal typing or sending in the composer.
 */

import { expect, test } from "@playwright/test";
import { t } from "../src/i18n/messages";
import {
  gotoReadyShell,
  HARNESS_ROOM_ID,
  seedTimelineItems
} from "./support/basicOperations";

const GIF_EVENT_ID = "$gif-media-dom-1:example.invalid";

// Minimal 2-frame animated GIF89a data URI for media mock responses.
const TWO_FRAME_GIF_BYTES = Buffer.from(
  "R0lGODlhAgACAIAHAP8AAAD/ACH5BAkKAAEALAAAAAACAAIAAgIElI+pBwA7",
  "base64"
);

test("animated GIF renders inline and in Media Viewer, and reduced-motion shows first frame", async ({
  page
}) => {
  // Intercept koushi-media:// requests in Chromium so the test <img> loads
  // cleanly without a native Tauri protocol handler.
  await page.route("**/download/**", async (route) => {
    await route.fulfill({
      status: 200,
      contentType: "image/gif",
      body: TWO_FRAME_GIF_BYTES
    });
  });

  await gotoReadyShell(page);

  await seedTimelineItems(page, [
    {
      id: { Event: { event_id: GIF_EVENT_ID } },
      sender: "@alice:example.invalid",
      sender_label: "Alice",
      body: "celebration.gif",
      timestamp_ms: 1_760_000_000_000,
      in_reply_to_event_id: null,
      thread_root: null,
      thread_summary: null,
      media: {
        kind: "Image",
        filename: "celebration.gif",
        mimetype: "image/gif",
        size: 1024,
        width: 200,
        height: 150,
        source: { mxc_uri: "mxc://example.invalid/gif1", encrypted: false }
      },
      reactions: [],
      can_edit: false,
      can_redact: true,
      can_react: true,
      is_redacted: false,
      is_hidden: false,
      is_edited: false
    }
  ]);

  await page.evaluate((eventId) => {
    const snap = window.__harness.currentSnapshot();
    const next = structuredClone(snap);
    next.state.ui.timeline.media_downloads[eventId] = {
      kind: "ready",
      source_ref: "download/1234567890123456/6543210987654321",
      mime_type: "image/gif",
      width: 200,
      height: 150
    };
    // Distinct references prove that the row uses the display grant while
    // the viewer independently opens the original.
    next.state.ui.timeline.display_media = {
      ...next.state.ui.timeline.display_media,
      [`${eventId}:0`]: {
        ...next.state.ui.timeline.media_downloads[eventId],
        source_ref: "download/1234567890123456/1111111111111111"
      }
    };
    window.__harness.setSnapshot(next);
    window.__harness.pushStateUpdate();
  }, GIF_EVENT_ID);

  const inlineGif = page.locator(`img[alt="celebration.gif"]`).first();
  await expect(inlineGif).toBeVisible();
  await expect(inlineGif).toHaveAttribute("data-gif-playback", "animated");
  await expect(inlineGif).toHaveAttribute(
    "src",
    /\/download\/gif\/1234567890123456\/1111111111111111$/
  );

  // Reduced motion -> switches immediately to static first frame (`gif-still`).
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(inlineGif).toHaveAttribute("data-gif-playback", "reduced-motion");
  await expect(inlineGif).toHaveAttribute(
    "src",
    /\/download\/gif-still\/1234567890123456\/1111111111111111$/
  );

  // Open Media Viewer while reduced-motion is active -> still first frame.
  await inlineGif.click();
  const viewerGif = page.locator(".media-viewer-image");
  await expect(viewerGif).toBeVisible();
  await expect(viewerGif).toHaveAttribute("data-gif-playback", "reduced-motion");
  await expect(viewerGif).toHaveAttribute(
    "src",
    /\/download\/gif-still\/1234567890123456\/6543210987654321$/
  );

  // Restore motion -> Media Viewer animates again.
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await expect(viewerGif).toHaveAttribute("data-gif-playback", "animated");
  await expect(viewerGif).toHaveAttribute(
    "src",
    /\/download\/gif\/1234567890123456\/6543210987654321$/
  );
});

test("GIF picker is off by default, opt-in inserts provider URL without upload, and offline state never blocks typing", async ({
  page
}) => {
  await gotoReadyShell(page);

  // 1. Picker is OFF by default.
  await expect(page.getByTestId("composer-gif-button")).toHaveCount(0);

  // 2. Open App Settings → Preferences, enable GIF picker, save synthetic key.
  await page.getByRole("button", { name: t("settings.appSettings") }).click();
  await page.getByRole("tab", { name: t("settings.categoryPreferences") }).click();

  const enabledToggle = page.getByTestId("settings-gif-picker-enabled-toggle");
  await expect(enabledToggle).not.toBeChecked();
  await enabledToggle.click();
  await expect(enabledToggle).toBeChecked();

  await page.getByTestId("settings-gif-api-key-input").fill("synthetic-e2e-giphy-key-42");
  await page.getByTestId("settings-gif-api-key-save").click();
  await expect(page.getByTestId("settings-gif-api-key-input")).toHaveValue("");
  await expect(page.getByTestId("settings-gif-api-key-status")).toContainText(
    t("settings.gifPickerApiKeySet")
  );

  // Verify the API key never appears in frontend snapshot or recorded invocations.
  const secretLeakCheck = await page.evaluate(() => {
    const snapJson = JSON.stringify(window.__harness.currentSnapshot());
    const invJson = JSON.stringify(window.__harness.invocations());
    return {
      inSnapshot: snapJson.includes("synthetic-e2e-giphy-key-42"),
      inInvocations: invJson.includes("synthetic-e2e-giphy-key-42")
    };
  });
  expect(secretLeakCheck).toEqual({ inSnapshot: false, inInvocations: false });

  // Close App Settings.
  await page.keyboard.press("Escape");

  // 3. GIF button is now visible; open picker, select fake-provider GIF, verify
  // composer preview plays before send, and Send dispatches provider URL via send_text.
  await page.evaluate(() => window.__harness.clearInvocations());
  await page.getByTestId("composer-gif-button").click();
  await expect(page.getByTestId("gif-picker-dialog")).toBeVisible();
  await expect(page.getByTestId("gif-picker-grid")).toBeVisible();

  await page.locator('[data-gif-id="harness-gif-1"]').click();
  await expect(page.getByTestId("gif-picker-dialog")).toHaveCount(0);
  await expect(page.getByTestId("composer-pending-gif")).toBeVisible();

  // Send message carrying provider URL with zero upload calls.
  await page.getByRole("button", { name: t("action.send"), exact: true }).click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("send_text").length))
    .toBe(1);

  const sentCalls = await page.evaluate(() => ({
    sendText: window.__harness.invocationsOf("send_text"),
    stageUploads: window.__harness.invocationsOf("stage_upload_bytes")
  }));
  expect(sentCalls.stageUploads).toHaveLength(0);
  expect(sentCalls.sendText[0].args.roomId).toBe(HARNESS_ROOM_ID);
  expect(JSON.stringify(sentCalls.sendText[0].args)).toContain(
    "https://media.giphy.com/media/harness1/giphy.gif"
  );

  // 4. Offline error state in picker never blocks typing or sending in composer.
  await page.evaluate(() => window.__harness.clearInvocations());
  await page.getByTestId("composer-gif-button").click();
  await page.getByTestId("gif-picker-search-input").fill("__offline__");
  await expect(page.getByTestId("gif-picker-error")).toBeVisible();
  await expect(page.getByTestId("gif-picker-error")).toContainText(
    t("composer.gifErrorOffline")
  );

  // Dismiss picker and type + send a normal message cleanly.
  await page.keyboard.press("Escape");
  const editor = page.locator(".composer-inline-editor").first();
  await editor.click();
  await page.keyboard.type("Still able to chat offline");
  await page.getByRole("button", { name: t("action.send"), exact: true }).click();
  await expect
    .poll(() => page.evaluate(() => window.__harness.invocationsOf("send_text").length))
    .toBe(1);
});
