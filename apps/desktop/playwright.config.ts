/**
 * Playwright config for the headless UI DOM tier (QA Model layer 4).
 *
 * Drives headless Chromium against the Vite-served harness page
 * (harness.html → src/test/harnessMain.tsx → real TimelineView + mock IPC).
 * A short allow-list of engine-sensitive specs also runs in headless WebKit.
 *
 * ABSOLUTELY NO GUI: headless only, no Tauri app, no native window. The Vite
 * dev server is started by Playwright on port 5183 (NOT the canonical 5173,
 * so a developer's running dev server is never clobbered) and is torn down
 * by Playwright when the run ends.
 *
 * The font is pinned (#2231): several specs read glyph metrics (baseline
 * offsets, row heights, which row straddles a clipped edge), so they must not
 * depend on whatever the host's fontconfig resolves `sans-serif` — or any
 * requested family — to. `e2e/fontconfig/fonts.conf` replaces the host config
 * and assigns every family to DejaVu Sans, which the CI runner and the
 * documented Linux setup both ship. Without it the same spec is 1-2px off on a
 * host whose default is Noto Sans and the red run says nothing about the
 * change under test. The path is built from this file's own directory, so a
 * local `npm run test:ui-headless`, a bare `npx playwright test` and the CI
 * run all see the same metrics; no extra shell export is needed at the call
 * site.
 */

import path from "node:path";

import { defineConfig } from "@playwright/test";

const HARNESS_PORT = 5183;

const FONTCONFIG_FILE = path.join(import.meta.dirname, "e2e", "fontconfig", "fonts.conf");

// The Playwright process itself exports the pin so every child it spawns (the
// Vite harness and the browser processes) starts from the same font config.
process.env.FONTCONFIG_FILE = FONTCONFIG_FILE;

const browserEnv: Record<string, string> = {
  ...(process.env as Record<string, string>),
  FONTCONFIG_FILE
};

