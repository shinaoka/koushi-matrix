import { expect, test, type Page } from "@playwright/test";

import { gotoReadyShell } from "./support/basicOperations";
import {
  installResourceLedger,
  resourceSnapshot,
  type ResourceSnapshot
} from "./support/resourceLedger";
import { seedSwitchableRoom } from "./support/roomSwitch";

const RESOURCE_HARNESS = "/resourceHarness.html";
const RECEIPTS_ANCHOR = '[data-event-id="$seed-event:example.invalid"] .message-receipts';
const POPUP = "body > .receipt-tooltip";

/** A tiny synthetic 8-bit mono WAV (no real audio content) for the inline player. */
function syntheticWav(): number[] {
  const sampleRate = 8000;
  const samples = 160;
  const bytes = new Array<number>(44 + samples).fill(128);
  const header = new DataView(new ArrayBuffer(44));
  header.setUint32(0, 0x46464952, true); // RIFF
  header.setUint32(4, 36 + samples, true);
  header.setUint32(8, 0x45564157, true); // WAVE
  header.setUint32(12, 0x20746d66, true); // fmt
  header.setUint32(16, 16, true);
  header.setUint16(20, 1, true); // PCM
  header.setUint16(22, 1, true); // mono
  header.setUint32(24, sampleRate, true);
  header.setUint32(28, sampleRate, true);
  header.setUint16(32, 1, true); // block align
  header.setUint16(34, 8, true); // bits per sample
  header.setUint32(36, 0x61746164, true); // data
  header.setUint32(40, samples, true);
  for (let index = 0; index < 44; index += 1) bytes[index] = header.getUint8(index);
  return bytes;
}

const WAV = syntheticWav();

async function drainMicrotasks(page: Page): Promise<void> {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) => {
        queueMicrotask(() => {
          queueMicrotask(() => {
            queueMicrotask(() => {
              queueMicrotask(() => resolve());
            });
          });
        });
      })
  );
}

async function warmResourceHarness(page: Page): Promise<void> {
  await page.evaluate(() => {
    window.__resourceHarness.mount("empty");
    window.__resourceHarness.unmount();
  });
}

function activeResources(snapshot: ResourceSnapshot) {
  return {
    resizeObservers: snapshot.resizeObservers,
    intersectionObservers: snapshot.intersectionObservers,
    mutationObservers: snapshot.mutationObservers,
    eventListeners: snapshot.eventListeners,
    detachedNodeListeners: snapshot.detachedNodeListeners,
    animationFrames: snapshot.animationFrames,
    objectUrls: snapshot.objectUrls,
    playingMedia: snapshot.playingMedia,
    tauriEventListeners: snapshot.tauriEventListeners,
    domElements: snapshot.domElements
  };
}

test("composer cancels a pending reply-focus frame on draft switch and unmount", async ({
  page
}) => {
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await page.evaluate(() => window.__resourceHarness.mount("composer"));
  await expect(page.locator(".composer-inline-editor")).toBeVisible();

  await page.evaluate(() => {
    (document.activeElement as HTMLElement | null)?.blur();
    window.__resourceLedger.pauseAnimationFrames();
    window.__resourceHarness.composerSetDraft("draft-a", "$reply:example.invalid");
  });
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(1);

  await page.evaluate(() => window.__resourceHarness.composerSetDraft("draft-b", null));
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(0);

  await page.evaluate(() => {
    (document.activeElement as HTMLElement | null)?.blur();
    window.__resourceHarness.composerSetDraft("draft-b", "$reply:example.invalid");
  });
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(1);
  await page.evaluate(() => window.__resourceHarness.unmount());
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(0);

  await page.evaluate(() => {
    window.__resourceLedger.flushAnimationFrames();
    window.__resourceLedger.resumeAnimationFrames();
  });
});

test("composer cancels a formatting focus frame when the draft switches away and back", async ({
  page
}) => {
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await page.evaluate(() => window.__resourceHarness.mount("composer"));
  await expect(page.locator(".composer-inline-editor")).toBeVisible();
  await page.evaluate(() => {
    (document.activeElement as HTMLElement | null)?.blur();
    window.__resourceLedger.pauseAnimationFrames();
    (document.querySelector('button[aria-label="Bold"]') as HTMLButtonElement | null)?.click();
  });
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(1);

  await page.evaluate(() => window.__resourceHarness.composerSetDraft("draft-b", null));
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(0);
  await page.evaluate(() => window.__resourceHarness.composerSetDraft("draft-a", null));
  await expect.poll(async () => (await resourceSnapshot(page)).animationFrames).toBe(0);

  await page.evaluate(() => {
    window.__resourceLedger.flushAnimationFrames();
    window.__resourceLedger.resumeAnimationFrames();
  });
});

