import { test } from "node:test";
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import {
  defaultRoot,
  launchEnvironment,
  mediaPlan,
  parseArgs,
  runWithChildGuards,
  writePrivateJson
} from "./desktop-manual-sandbox.mjs";

test("serve and launch parse their own flags and reject the rest", () => {
  assert.deepEqual(parseArgs(["serve"]), { command: "serve", root: defaultRoot, media: true, binary: null });
  assert.equal(parseArgs(["serve", "--no-media"]).media, false);
  assert.equal(parseArgs(["launch", "--binary=/opt/koushi"]).binary, "/opt/koushi");
  assert.equal(parseArgs(["serve", "--root=/tmp/sandbox"]).root, "/tmp/sandbox");
  assert.throws(() => parseArgs([]), /Usage/);
  assert.throws(() => parseArgs(["launch"]), /--binary/);
  assert.throws(() => parseArgs(["serve", "--root="]), /--root/);
  assert.throws(() => parseArgs(["launch", "--binary="]), /--binary/);
  assert.throws(() => parseArgs(["launch", "--binary=/opt/koushi", "--no-media"]), /unknown argument/);
  assert.throws(() => parseArgs(["serve", "--server=synapse"]), /unknown argument/);
});

test("the launched app keeps the desktop session but strips Koushi switches and secret-like env vars", () => {
  const env = launchEnvironment(
    {
      DISPLAY: ":0",
      WAYLAND_DISPLAY: "wayland-0",
      XAUTHORITY: "/tmp/xauth",
      KOUSHI_DATA_DIR: "/home/user/.local/share/koushi",
      KOUSHI_RESTORE_SESSION: "1",
      KOUSHI_QA_HISTORY_EXPORT_DIR: "/somewhere",
      VITE_KOUSHI_QA_TITLE: "1",
      GITHUB_TOKEN: "example-value",
      OPENAI_API_KEY: "example-value",
      DB_PASSWORD: "example-value", // secret-scan: allow
      APP_SECRET: "example-value",
      PRIVATE_KEY: "example-value",
      CREDENTIAL_FILE: "/tmp/cred",
      SENTRY_DSN: "https://example.invalid/1",
      CUSTOM_API_KEY: "example-value"
    },
    "/sandbox/profiles/viewer-1",
    "/sandbox/profiles/viewer-1/qa-login.pipe"
  );
  assert.equal(env.DISPLAY, ":0");
  assert.equal(env.WAYLAND_DISPLAY, "wayland-0");
  assert.equal(env.XAUTHORITY, "/tmp/xauth");
  assert.equal(env.KOUSHI_DATA_DIR, "/sandbox/profiles/viewer-1");
  assert.equal(env.KOUSHI_RESTORE_SESSION, "0");
  assert.equal(env.KOUSHI_SKIP_SAVED_SESSIONS, "1");
  assert.equal(env.KOUSHI_SKIP_KEYCHAIN_PERSISTENCE, "1");
  assert.equal(env.KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR, "/sandbox/profiles/viewer-1/qa-credential-store");
  assert.equal(env.KOUSHI_QA_LOGIN_PIPE, "/sandbox/profiles/viewer-1/qa-login.pipe");
  assert.equal(env.KOUSHI_QA_HISTORY_EXPORT_DIR, undefined);
  assert.equal(env.VITE_KOUSHI_QA_TITLE, undefined);
  assert.equal(env.GITHUB_TOKEN, undefined);
  assert.equal(env.OPENAI_API_KEY, undefined);
  assert.equal(env.DB_PASSWORD, undefined);
  assert.equal(env.APP_SECRET, undefined);
  assert.equal(env.PRIVATE_KEY, undefined);
  assert.equal(env.CREDENTIAL_FILE, undefined);
  assert.equal(env.SENTRY_DSN, undefined);
  assert.equal(env.CUSTOM_API_KEY, undefined);
});

test("writePrivateJson enforces mode 0600 even on an existing looser file", () => {
  const dir = mkdtempSync(join(tmpdir(), "koushi-manual-sandbox-test-"));
  try {
    const filePath = join(dir, "state.json");
    writeFileSync(filePath, "{}\n");
    chmodSync(filePath, 0o644);
    writePrivateJson(filePath, { ok: true });
    assert.equal(statSync(filePath).mode & 0o777, 0o600);
    assert.deepEqual(JSON.parse(readFileSync(filePath, "utf8")), { ok: true });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("runWithChildGuards stops the child on setup failure and exits 0 on SIGINT", async () => {
  const dir = mkdtempSync(join(tmpdir(), "koushi-manual-sandbox-guard-"));
  try {
    writeFileSync(join(dir, "state.json"), "{}\n");
    const childFail = new EventEmitter();
    const signalsFail = new EventEmitter();
    let stoppedFail = 0;
    const exitsFail = [];
    await assert.rejects(
      runWithChildGuards({
        root: dir,
        child: childFail,
        signals: signalsFail,
        setup: async () => {
          throw new Error("boom");
        },
        stopChild: async () => {
          stoppedFail += 1;
          childFail.emit("exit", 1);
        },
        exit: (code) => exitsFail.push(code)
      }),
      /boom/
    );
    assert.equal(stoppedFail, 1);
    assert.deepEqual(exitsFail, []);
    assert.equal(existsSync(join(dir, "state.json")), false);

    writeFileSync(join(dir, "state.json"), "{}\n");
    const childSig = new EventEmitter();
    const signalsSig = new EventEmitter();
    let stoppedSig = 0;
    const exitsSig = [];
    let resolveExit;
    const exited = new Promise((resolve) => {
      resolveExit = resolve;
    });
    await runWithChildGuards({
      root: dir,
      child: childSig,
      signals: signalsSig,
      setup: async () => {},
      stopChild: async () => {
        stoppedSig += 1;
        childSig.emit("exit", 0);
      },
      exit: (code) => {
        exitsSig.push(code);
        resolveExit();
      }
    });
    signalsSig.emit("SIGINT");
    await exited;
    assert.equal(stoppedSig, 1);
    assert.deepEqual(exitsSig, [0]);
    assert.equal(existsSync(join(dir, "state.json")), false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("every generated media item is a Matrix message type with a matching MIME family", () => {
  const families = { "m.image": "image/", "m.video": "video/", "m.audio": "audio/" };
  assert.ok(mediaPlan.length > 0);
  for (const item of mediaPlan) {
    assert.ok(item.mimetype.startsWith(families[item.msgtype]), item.file);
    assert.ok(item.args.includes("lavfi"), `${item.file} must be generated, not read from disk`);
  }
});
