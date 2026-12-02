/**
 * Headless spec: the mention list never pushes the composer out of the window
 * (#2210).
 *
 * The list used to be an ordinary block inside the composer, so its height was
 * added to a composer that was already as tall as a long draft: the line being
 * typed and the Send row went below the window edge. The composer now owns its
 * height: only the list gives way, and it scrolls its own rows. Real layout is
 * measured; all content is synthetic.
 */

import { expect, test, type Page } from "@playwright/test";

import { t } from "../src/i18n/messages";
import { gotoReadyShell, HARNESS_ROOM_ID } from "./support/basicOperations";

const CANDIDATE_COUNT = 30;

async function seedCandidates(page: Page): Promise<void> {
  await page.evaluate(
    ([roomId, count]) => {
      const candidates = Array.from({ length: count as number }, (_, index) => ({
        user_id: `@mention-${index}:example.invalid`,
        display_label: `Mention Person ${index}`,
        original_display_label: `Mention Person ${index}`,
        avatar: null,
        membership: "joined"
      }));
      const withCandidates = (snapshot: ReturnType<typeof window.__harness.currentSnapshot>) => ({
        ...snapshot,
        state: {
          ...snapshot.state,
          domain: {
            ...snapshot.state.domain,
            mention_candidates: {
              targets: [
                {
                  room_id: roomId,
                  generation: 1,
                  request_id: 2210,
                  query: "",
                  surface: "main",
                  completeness: "complete",
                  candidates,
                  room_mention_allowed: "denied",
                  failure_kind: null
                }
              ]
            }
          }
        }
      });
      const seeded = withCandidates(window.__harness.currentSnapshot());
      window.__harness.setSnapshot(seeded);
      window.__harness.setCommandResponse("query_mention_candidates", () => seeded);
      window.__harness.pushStateUpdate();
    },
    [HARNESS_ROOM_ID, CANDIDATE_COUNT]
  );
}

// The report's window, and the smallest one the app allows (about 708x568),
// where "@" in a short draft was already enough.
const CASES = [
  { lines: 7, width: 1280, height: 800 },
  { lines: 10, width: 1280, height: 800 },
  { lines: 7, width: 708, height: 568 }
];

for (const { lines, width, height } of CASES) {
  test(`"@" on line ${lines} keeps the Send row inside a ${width}x${height} window and the window still`, async ({
    page
  }) => {
    await page.setViewportSize({ width, height });
    await gotoReadyShell(page);
    await seedCandidates(page);

    const editor = page.getByRole("textbox", { name: t("composer.messageComposer") });
    await editor.click();
    for (let line = 1; line < lines; line += 1) {
      await page.keyboard.type(`Synthetic line ${line}`);
      await page.keyboard.press("Shift+Enter");
    }
    await page.keyboard.type("@");
    const list = page.locator(".composer-autocomplete");
    await expect(list).toBeVisible();

    const sendLabel = t("action.send");
    const metrics = await page.evaluate((label) => {
      const composer = document.querySelector<HTMLElement>(".composer")!;
      const send = composer.querySelector<HTMLElement>(`button[aria-label="${label}"]`);
      const editorNode = composer.querySelector<HTMLElement>(".composer-inline-editor")!;
      const listNode = composer.querySelector<HTMLElement>(".composer-autocomplete")!;
      const sendRect = (send ?? composer).getBoundingClientRect();
      return {
        viewport: window.innerHeight,
        sendFound: send !== null,
        sendBottom: sendRect.bottom,
        composerBottom: composer.getBoundingClientRect().bottom,
        editorBottom: editorNode.getBoundingClientRect().bottom,
        editorScrolls: editorNode.scrollHeight > editorNode.clientHeight,
        listClient: listNode.clientHeight,
        listScroll: listNode.scrollHeight,
        docTop: document.scrollingElement?.scrollTop ?? 0,
        shellTop: document.querySelector(".desktop")?.getBoundingClientRect().top ?? 0
      };
    }, sendLabel);
    expect(metrics.sendFound).toBe(true);
    expect(metrics.sendBottom).toBeLessThanOrEqual(metrics.viewport);
    expect(metrics.composerBottom).toBeLessThanOrEqual(metrics.viewport);
    expect(metrics.editorBottom).toBeLessThanOrEqual(metrics.viewport);
    expect(metrics.docTop).toBe(0);
    expect(metrics.shellTop).toBe(0);
    // The list is the part that gave way, and it scrolls its own rows.
    expect(metrics.listScroll).toBeGreaterThan(metrics.listClient);
    console.log(`#2210 lines=${lines} ${JSON.stringify(metrics)}`);
  });
}