test("inline media tracks, pauses and revokes its resource across switches and teardown", async ({
  page
}) => {
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await page.evaluate(() => window.__resourceHarness.mount("inline-media"));
  await expect.poll(() => page.evaluate(() => window.__resourceHarness.inlinePendingRead())).toBe(true);
  await page.evaluate((bytes) => window.__resourceHarness.inlineResolve(bytes), WAV);
  await expect(page.locator("audio")).toBeVisible();

  expect(
    await page.evaluate(() => window.__resourceHarness.objectUrlDiagnostics().objectUrls)
  ).toBe(1);
  await page.evaluate(() => {
    void document.querySelector("audio")?.play();
  });
  expect((await resourceSnapshot(page)).playingMedia).toBe(1);

  await page.evaluate(() => window.__resourceHarness.inlineSetSource("download/2/2"));
  await expect.poll(async () => (await resourceSnapshot(page)).playingMedia).toBe(0);
  await expect
    .poll(async () => page.evaluate(() => window.__resourceHarness.objectUrlDiagnostics().objectUrls))
    .toBe(0);
  expect((await resourceSnapshot(page)).objectUrls).toBe(0);

  await expect.poll(() => page.evaluate(() => window.__resourceHarness.inlinePendingRead())).toBe(true);
  await page.evaluate((bytes) => window.__resourceHarness.inlineResolve(bytes), WAV);
  await expect(page.locator("audio")).toBeVisible();
  expect(
    await page.evaluate(() => window.__resourceHarness.objectUrlDiagnostics().objectUrls)
  ).toBe(1);
  await page.evaluate(() => {
    const audio = document.querySelector("audio");
    if (audio) (window as any).__retainedAudio = audio;
    void audio?.play();
  });
  expect((await resourceSnapshot(page)).playingMedia).toBe(1);
  await expect
    .poll(() =>
      page.evaluate(() => (window as any).__retainedAudio?.readyState ?? 0)
    )
    .toBeGreaterThanOrEqual(1);

  await page.evaluate(() => window.__resourceHarness.unmount());
  await expect.poll(async () => (await resourceSnapshot(page)).playingMedia).toBe(0);
  await expect
    .poll(() =>
      page.evaluate(() => {
        const audio = (window as any).__retainedAudio as HTMLAudioElement | undefined;
        return {
          hasSrc: audio?.hasAttribute("src") ?? true,
          readyState: audio?.readyState ?? -1,
          networkState: audio?.networkState ?? -1
        };
      })
    )
    .toEqual({ hasSrc: false, readyState: 0, networkState: 0 });
  await expect
    .poll(async () => page.evaluate(() => window.__resourceHarness.objectUrlDiagnostics().objectUrls))
    .toBe(0);
  const after = await resourceSnapshot(page);
  expect(after.objectUrls).toBe(0);
  expect(after.objectUrlDoubleRevokes).toBe(0);
});

test("an inline media read completing after unmount creates no URL or media state", async ({
  page
}) => {
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await page.evaluate(() => window.__resourceHarness.mount("inline-media"));
  const before = await resourceSnapshot(page);
  await page.evaluate(() => window.__resourceHarness.unmount());
  await page.evaluate((bytes) => window.__resourceHarness.inlineResolve(bytes), WAV);
  await drainMicrotasks(page);
  const after = await resourceSnapshot(page);
  expect(after.objectUrlCreates).toBe(before.objectUrlCreates);
  expect(after.objectUrls).toBe(0);
  expect(after.playingMedia).toBe(0);
});

test("media viewer stops the outgoing video on switch and teardown", async ({ page }) => {
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await warmResourceHarness(page);
  const baseline = await resourceSnapshot(page);
  await page.evaluate(() => window.__resourceHarness.mount("media-viewer"));
  await expect(page.locator(".media-viewer-video")).toBeVisible();
  await page.evaluate(() => {
    void document.querySelector<HTMLVideoElement>(".media-viewer-video")?.play();
  });
  expect((await resourceSnapshot(page)).playingMedia).toBe(1);

  await page.evaluate(() => window.__resourceHarness.viewerSetIndex(1));
  await expect.poll(async () => (await resourceSnapshot(page)).playingMedia).toBe(0);
  await page.evaluate(() => {
    void document.querySelector<HTMLVideoElement>(".media-viewer-video")?.play();
  });
  expect((await resourceSnapshot(page)).playingMedia).toBe(1);

  await page.evaluate(() => window.__resourceHarness.unmount());
  await expect.poll(async () => (await resourceSnapshot(page)).playingMedia).toBe(0);
  const after = await resourceSnapshot(page);
  expect(activeResources(after)).toEqual(activeResources(baseline));
});

