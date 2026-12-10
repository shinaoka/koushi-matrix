/**
 * #2327 item 1: the inline audio/video player must play on the engine family
 * that broke in #2315 (Linux WebKitGTK refuses custom URI schemes such as
 * `koushi-media:` / `asset:` for `<audio>`/`<video>`).
 *
 * The harness serves real VP8/Opus WebM bytes through the mocked
 * `read_downloaded_media_bytes` command, so the real `InlineMediaPlayer` wraps
 * them in a Blob and mounts a `blob:` URL. The test then asserts, in the engine
 * itself (Chromium and headless WebKit projects):
 *   a) the mounted element's `src` is a `blob:` URL, never `koushi-media:`/`asset:`;
 *   b) it reaches HAVE_METADATA and `currentTime` advances after `play()`;
 *   c) the object URL is revoked when the player unmounts.
 *
 * (b) is required on both Chromium and headless WebKit, not skipped. The workflow
 * itself does not install GStreamer packages directly: `.github/workflows/ci.yml`
 * (`browser-headless`, `runs-on: ubuntu-24.04`) runs only
 * `npx playwright install --with-deps chromium webkit` (lines 216-217). On
 * Ubuntu 24.04, Playwright's `--with-deps` (`install-deps` for `webkit` in
 * Playwright 1.60.0) installs `gstreamer1.0-plugins-{base,good,bad}` and
 * `gstreamer1.0-libav`, which lets headless WebKit decode the VP8/Opus fixtures.
 * Decode is never faked, and the probe result is attached to every assertion
 * message as the CI diagnostic.
 */

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { expect, test, type Page } from "@playwright/test";
import { roomTimelineKey } from "../src/domain/coreEvents";

const HARNESS_ROOM_KEY = roomTimelineKey("@harness-user:example.invalid", "!harness-room:example.invalid");
const SOURCE_REF = "download/1234567890123456/6543210987654321";

function fixtureBytes(name: string): number[] {
  return [...readFileSync(fileURLToPath(new URL(`./fixtures/inline-media/${name}`, import.meta.url)))];
}

function attachmentItem(eventId: string, filename: string, mimetype: string): Record<string, unknown> {
  return {
    id: { Event: { event_id: eventId } },
    sender: "@harness-user:example.invalid",
    sender_label: "Harness User",
    body: null,
    timestamp_ms: 1_800_000_500_000,
    in_reply_to_event_id: null,
    thread_root: null,
    thread_summary: null,
    reactions: [],
    can_react: false,
    is_redacted: false,
    is_hidden: false,
    can_redact: false,
    is_edited: false,
    can_edit: false,
    media: {
      kind: "File",
      filename,
      source: { mxc_uri: "mxc://example.invalid/preview", encrypted: false, encryption_version: null },
      mimetype,
      size: 20000,
      width: null,
      height: null,
      thumbnail: null
    },
    actions: {
      can_copy: false,
      can_reply: true,
      can_permalink: false,
      permalink: null,
      can_view_source: false,
      can_forward: false
    }
  };
}

async function seed(page: Page, items: unknown[], generation: number): Promise<void> {
  await page.evaluate(
    async ({ key, nextItems, nextGeneration }) => {
      await window.__harness.pushCoreEvent({
        kind: "Timeline",
        event: { InitialItems: { request_id: null, key, generation: nextGeneration, items: nextItems } }
        // eslint-disable-next-line @typescript-eslint/no-explicit-any
      } as any);
    },
    { key: HARNESS_ROOM_KEY, nextItems: items, nextGeneration: generation }
  );
}

async function markReady(page: Page, eventId: string, mimeType: string): Promise<void> {
  await page.evaluate(
    ({ evId, state }) => {
      const snap = window.__harness.currentSnapshot();
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const ui = (snap.state as any).ui;
      window.__harness.setSnapshot({
        ...snap,
        state: {
          ...snap.state,
          ui: {
            ...ui,
            timeline: { ...ui.timeline, media_downloads: { ...ui.timeline.media_downloads, [evId]: state } }
          }
        }
      });
      window.__harness.pushStateUpdate();
    },
    { evId: eventId, state: { kind: "ready", source_ref: SOURCE_REF, width: null, height: null, mime_type: mimeType } }
  );
}

