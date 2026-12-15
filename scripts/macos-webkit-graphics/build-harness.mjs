#!/usr/bin/env node
// Builds a production bundle of apps/desktop/appHarness.html (the full <App />
// over the recording mock IPC transport) for the #2504 WebKit graphics probe.
// Usage: node scripts/macos-webkit-graphics/build-harness.mjs <outDir>
import { resolve, dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const desktop = join(repo, "apps/desktop");
const outDir = resolve(process.argv[2] ?? "/tmp/koushi-2504-harness");
const vite = await import(pathToFileURL(join(desktop, "node_modules/vite/dist/node/index.js")).href);
await vite.build({
  root: desktop,
  configFile: join(desktop, "vite.config.ts"),
  mode: "production",
  logLevel: "warn",
  build: {
    outDir,
    emptyOutDir: true,
    rollupOptions: { input: join(desktop, "appHarness.html") }
  }
});
console.log(`harness bundle: ${outDir}`);