test("observers and a deferred PDF read release after unmount", async ({ page }) => {
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await warmResourceHarness(page);
  const baseline = await resourceSnapshot(page);

  await page.evaluate(() => window.__resourceHarness.mount("observers"));
  await expect(page.locator("img")).toBeVisible();
  await expect
    .poll(async () => {
      const snap = await resourceSnapshot(page);
      return snap.resizeObservers >= 1 && snap.intersectionObservers >= 1;
    })
    .toBe(true);
  await page.evaluate(() => window.__resourceHarness.unmount());
  await expect.poll(async () => activeResources(await resourceSnapshot(page))).toEqual(
    activeResources(baseline)
  );

  await page.evaluate(() => window.__resourceHarness.mount("pdf-viewer"));
  await expect(page.locator("dialog.media-pdf-viewer-dialog")).toBeVisible();
  await expect.poll(async () => (await resourceSnapshot(page)).resizeObservers).toBeGreaterThan(0);
  await page.evaluate(() => window.__resourceHarness.unmount());
  await expect.poll(async () => activeResources(await resourceSnapshot(page))).toEqual(
    activeResources(baseline)
  );
  await page.evaluate(() => window.__resourceHarness.pdfReject());
  await drainMicrotasks(page);
  expect(activeResources(await resourceSnapshot(page))).toEqual(activeResources(baseline));
});

test("receipt avatar resources revoke once when an in-flight read completes after teardown", async ({
  page
}) => {
  await installResourceLedger(page);
  await gotoReadyShell(page);
  await page.evaluate(async () => {
    const w = window as any;
    const snapshot = structuredClone(window.__harness.currentSnapshot());
    const room = "!harness-room:example.invalid";
    const avatar = (sourceRef: string) => ({
      mxc_uri: `mxc://example.invalid/${sourceRef}`,
      thumbnail: {
        kind: "ready" as const,
        source_ref: sourceRef,
        width: 1,
        height: 1,
        mime_type: "image/gif"
      }
    });
    snapshot.state.domain.live_signals.rooms[room] = {
      fully_read_event_id: null,
      typing_user_ids: [],
      typing_users: [],
      receipts_by_event: {
        "$seed-event:example.invalid": {
          total_count: 2,
          overflow_count: 0,
          readers: [
            {
              user_id: "@reader-a:example.invalid",
              display_name: "Reader A",
              original_display_label: "Reader A",
              avatar: avatar("receipt-avatar-a"),
              timestamp_ms: 1_800_000_000_000
            },
            {
              user_id: "@reader-b:example.invalid",
              display_name: "Reader B",
              original_display_label: "Reader B",
              avatar: avatar("receipt-avatar-b"),
              timestamp_ms: 1_800_000_000_001
            }
          ]
        }
      }
    };
    window.__harness.setSnapshot(snapshot);
    window.__harness.pushStateUpdate();
    const pending: Array<() => void> = [];
    w.__receiptResourcePending = pending;
    const bytes = [71, 73, 70, 56, 57, 97, 1, 0, 1, 0, 0, 0, 0, 0, 0, 44, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 0, 59];
    window.__harness.setCommandResponse(
      "read_receipt_reader_resource",
      ({ sourceRef }: { sourceRef: string }) => {
        if (sourceRef === "receipt-avatar-a") {
          return Promise.resolve({ bytes, mime_type: "image/gif" });
        }
        return new Promise((resolve) => {
          pending.push(() => resolve({ bytes, mime_type: "image/gif" }));
        });
      }
    );
    await window.__harness.pushCoreEvent({
      kind: "Timeline",
      event: {
        InitialItems: {
          request_id: { connection_id: 1, sequence: 2 },
          key: {
            account_key: "@harness-user:example.invalid",
            kind: { Room: { room_id: room } }
          },
          generation: 2,
          items: [
            {
              id: { Event: { event_id: "$seed-event:example.invalid" } },
              sender: "@harness-user:example.invalid",
              body: "Seed message for reply target",
              timestamp_ms: 1_800_000_000_000,
              in_reply_to_event_id: null,
              thread_root: null,
              thread_summary: null,
              reactions: [],
              can_react: true,
              is_redacted: false,
              is_hidden: false,
              can_redact: false,
              is_edited: false,
              can_edit: false,
              actions: {
                can_copy: true,
                can_forward: true,
                can_reply: true,
                can_permalink: true,
                can_view_source: true,
                can_pin: false,
                permalink: null
              }
            }
          ]
        }
      }
    } as any);
    window.__resourceLedger.resetCounters();
  });
  await expect(page.locator(RECEIPTS_ANCHOR)).toBeVisible();
  await page.locator(RECEIPTS_ANCHOR).hover();
  await expect(page.locator(POPUP)).toBeVisible();
  await expect
    .poll(async () =>
      page.evaluate(() => {
        const w = window as any;
        return {
          pending: w.__receiptResourcePending.length,
          live: window.__resourceLedger.snapshot().objectUrls
        };
      })
    )
    .toEqual({ pending: 1, live: 1 });

  await page.keyboard.press("Escape");
  await expect(page.locator(POPUP)).toHaveCount(0);
  await expect.poll(async () => (await resourceSnapshot(page)).objectUrls).toBe(0);
  await page.evaluate(() => {
    const pending = (window as any).__receiptResourcePending as Array<() => void>;
    pending.shift()?.();
  });
  await expect.poll(async () => (await resourceSnapshot(page)).objectUrlRevokes).toBe(2);
  const after = await resourceSnapshot(page);
  expect(after.objectUrls).toBe(0);
  expect(after.objectUrlDoubleRevokes).toBe(0);
  expect(after.detachedNodeListeners).toBe(0);
});