const CASES = [
  { tag: "video", filename: "clip.webm", mimetype: "video/webm", fixture: "clip.webm" },
  { tag: "audio", filename: "voice.ogg", mimetype: "audio/ogg", fixture: "voice.ogg" }
] as const;

for (const c of CASES) {
  test(`inline ${c.tag} plays from a blob: URL and revokes it on unmount (#2327)`, async ({ page }) => {
    const eventId = `$inline-${c.tag}-playback:example.invalid`;
    await page.goto("/appHarness.html");
    await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();

    // Record every object URL the page creates and revokes.
    await page.evaluate(() => {
      const w = window as unknown as { __created: string[]; __revoked: string[] };
      w.__created = [];
      w.__revoked = [];
      const create = URL.createObjectURL.bind(URL);
      const revoke = URL.revokeObjectURL.bind(URL);
      URL.createObjectURL = (obj: Blob | MediaSource) => {
        const url = create(obj);
        w.__created.push(url);
        return url;
      };
      URL.revokeObjectURL = (url: string) => {
        w.__revoked.push(url);
        revoke(url);
      };
    });
    await page.evaluate((bytes) => {
      window.__harness.setCommandResponse("read_downloaded_media_bytes", () => bytes);
    }, fixtureBytes(c.fixture));

    await seed(page, [attachmentItem(eventId, c.filename, c.mimetype)], 2);
    const card = page.locator(`[data-event-id="${eventId}"]`).locator(".message-media");
    await expect(card).toBeVisible();
    await markReady(page, eventId, c.mimetype);

    const player = card.locator(c.tag);
    await expect(player).toBeVisible();

    // (a) the source is a blob: URL, never a custom scheme.
    await expect(player).toHaveAttribute("src", /^blob:/);
    const src = await player.evaluate((el) => (el as HTMLMediaElement).currentSrc || el.getAttribute("src"));
    expect(src).toMatch(/^blob:/);
    expect(src).not.toMatch(/^(koushi-media|asset|http\+?s?):/);

    // (b) decode: metadata loads and the clock advances. Probe first so the
    // failure message carries the engine's own account of what went wrong.
    const decode = await player.evaluate(async (el) => {
      const media = el as HTMLMediaElement;
      const loaded = await new Promise<string>((resolve) => {
        if (media.readyState >= 1) {
          resolve("loadedmetadata");
          return;
        }
        media.addEventListener("loadedmetadata", () => resolve("loadedmetadata"), { once: true });
        media.addEventListener("error", () => resolve(`error code=${media.error?.code} ${media.error?.message ?? ""}`), {
          once: true
        });
        setTimeout(() => resolve("timeout"), 8000);
      });
      if (loaded !== "loadedmetadata") {
        // Probe only: the assertion below turns this into a hard failure.
        return { loaded, readyState: media.readyState, t0: 0, t1: 0, duration: media.duration };
      }
      media.muted = true;
      try {
        await media.play();
      } catch (error) {
        return { loaded: `play-rejected ${String(error)}`, readyState: media.readyState, t0: 0, t1: 0, duration: media.duration };
      }
      const t0 = media.currentTime;
      await new Promise<void>((resolve) => {
        const deadline = setTimeout(resolve, 5000);
        const poll = () => {
          if (media.currentTime > t0 + 0.05) {
            clearTimeout(deadline);
            resolve();
          } else {
            setTimeout(poll, 50);
          }
        };
        poll();
      });
      media.pause();
      return { loaded, readyState: media.readyState, t0, t1: media.currentTime, duration: media.duration };
    });
    const probe = JSON.stringify(decode);
    expect(decode.loaded, probe).toBe("loadedmetadata");
    expect(decode.readyState, probe).toBeGreaterThanOrEqual(1);
    expect(decode.t1, probe).toBeGreaterThan(decode.t0);

    // (c) unmount: replacing the timeline unmounts the card and its player.
    const created = await page.evaluate(() => (window as unknown as { __created: string[] }).__created);
    expect(created).toContain(src);
    await seed(page, [attachmentItem("$other-item:example.invalid", "note.pdf", "application/pdf")], 3);
    await expect(page.locator(`[data-event-id="${eventId}"]`)).toHaveCount(0);
    await expect
      .poll(() => page.evaluate(() => (window as unknown as { __revoked: string[] }).__revoked))
      .toContain(src);
  });
}