export default defineConfig({
  testDir: "./e2e",
  fullyParallel: false,
  // One worker, not just one test per file. Playwright still spreads FILES
  // across workers when `fullyParallel` is false, and every flake recorded in
  // docs/agents/qa-lanes.md was traced to those workers contending for the one shared Vite
  // harness server — a stale `get_snapshot` landing in another file's test.
  // Serializing removes that contention by construction and keeps CI and a
  // local run identical; the whole suite still finishes in a few minutes.
  workers: 1,
  retries: 0,
  reporter: [["list"]],
  use: {
    baseURL: `http://127.0.0.1:${HARNESS_PORT}`,
    headless: true,
    launchOptions: {
      // The browser inherits the pinned fontconfig (#2231); `launchOptions.env`
      // replaces the browser's environment, so start from the inherited one.
      env: browserEnv,
      // Some headless environments (e.g. machines without a GPU/driver) stall
      // Chromium's compositor unless software GL is forced. Opt-in only via
      // KOUSHI_PLAYWRIGHT_EXTRA_ARGS (Koushi-prefixed per engineering-rules) so
      // the default run stays byte-identical:
      //   KOUSHI_PLAYWRIGHT_EXTRA_ARGS="--disable-gpu --enable-unsafe-swiftshader" \
      //     npx playwright test
      args: process.env.KOUSHI_PLAYWRIGHT_EXTRA_ARGS
        ? process.env.KOUSHI_PLAYWRIGHT_EXTRA_ARGS.split(" ")
        : undefined
    }
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium" } },
    // WebKit covers the macOS WKWebView and Linux WebKitGTK engine family for
    // specs whose defect is engine-native (search-field decorations, #1145).
    // Opt a spec in by adding it here; everything else stays Chromium-only.
    {
      name: "webkit",
      // The engine-native wheel-scroll specs used to flake here: WebKit stores
      // scrollTop in whole pixels, and a sub-pixel anchor leftover restarted
      // stabilization every frame, overwriting wheel input (#1507).
      // Tracing stays OFF in the required run: `retain-on-failure` measured
      // 2026-10-15 on `main` doubled this spec's runtime (date dividers
      // 18.6s -> 30.5s, threshold crossing 15.0s -> 30.2s, wheel 6.5s -> 16.6s)
      // and broke the timing-sensitive assertions it was meant to diagnose.
      // Collect a trace only from a dispatched diagnostic run, which sets
      // KOUSHI_PLAYWRIGHT_TRACE and is not the required check; CI uploads
      // `test-results/` on failure either way.
      use: {
        browserName: "webkit",
        trace: process.env.KOUSHI_PLAYWRIGHT_TRACE ? "retain-on-failure" : "off"
      },
      testMatch: [
        /editor-history-shortcuts\.spec\.ts$/,
        // #2341: leaving the Preview was reported broken in the WebKitGTK build.
        /composer-preview\.spec\.ts$/,
        /room-list-filter-native-clear\.spec\.ts$/,
        /upload-preview-heic\.spec\.ts$/,
        // #1574: short-image overlay clipping was reported in macOS WebKit.
        /media-attachments\.spec\.ts$/,
        // #2327: inline audio/video must play from a blob: URL on WebKit (the
        // Linux WebKitGTK refusal of custom schemes is what broke #2315).
        /inline-media-playback\.spec\.ts$/,
        // #2063: #2041's acceptance states "Both engines: a headless spec pins the
        // collapsed count, the expand, and the preference". The defect itself is
        // not engine-native; #2063 and qa-lanes' both-engines exception are why
        // this spec is in the opt-in.
        /timeline-notice-grouping\.spec\.ts$/,
        // #2078's acceptance asks for both engines: the Forward destination list
        // is placed from measured viewport rectangles, which is where the two
        // engines' scroll and focus-into-view behavior can differ.
        /forward-destination-list\.spec\.ts$/,
        // #1889: the layout-read budget is a browser layout fact.
        /room-switch-layout-budget\.spec\.ts$/,
        /inline-math-baseline\.spec\.ts$/,
        /activity-shell-scroll\.spec\.ts$/,
        /timeline-scroll-anchor-drift\.spec\.ts$/,
        /timeline-viewport-transaction\.spec\.ts$/,
        /timeline-window-slide-anchor\.spec\.ts$/,
        // Linux WebKitGTK touchpad resampling is WebKit-only by design.
        /timeline-touchpad-resampling\.spec\.ts$/,
        // The resampled swipe's own window commit (white blocks) is WebKit-only too.
        /timeline-touchpad-swipe-window\.spec\.ts$/,
        // #1603: hover chrome is suppressed for content scrolling under a
        // stationary pointer; the report came from macOS WebKit.
        /timeline-hover-intent\.spec\.ts$/,
        /scheduled-messages-layout\.spec\.ts$/,
        /scrollable-list-bounds\.spec\.ts$/,
        // Remote-text direction (#1378) is resolved by the engine's own bidi
        // implementation, and the mention pill's paint (#1328) is read from
        // computed styles, whose `color-mix()` serialization differs per engine.
        /thread-summary-bidi\.spec\.ts$/,
        /mention-pill-rendering\.spec\.ts$/,
        /thread-mention-pill\.spec\.ts$/,
        // #1960: the quoted pill's missing underline was a click-level detail
        // read from computed styles, so both engines must agree.
        /reply-quote-mention-pill\.spec\.ts$/,
        /upload-staging-scroll\.spec\.ts$/,
        // The account-tab spinner shape (#1544) was reported on macOS WebKit.
        /account-tab-spinner\.spec\.ts$/,
        // The scrollbar-less Space rail's scroll-into-view and edge
        // indicators (#1509) depend on the engine's scrollport geometry.
        /workspace-rail-overflow\.spec\.ts$/,
        // The Space description's line clamp and per-line direction (#1661)
        // are engine layout features.
        /space-description-preview\.spec\.ts$/,
        // #1889/#1892 are engine layout costs: WebKit's own layout and resize
        // deliveries decide how many reads and commits the same action costs.
        /renderer-perf-budget\.spec\.ts$/,
        // #2090: whether a paste event reaches a non-editable element at all is
        // the webview's own decision, and the read-only composer report came
        // from WebKitGTK, so the refusal is asserted on both engines.
        /readable-provisional-shell\.spec\.ts$/,
        // #2045 is not an engine-native defect, but #2038's acceptance asked for
        // the macOS layout, and macOS only runs WebKit: the dialog's cap is 44px
        // tighter there (native title bar) and the report came from that window.
        /diagnostics-dialog-geometry\.spec\.ts$/
      ]
    }
  ],
  webServer: {
    command: `npx vite --port ${HARNESS_PORT}`,
    url: `http://127.0.0.1:${HARNESS_PORT}/harness.html`,
    reuseExistingServer: false,
    timeout: 30_000,
    // The harness page renders with the same pinned font config as the browser
    // that measures it (#2231).
    env: browserEnv
  }
});