test("repeated full-shell mount/unmount returns owned resources to baseline", async ({
  page
}) => {
  await installResourceLedger(page);
  await gotoReadyShell(page);
  await page.evaluate(() => window.__harness.unmountApp());
  await expect
    .poll(async () => {
      const snap = await resourceSnapshot(page);
      return {
        tauriEventListeners: snap.tauriEventListeners,
        detachedNodeListeners: snap.detachedNodeListeners,
        animationFrames: snap.animationFrames,
        playingMedia: snap.playingMedia,
        objectUrls: snap.objectUrls
      };
    })
    .toEqual({
      tauriEventListeners: 0,
      detachedNodeListeners: 0,
      animationFrames: 0,
      playingMedia: 0,
      objectUrls: 0
    });
  const baseline = activeResources(await resourceSnapshot(page));

  for (let cycle = 0; cycle < 3; cycle += 1) {
    await page.evaluate(() => window.__harness.mountApp());
    await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
    await page.evaluate(
      () =>
        new Promise<void>((resolve) => {
          requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
        })
    );
    await page.evaluate(() => window.__harness.unmountApp());
    await expect
      .poll(async () => activeResources(await resourceSnapshot(page)))
      .toEqual(baseline);
    expect((await resourceSnapshot(page)).objectUrlDoubleRevokes).toBe(0);
  }
});

test("rapid room and thread transitions release resources when the shell unmounts", async ({
  page
}) => {
  await installResourceLedger(page);
  await gotoReadyShell(page);
  await page.evaluate(() => window.__harness.unmountApp());
  await expect
    .poll(async () => {
      const snap = await resourceSnapshot(page);
      return {
        tauriEventListeners: snap.tauriEventListeners,
        detachedNodeListeners: snap.detachedNodeListeners,
        animationFrames: snap.animationFrames,
        playingMedia: snap.playingMedia,
        objectUrls: snap.objectUrls
      };
    })
    .toEqual({
      tauriEventListeners: 0,
      detachedNodeListeners: 0,
      animationFrames: 0,
      playingMedia: 0,
      objectUrls: 0
    });
  const baseline = activeResources(await resourceSnapshot(page));

  await page.evaluate(() => window.__harness.mountApp());
  await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
  await seedSwitchableRoom(page, "!resource-switch-room:example.invalid", "Resource Switch Room");

  await page.evaluate(async () => {
    const originalRoom = "!harness-room:example.invalid";
    const otherRoom = "!resource-switch-room:example.invalid";
    const rootEvent = "$seed-event:example.invalid";
    for (let cycle = 0; cycle < 8; cycle += 1) {
      const snapshot = structuredClone(window.__harness.currentSnapshot());
      const roomId = cycle % 2 === 0 ? otherRoom : originalRoom;
      snapshot.state.ui.navigation.active_room_id = roomId;
      snapshot.state.ui.timeline.room_id = roomId;
      snapshot.state.ui.thread =
        cycle % 3 === 0
          ? {
              kind: "open",
              room_id: roomId,
              root_event_id: rootEvent,
              intent: "existingThread",
              is_subscribed: true,
              staged_uploads: [],
              composer: { ...snapshot.state.ui.timeline.composer }
            }
          : { kind: "closed" };
      window.__harness.setSnapshot(snapshot);
      window.__harness.pushStateUpdate();
      if (cycle % 3 === 1) {
        // A second update in the same task: rapid switching before React settles.
        const rapid = structuredClone(window.__harness.currentSnapshot());
        rapid.state.ui.navigation.active_room_id =
          roomId === otherRoom ? originalRoom : otherRoom;
        rapid.state.ui.timeline.room_id = rapid.state.ui.navigation.active_room_id;
        rapid.state.ui.thread = { kind: "closed" };
        window.__harness.setSnapshot(rapid);
        window.__harness.pushStateUpdate();
      }
      await new Promise<void>((resolve) => setTimeout(resolve, 0));
    }
  });
  await page.evaluate(() => window.__harness.unmountApp());
  await expect
    .poll(async () => activeResources(await resourceSnapshot(page)))
    .toEqual(baseline);
  expect((await resourceSnapshot(page)).objectUrlDoubleRevokes).toBe(0);
});

