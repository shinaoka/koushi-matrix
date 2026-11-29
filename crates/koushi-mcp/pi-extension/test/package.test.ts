import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import { PROTOCOL_VERSION } from "../src/wire.ts";

const manifest = JSON.parse(
  readFileSync(new URL("../package.json", import.meta.url), "utf8"),
);

describe("packaging", () => {
  it("declares the IPC protocol it speaks, and the code speaks the same one", () => {
    assert.equal(manifest.koushi.ipcProtocol, PROTOCOL_VERSION);
  });

  it("loads the extension through Pi's package manifest", () => {
    assert.deepEqual(manifest.pi.extensions, ["./src/extension.ts"]);
    assert.ok(manifest.keywords.includes("pi-package"));
  });

  it("stores no profile or secret", () => {
    const text = readFileSync(new URL("../package.json", import.meta.url), "utf8");
    assert.doesNotMatch(text, /secret"\s*:|"profile"\s*:/);
  });
});
