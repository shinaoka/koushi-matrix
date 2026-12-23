import assert from "node:assert/strict";
import { test } from "node:test";

import { mayPublishBeta, nativeVersion } from "./native-release.mjs";

const manifest = (version) =>
  `[workspace]\nmembers = []\n\n[workspace.package]\nversion = "${version}"\n\n[profile.dev]\n`;

test("the native client is released as a pre-release after the Tauri client", () => {
  assert.equal(nativeVersion(manifest("0.43.0-beta.1"), "0.42.5"), "0.43.0-beta.1");
  assert.throws(() => nativeVersion(manifest("0.43.0"), "0.42.5"), /only pre-releases/);
  assert.throws(() => nativeVersion(manifest("0.42.5-beta.2"), "0.42.5"), /must come after/);
  assert.throws(() => nativeVersion(manifest("0.0.0-beta.1"), "0.42.5"), /must come after/);
  assert.throws(() => nativeVersion("[workspace]\n", "0.42.5"), /not a release version/);
});

test("a Tauri release leaves the beta feed alone once it offers the native client", () => {
  const feed = (version) => JSON.stringify({ version });
  assert.equal(mayPublishBeta("0.42.5", feed("0.42.5-alpha.1")), true);
  assert.equal(mayPublishBeta("0.42.5", feed("0.42.4")), true);
  assert.equal(mayPublishBeta("0.42.6", feed("0.43.0-beta.1")), false);
});