test("unmounting during a window resize drag releases the window listeners", async ({
  page
}) => {
  await installResourceLedger(page);
  await gotoReadyShell(page);
  await page.evaluate(() => window.__harness.unmountApp());
  await expect
    .poll(async () => {
      const snap = await resourceSnapshot(page);
      return {
        tauriEventListeners: snap.tauriEventListeners,
        detachedNodeListeners: snap.detachedNodeListeners,
        animationFrames: snap.animationFrames,
        playingMedia: snap.playingMedia,
        objectUrls: snap.objectUrls
      };
    })
    .toEqual({
      tauriEventListeners: 0,
      detachedNodeListeners: 0,
      animationFrames: 0,
      playingMedia: 0,
      objectUrls: 0
    });
  const baseline = activeResources(await resourceSnapshot(page));

  await page.evaluate(() => window.__harness.mountApp());
  await expect(page.getByRole("main", { name: "Conversation timeline" })).toBeVisible();
  const resizer = page.locator(".app-grid-resizer");
  await expect(resizer).toBeVisible();
  await page.evaluate(() => {
    document.querySelector(".app-grid-resizer")?.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        cancelable: true,
        button: 0,
        buttons: 1,
        clientX: 240,
        clientY: 200,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true
      })
    );
  });
  await expect
    .poll(async () => (await resourceSnapshot(page)).eventListeners)
    .toBeGreaterThan(baseline.eventListeners);

  await page.evaluate(() => window.__harness.unmountApp());
  await expect
    .poll(async () => activeResources(await resourceSnapshot(page)))
    .toEqual(baseline);
});

test("synthetic component mount/unmount cycles keep DOM and JS heap bounded", async ({
  page,
  browserName
}) => {
  test.skip(browserName !== "chromium", "CDP heap trend is Chromium-only");
  await installResourceLedger(page);
  await page.goto(RESOURCE_HARNESS);
  await warmResourceHarness(page);
  const baseline = await resourceSnapshot(page);
  const client = await page.context().newCDPSession(page);
  await client.send("Performance.enable");

  async function cycle(): Promise<void> {
    await page.evaluate(() => window.__resourceHarness.mount("observers"));
    await page.evaluate(() => window.__resourceHarness.unmount());
    await page.evaluate(() => window.__resourceHarness.mount("composer"));
    await page.evaluate(() => window.__resourceHarness.unmount());
    await page.evaluate(() => window.__resourceHarness.mount("inline-media"));
    await expect.poll(() => page.evaluate(() => window.__resourceHarness.inlinePendingRead())).toBe(true);
    await page.evaluate((bytes) => window.__resourceHarness.inlineResolve(bytes), WAV);
    await expect(page.locator("audio")).toBeVisible();
    await page.evaluate(() => window.__resourceHarness.unmount());
    await page.evaluate(() => window.__resourceHarness.mount("media-viewer"));
    await expect(page.locator(".media-viewer-video")).toBeVisible();
    await page.evaluate(() => window.__resourceHarness.unmount());
  }

  async function heapBytes(): Promise<number> {
    await client.send("HeapProfiler.collectGarbage");
    const metrics = await client.send("Performance.getMetrics");
    const metric = metrics.metrics.find((entry) => entry.name === "JSHeapUsedSize");
    return metric?.value ?? 0;
  }

  for (let warm = 0; warm < 2; warm += 1) await cycle();
  const warmHeap = await heapBytes();
  for (let round = 0; round < 6; round += 1) await cycle();
  const finalHeap = await heapBytes();
  const final = await resourceSnapshot(page);

  expect(activeResources(final)).toEqual(activeResources(baseline));
  expect(final.objectUrlDoubleRevokes).toBe(0);
  expect(finalHeap - warmHeap).toBeLessThan(8 * 1024 * 1024);
});
