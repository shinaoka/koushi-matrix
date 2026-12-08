import { test } from "node:test";
import assert from "node:assert/strict";

import { defaultRoot, launchEnvironment, mediaPlan, parseArgs } from "./desktop-manual-sandbox.mjs";

test("serve and launch parse their own flags and reject the rest", () => {
  assert.deepEqual(parseArgs(["serve"]), { command: "serve", root: defaultRoot, media: true, binary: null });
  assert.equal(parseArgs(["serve", "--no-media"]).media, false);
  assert.equal(parseArgs(["launch", "--binary=/opt/koushi"]).binary, "/opt/koushi");
  assert.equal(parseArgs(["serve", "--root=/tmp/sandbox"]).root, "/tmp/sandbox");
  assert.throws(() => parseArgs([]), /Usage/);
  assert.throws(() => parseArgs(["launch"]), /--binary/);
  assert.throws(() => parseArgs(["launch", "--binary=/opt/koushi", "--no-media"]), /unknown argument/);
  assert.throws(() => parseArgs(["serve", "--server=synapse"]), /unknown argument/);
});

test("the launched app keeps the desktop session but no inherited Koushi switch", () => {
  const env = launchEnvironment(
    {
      DISPLAY: ":0",
      WAYLAND_DISPLAY: "wayland-0",
      KOUSHI_DATA_DIR: "/home/user/.local/share/koushi",
      KOUSHI_RESTORE_SESSION: "1",
      KOUSHI_QA_HISTORY_EXPORT_DIR: "/somewhere",
      VITE_KOUSHI_QA_TITLE: "1"
    },
    "/sandbox/profiles/viewer-1",
    "/sandbox/profiles/viewer-1/qa-login.pipe"
  );
  assert.equal(env.DISPLAY, ":0");
  assert.equal(env.WAYLAND_DISPLAY, "wayland-0");
  assert.equal(env.KOUSHI_DATA_DIR, "/sandbox/profiles/viewer-1");
  assert.equal(env.KOUSHI_RESTORE_SESSION, "0");
  assert.equal(env.KOUSHI_SKIP_SAVED_SESSIONS, "1");
  assert.equal(env.KOUSHI_SKIP_KEYCHAIN_PERSISTENCE, "1");
  assert.equal(env.KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR, "/sandbox/profiles/viewer-1/qa-credential-store");
  assert.equal(env.KOUSHI_QA_LOGIN_PIPE, "/sandbox/profiles/viewer-1/qa-login.pipe");
  assert.equal(env.KOUSHI_QA_HISTORY_EXPORT_DIR, undefined);
  assert.equal(env.VITE_KOUSHI_QA_TITLE, undefined);
});

test("every generated media item is a Matrix message type with a matching MIME family", () => {
  const families = { "m.image": "image/", "m.video": "video/", "m.audio": "audio/" };
  assert.ok(mediaPlan.length > 0);
  for (const item of mediaPlan) {
    assert.ok(item.mimetype.startsWith(families[item.msgtype]), item.file);
    assert.ok(item.args.includes("lavfi"), `${item.file} must be generated, not read from disk`);
  }
});
