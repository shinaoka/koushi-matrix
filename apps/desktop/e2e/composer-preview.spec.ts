/**
 * Headless spec: leaving the composer Preview (#2341).
 *
 * In the real app a click on the previewed text did not return to the draft,
 * although the component test passed: only the full shell in a real engine
 * has the surroundings the click travels through. WebKit runs it too, because
 * the report came from the Linux WebKitGTK build.
 */

import { expect, test } from "@playwright/test";
import { gotoReadyShell } from "./support/basicOperations";

test("a click on the previewed text returns to the same draft", async ({ page }) => {
  await gotoReadyShell(page);
  const editor = page.locator(".composer-inline-editor").first();
  await editor.click();
  await editor.pressSequentially("preview me");

  await page.getByRole("button", { name: "Preview", exact: true }).first().click();
  const preview = page.getByRole("region", { name: "Preview" });
  await expect(preview).toContainText("preview me");
  await expect(editor).toBeHidden();

  await preview.getByText("preview me").click();

  await expect(preview).toHaveCount(0);
  await expect(editor).toBeVisible();
  await expect(editor).toHaveText("preview me");
});

test("the Preview button and Esc return to the same draft", async ({ page }) => {
  await gotoReadyShell(page);
  const editor = page.locator(".composer-inline-editor").first();
  await editor.click();
  await editor.pressSequentially("preview me");
  const toggle = page.getByRole("button", { name: "Preview", exact: true }).first();
  const preview = page.getByRole("region", { name: "Preview" });

  await toggle.click();
  await expect(preview).toContainText("preview me");
  await toggle.click();
  await expect(preview).toHaveCount(0);
  await expect(editor).toBeVisible();

  await toggle.click();
  await expect(preview).toContainText("preview me");
  await page.keyboard.press("Escape");
  await expect(preview).toHaveCount(0);
  await expect(editor).toHaveText("preview me");
});
