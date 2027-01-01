#!/usr/bin/env node
// Checks the native client against the released Tauri client on Linux:
//
//   node scripts/linux-tauri-interop.mjs --tauri-binary=PATH \
//     --native-official=PATH --native-official-driver=PATH
//
// `--native-official` is the build with `--features official`;
// `--native-official-driver` is the same build with `--features
// official-driver`, which adds GPUI Kit's test driver for opening a real
// Tauri profile and sending a message. Both run under Xvfb (DISPLAY must be
// set), with a fresh session bus and Secret Service per test.
//
// Synthetic accounts and a disposable local Tuwunel server only. Output is
// tokens; it never prints credentials, Matrix identifiers, room names, or
// message bodies.

import { spawn, spawnSync } from "node:child_process";
import {
  accessSync,
  chmodSync,
  constants as fsConstants,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { randomBytes } from "node:crypto";

import {
  createRoom,
  freePort,
  inviteUser,
  joinRoom,
  registerUser,
  startHomeserver,
  stopProcess,
  tuwunelConfig,
  waitForHomeserver,
} from "../../../scripts/lib/local-homeserver-qa.mjs";

const SESSION_BUS_NAME = "chat.koushi.desktop.SingleInstance";
const ROOM_NAME = "Encrypted Room";
const KEYRING_PASSWORD = "koushi-linux-interop-keyring";
const BOOTSTRAP_PASSPHRASE = "koushi-linux-interop-passphrase";

const args = new Map(
  process.argv
    .slice(2)
    .filter((arg) => arg.startsWith("--") && arg.includes("="))
    .map((arg) => {
      const at = arg.indexOf("=");
      return [arg.slice(2, at), arg.slice(at + 1)];
    })
);
const tauriBinary = resolve(requiredOption("tauri-binary"));
const nativeOfficial = resolve(requiredOption("native-official"));
const nativeOfficialDriver = resolve(requiredOption("native-official-driver"));

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const activeGroups = new Set();
const activePids = new Set();
const activeDirs = new Set();

function trackGroup(child) {
  activeGroups.add(child);
  return child;
}

function trackPid(pid) {
  activePids.add(pid);
  return pid;
}

function cleanupOnSignal() {
  for (const child of activeGroups) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      // already gone
    }
    try {
      child.kill("SIGKILL");
    } catch {
      // already gone
    }
  }
  for (const pid of activePids) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // already gone
    }
  }
  for (const dir of activeDirs) {
    removeRoot(dir);
  }
}

// The xdg document portal mounts a FUSE filesystem at $XDG_RUNTIME_DIR/doc,
// which cannot be removed with the rest of the test folder.
function unmountDocumentPortal(runtimeDir) {
  const portal = join(runtimeDir, "doc");
  for (const [command, args] of [
    ["fusermount3", ["-u", portal]],
    ["fusermount", ["-u", portal]],
    ["umount", ["-l", portal]],
  ]) {
    if (spawnSync(command, args, { stdio: "ignore", timeout: 10000 }).status === 0) return;
  }
}

function removeRoot(root) {
  unmountDocumentPortal(join(root, "runtime"));
  try {
    rmSync(root, { recursive: true, force: true });
  } catch (error) {
    // best effort: clean-up must never decide the test result
    console.warn(`linux-tauri-interop: could not remove ${root}: ${error.message}`);
  }
}

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(signal, () => {
    cleanupOnSignal();
    process.exit(1);
  });
}

function requiredOption(name) {
  const value = args.get(name);
  if (!value) {
    throw new Error(`missing --${name}=PATH`);
  }
  return value;
}

function checkExecutable(label, path) {
  if (!existsSync(path)) {
    throw new Error(`${label} not found: ${path}`);
  }
  try {
    accessSync(path, fsConstants.X_OK);
  } catch {
    throw new Error(`${label} is not executable: ${path}`);
  }
}

function checkTools() {
  if (process.platform !== "linux") {
    throw new Error("the Tauri client interop checks run on Linux only");
  }
  if (!process.env.DISPLAY) {
    throw new Error("DISPLAY is required; run under xvfb-run");
  }
  for (const tool of [
    "dbus-daemon",
    "dbus-send",
    "gnome-keyring-daemon",
    "WebKitWebDriver",
    "tuwunel",
  ]) {
    if (spawnSync("which", [tool], { stdio: "ignore" }).status !== 0) {
      throw new Error(`missing required tool: ${tool}`);
    }
  }
  checkExecutable("Tauri client", tauriBinary);
  checkExecutable("official native client", nativeOfficial);
  checkExecutable("official driver client", nativeOfficialDriver);
}

function appDirectories(root) {
  const dirs = {};
  for (const name of ["home", "config", "data", "cache", "state", "runtime", "tmp"]) {
    dirs[name] = join(root, name);
    mkdirSync(dirs[name], { recursive: true });
  }
  chmodSync(dirs.runtime, 0o700);
  return dirs;
}

function baseEnvironment(dirs) {
  const env = {};
  for (const key of [
    "PATH",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "XAUTHORITY",
    "DISPLAY",
  ]) {
    if (process.env[key] !== undefined) {
      env[key] = process.env[key];
    }
  }
  const lavapipe = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json";
  if (existsSync(lavapipe)) {
    env.VK_ICD_FILENAMES = lavapipe;
  }
  return {
    ...env,
    HOME: dirs.home,
    XDG_CONFIG_HOME: dirs.config,
    XDG_DATA_HOME: dirs.data,
    XDG_CACHE_HOME: dirs.cache,
    XDG_STATE_HOME: dirs.state,
    XDG_RUNTIME_DIR: dirs.runtime,
    TMPDIR: dirs.tmp,
    GDK_BACKEND: "x11",
    WEBKIT_DISABLE_COMPOSITING_MODE: "1",
  };
}

async function startDbus(env) {
  const output = spawnSync(
    "dbus-daemon",
    ["--session", "--fork", "--print-address=1", "--print-pid=1"],
    { encoding: "utf8", env, stdio: ["ignore", "pipe", "pipe"] }
  );
  if (output.status !== 0) {
    throw new Error("dbus-daemon could not start a session bus");
  }
  const [address, pidLine] = output.stdout
    .trim()
    .split(/\s*\n\s*/)
    .filter(Boolean);
  const pid = Number(pidLine);
  if (!address || !Number.isInteger(pid) || pid <= 0) {
    throw new Error("dbus-daemon did not report its address and pid");
  }
  return { address, pid };
}

async function startKeyring(env) {
  const child = trackGroup(
    spawn(
      "gnome-keyring-daemon",
      ["--foreground", "--unlock", "--components=secrets"],
      { env, stdio: ["pipe", "pipe", "ignore"], detached: true }
    )
  );
  try {
    let output = "";
    child.stdout.on("data", (chunk) => {
      output += chunk.toString();
    });
    child.stdin.end(`${KEYRING_PASSWORD}\n`);
    const deadline = Date.now() + 15000;
    while (Date.now() < deadline) {
      if (busHasName(env, "org.freedesktop.secrets")) {
        const parsed = {};
        for (const line of output.split(/\r?\n/)) {
          const match = /^([A-Z0-9_]+)=(.*)$/.exec(line);
          if (match) parsed[match[1]] = match[2];
        }
        return { child, env: parsed };
      }
      if (child.exitCode !== null) {
        throw new Error("gnome-keyring-daemon exited before the Secret Service was ready");
      }
      await sleep(100);
    }
    throw new Error("Secret Service did not become ready");
  } catch (error) {
    await killProcessGroup(child);
    throw error;
  }
}

function busHasName(env, name) {
  const output = spawnSync(
    "dbus-send",
    [
      "--session",
      "--dest=org.freedesktop.DBus",
      "--type=method_call",
      "--print-reply",
      "/org/freedesktop/DBus",
      "org.freedesktop.DBus.NameHasOwner",
      `string:${name}`,
    ],
    { env, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }
  );
  return output.status === 0 && output.stdout.includes("boolean true");
}

async function waitFor(description, predicate, timeoutMs = 60000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const value = await predicate();
      if (value) return value;
    } catch {
      // Retry until the deadline.
    }
    await sleep(100);
  }
  throw new Error(`timed out waiting for ${description}`);
}

async function killProcessGroup(child, signal = "SIGTERM") {
  if (!child) return;
  const groupAlive = () => {
    try {
      process.kill(-child.pid, 0);
      return true;
    } catch {
      return false;
    }
  };
  if (groupAlive()) {
    try {
      process.kill(-child.pid, signal);
    } catch {
      // already gone
    }
  } else if (child.exitCode === null && child.signalCode === null) {
    try {
      child.kill(signal);
    } catch {
      // already gone
    }
  }
  const deadline = Date.now() + 5000;
  while (
    Date.now() < deadline &&
    (groupAlive() || child.exitCode === null || child.signalCode === null)
  ) {
    await sleep(50);
  }
  if (groupAlive()) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch {
      // already gone
    }
  }
  if (child.exitCode === null && child.signalCode === null) {
    try {
      child.kill("SIGKILL");
    } catch {
      // already gone
    }
  }
  activeGroups.delete(child);
}

async function withSession(prefix, fn) {
  const root = mkdtempSync(join(tmpdir(), `koushi-linux-interop-${prefix}-`));
  activeDirs.add(root);
  const dirs = appDirectories(root);
  const env = baseEnvironment(dirs);
  let bus = null;
  let keyring = null;
  try {
    bus = await startDbus(env);
    trackPid(bus.pid);
    const sessionEnv = { ...env, DBUS_SESSION_BUS_ADDRESS: bus.address };
    keyring = await startKeyring(sessionEnv);
    const fullEnv = { ...sessionEnv, ...keyring.env };
    return await fn({ root, dirs, env: fullEnv });
  } finally {
    if (keyring) await killProcessGroup(keyring.child);
    if (bus) {
      try {
        process.kill(bus.pid, "SIGTERM");
      } catch {
        // already gone
      }
      activePids.delete(bus.pid);
    }
    activeDirs.delete(root);
    removeRoot(root);
  }
}

function waitForExit(child, timeoutMs) {
  if (child.exitCode !== null || child.signalCode !== null) {
    return Promise.resolve(child.exitCode);
  }
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), timeoutMs);
    child.once("exit", (code) => {
      clearTimeout(timer);
      resolve(code);
    });
  });
}

async function testTauriFirst(env) {
  const tauriChild = trackGroup(
    spawn(tauriBinary, [], {
      env,
      stdio: "ignore",
      detached: true,
    })
  );
  try {
    await waitFor(
      "the Tauri client to hold the single-instance name",
      () => tauriChild.exitCode === null && busHasName(env, SESSION_BUS_NAME)
    );
    const nativeChild = trackGroup(
      spawn(nativeOfficial, [], {
        env,
        stdio: "ignore",
        detached: true,
      })
    );
    try {
      const code = await waitForExit(nativeChild, 20000);
      if (code !== 0) {
        throw new Error(`the native client did not hand over to Tauri (exit ${code})`);
      }
      await sleep(300);
      if (tauriChild.exitCode !== null || tauriChild.signalCode !== null) {
        throw new Error("the Tauri client exited when the native client handed over");
      }
    } finally {
      await killProcessGroup(nativeChild);
    }
  } finally {
    await killProcessGroup(tauriChild);
  }
}

async function testNativeFirst(env) {
  const nativeChild = trackGroup(
    spawn(nativeOfficial, [], {
      env,
      stdio: "ignore",
      detached: true,
    })
  );
  let tauriChild = null;
  try {
    await waitFor(
      "the native client to hold the single-instance name",
      () => nativeChild.exitCode === null && busHasName(env, SESSION_BUS_NAME)
    );
    tauriChild = trackGroup(
      spawn(tauriBinary, [], {
        env,
        stdio: "ignore",
        detached: true,
      })
    );
    const code = await waitForExit(tauriChild, 20000);
    if (code !== 0) {
      throw new Error(`the Tauri client did not hand over to native (exit ${code})`);
    }
    await sleep(300);
    if (nativeChild.exitCode !== null || nativeChild.signalCode !== null) {
      throw new Error("the native client exited when Tauri started second");
    }
  } finally {
    await killProcessGroup(tauriChild);
    await killProcessGroup(nativeChild);
  }
}

async function testWithoutSessionBus(env) {
  const noBus = { ...env };
  delete noBus.DBUS_SESSION_BUS_ADDRESS;
  const child = trackGroup(
    spawn(nativeOfficial, [], {
      env: noBus,
      stdio: ["ignore", "ignore", "pipe"],
      detached: true,
    })
  );
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk.toString();
  });
  try {
    const code = await waitForExit(child, 20000);
    if (code !== 2) {
      throw new Error(`official build without a session bus exited ${code}, expected 2`);
    }
    if (!child.stderr.readableEnded) {
      await new Promise((resolve) => {
        child.stderr.once("end", resolve);
        child.stderr.once("close", resolve);
      });
    }
    if (!stderr.includes("Another Koushi may be running")) {
      throw new Error("official build without a session bus did not refuse to start");
    }
  } finally {
    await killProcessGroup(child);
  }
}

async function sendTauriMessage(wd, message, server, token, userId, roomId) {
  const composerSelector = '.composer-inline-editor[role="textbox"]';
  await waitFor("the Tauri composer", () =>
    wd.exec(
      (selector) => Boolean(document.querySelector(selector)),
      [composerSelector]
    )
  );
  const before = encryptedCount(await roomEvents(server, token, roomId), userId);
  for (let attempt = 0; attempt < 5; attempt += 1) {
    await wd.exec((selector) => {
      const element = document.querySelector(selector);
      element?.focus();
    }, [composerSelector]);
    const current = await wd.exec(
      (selector) => document.querySelector(selector)?.textContent ?? "",
      [composerSelector]
    );
    if (current.length > 0) {
      await wd.actions([
        {
          type: "key",
          id: "keyboard",
          actions: [
            { type: "keyDown", value: "\uE009" },
            { type: "keyDown", value: "a" },
            { type: "keyUp", value: "a" },
            { type: "keyUp", value: "\uE009" },
            { type: "keyDown", value: "\uE003" },
            { type: "keyUp", value: "\uE003" },
          ],
        },
      ]);
    }
    const composer = await wd.find("css selector", composerSelector);
    if (!composer.length) throw new Error("the Tauri composer disappeared");
    for (const character of message) {
      await wd.keys(composer[0], character);
    }
    const typed = await wd.exec(
      (selector) => document.querySelector(selector)?.textContent ?? "",
      [composerSelector]
    );
    if (typed !== message) {
      await sleep(200);
      continue;
    }
    await wd.actions([
      {
        type: "key",
        id: "keyboard",
        actions: [
          { type: "keyDown", value: "\uE007" },
          { type: "keyUp", value: "\uE007" },
        ],
      },
    ]);
    await waitFor(
      "the Tauri client to send its encrypted message",
      async () => encryptedCount(await roomEvents(server, token, roomId), userId) > before,
      30000
    );
    return;
  }
  throw new Error("could not type a message into the Tauri composer");
}

function encryptedCount(events, userId) {
  return events.filter(
    (event) => event.type === "m.room.encrypted" && event.sender === userId
  ).length;
}

async function roomEvents(server, token, roomId) {
  const response = await fetch(
    `${server}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/messages?dir=b&limit=50`,
    {
      headers: { authorization: `Bearer ${token}` },
      signal: AbortSignal.timeout(15000),
    }
  );
  if (!response.ok) {
    throw new Error(`room messages read failed with HTTP ${response.status}`);
  }
  const json = await response.json();
  return json.chunk ?? [];
}

class WebDriver {
  constructor(base) {
    this.base = base;
    this.sessionId = null;
  }

  async request(method, path, body) {
    const response = await fetch(this.base + path, {
      method,
      headers: { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(60000),
    });
    const text = await response.text();
    let json;
    try {
      json = JSON.parse(text);
    } catch {
      json = { raw: text };
    }
    if (!response.ok) {
      throw new Error(`WebDriver ${method} ${path.split("/")[1] ?? ""} failed: HTTP ${response.status}`);
    }
    return json.value;
  }

  async start(capabilities) {
    const value = await this.request("POST", "/session", {
      capabilities: { alwaysMatch: capabilities },
    });
    this.sessionId = value.sessionId;
  }

  async exec(script, scriptArgs = []) {
    const source =
      typeof script === "function"
        ? `return (${script.toString()})(...arguments)`
        : script;
    return this.request("POST", `/session/${this.sessionId}/execute/sync`, {
      script: source,
      args: scriptArgs,
    });
  }

  async find(using, value) {
    const elements = await this.request("POST", `/session/${this.sessionId}/elements`, {
      using,
      value,
    });
    return elements.map(
      (element) => element["element-6066-11e4-a52e-4f735466cecf"] ?? element.ELEMENT
    );
  }

  async click(elementId) {
    await this.request("POST", `/session/${this.sessionId}/element/${elementId}/click`, {});
  }

  async setInput(selector, value) {
    const elements = await this.find("css selector", selector);
    if (!elements.length) throw new Error(`input not found: ${selector}`);
    await this.request("POST", `/session/${this.sessionId}/element/${elements[0]}/clear`, {});
    await this.request("POST", `/session/${this.sessionId}/element/${elements[0]}/value`, {
      text: value,
      value: [...value],
    });
  }

  async keys(elementId, text) {
    await this.request("POST", `/session/${this.sessionId}/element/${elementId}/value`, {
      text,
      value: [...text],
    });
  }

  async actions(actions) {
    await this.request("POST", `/session/${this.sessionId}/actions`, { actions });
  }

  async clickText(text) {
    const clicked = await this.exec((label) => {
      const button = Array.from(document.querySelectorAll("button")).find(
        (candidate) =>
          candidate.textContent.trim() === label ||
          candidate.getAttribute("aria-label") === label
      );
      if (!button) return false;
      button.click();
      return true;
    }, [text]);
    if (!clicked) throw new Error(`button not found: ${text}`);
  }

  async close() {
    if (!this.sessionId) return;
    const sessionId = this.sessionId;
    this.sessionId = null;
    try {
      await this.request("DELETE", `/session/${sessionId}`);
    } catch {
      // The application may already have exited.
    }
  }
}

async function startWebDriver(env) {
  const port = await freePort();
  const child = trackGroup(
    spawn("WebKitWebDriver", [`--port=${port}`, "--host=127.0.0.1"], {
      env: {
        ...env,
        TAURI_AUTOMATION: "true",
        TAURI_WEBVIEW_AUTOMATION: "true",
      },
      stdio: "ignore",
      detached: true,
    })
  );
  const base = `http://127.0.0.1:${port}`;
  try {
    await waitFor(
      "WebKitWebDriver to listen",
      async () => {
        const response = await fetch(`${base}/status`, {
          signal: AbortSignal.timeout(5000),
        });
        return response.ok;
      },
      15000
    );
  } catch (error) {
    await killProcessGroup(child);
    throw error;
  }
  return { child, base };
}

async function openTauriSession(driver) {
  const wd = new WebDriver(driver.base);
  await wd.start({
    browserName: "wry",
    "webkitgtk:browserOptions": { binary: tauriBinary, args: [] },
  });
  return wd;
}

async function signInTauri(wd, server, user) {
  await waitFor("the Tauri sign-in screen", () =>
    wd.exec(() => Boolean(document.querySelector('[data-testid="auth-screen"]')))
  );
  const changeServer = await wd.find("css selector", "button.auth-change-server");
  if (!changeServer.length) throw new Error("Tauri sign-in has no Change server button");
  await wd.click(changeServer[0]);
  await waitFor("the homeserver field", () =>
    wd.exec(() => Boolean(document.querySelector('input[name="homeserver"]')))
  );
  const values = {
    homeserver: server,
    username: user.username,
    password: user.password,
    deviceName: "Tauri interop",
  };
  let ready = false;
  for (let attempt = 0; attempt < 4 && !ready; attempt += 1) {
    for (const [name, value] of Object.entries(values)) {
      await wd.setInput(`input[name="${name}"]`, value);
    }
    await sleep(300);
    ready = await wd.exec(() => {
      const input = (name) => document.querySelector(`input[name="${name}"]`)?.value ?? "";
      return (
        input("homeserver").length > 0 &&
        input("username").length > 0 &&
        input("password").length > 0 &&
        input("deviceName").length > 0 &&
        !document.querySelector("button.auth-submit")?.disabled
      );
    });
  }
  if (!ready) throw new Error("the Tauri sign-in form did not become ready");
  const submit = await wd.find("css selector", "button.auth-submit");
  await wd.click(submit[0]);

  const state = await waitFor(
    "the Tauri account to sign in",
    () =>
      wd.exec(() => {
        if (document.querySelector('input[aria-label="Backup passphrase"]')) return "bootstrap";
        if (
          !document.querySelector('[data-testid="auth-screen"]') &&
          document.querySelector('[data-testid="room-item"]')
        ) {
          return "main";
        }
        return false;
      }),
    60000
  );
  if (state === "bootstrap") {
    await wd.setInput('input[aria-label="Backup passphrase"]', BOOTSTRAP_PASSPHRASE);
    await wd.clickText("Create secure backup");
    await waitFor(
      "the recovery key reveal",
      () =>
        wd.exec(() =>
          Array.from(document.querySelectorAll("button")).some(
            (button) => button.textContent.trim() === "I saved the recovery key"
          )
        ),
      60000
    );
    await wd.clickText("I saved the recovery key");
    await waitFor(
      "the Tauri main window after bootstrap",
      () =>
        wd.exec(
          () =>
            !document.querySelector('[data-testid="auth-screen"]') &&
            Boolean(document.querySelector('[data-testid="room-item"]'))
        ),
      60000
    );
  }
  // The registration session is another device; the client offers to review it.
  const noticeDeadline = Date.now() + 5000;
  while (Date.now() < noticeDeadline) {
    const clicked = await wd.exec(() => {
      const modal = document.querySelector(".unverified-own-sessions-modal");
      if (!modal) return false;
      const later = Array.from(modal.querySelectorAll("button")).find(
        (button) => button.textContent.trim() === "Later"
      );
      if (!later) return false;
      later.click();
      return true;
    });
    if (clicked) break;
    await sleep(200);
  }
  await sleep(200);
}

async function createEncryptedRoom(server, users) {
  const [alice, bob, carol] = users;
  const room = await createRoom(server, alice.accessToken, {
    name: ROOM_NAME,
    preset: "private_chat",
    initial_state: [
      {
        type: "m.room.encryption",
        state_key: "",
        content: { algorithm: "m.megolm.v1.aes-sha2" },
      },
    ],
  });
  await inviteUser(server, alice.accessToken, room.room_id, bob.userId);
  await inviteUser(server, alice.accessToken, room.room_id, carol.userId);
  await joinRoom(server, bob.accessToken, room.room_id);
  await joinRoom(server, carol.accessToken, room.room_id);
  return room.room_id;
}

class GpuiDriver {
  constructor(socketPath) {
    this.socketPath = socketPath;
    this.connection = null;
    this.buffer = "";
    this.waiters = [];
  }

  async connect() {
    await waitFor("the GPUI driver socket", () => existsSync(this.socketPath), 30000);
    this.connection = net.connect(this.socketPath);
    await new Promise((resolve, reject) => {
      this.connection.once("connect", resolve);
      this.connection.once("error", reject);
    });
    this.connection.on("data", (chunk) => {
      this.buffer += chunk.toString();
      for (;;) {
        const at = this.buffer.indexOf("\n");
        if (at < 0) break;
        const line = this.buffer.slice(0, at);
        this.buffer = this.buffer.slice(at + 1);
        const waiter = this.waiters.shift();
        if (!waiter) continue;
        try {
          waiter.resolve(JSON.parse(line));
        } catch (error) {
          waiter.reject(error);
        }
      }
    });
    this.connection.on("close", () => {
      for (const waiter of this.waiters.splice(0)) {
        waiter.reject(new Error("GPUI driver connection closed"));
      }
    });
  }

  send(command) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error(`GPUI driver command timed out: ${command.split(" ")[0]}`)),
        15000
      );
      this.waiters.push({
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      this.connection.write(`${command}\n`);
    });
  }

  close() {
    this.connection?.end();
  }
}

async function testTakeover() {
  await withSession("takeover", async ({ root, dirs, env }) => {
    const serverData = join(root, "tuwunel");
    mkdirSync(serverData, { recursive: true });
    const port = await freePort();
    const serverName = `localhost:${port}`;
    const server = `http://127.0.0.1:${port}`;
    const configPath = join(serverData, "tuwunel.toml");
    const logPath = join(serverData, "tuwunel.log");
    const config = tuwunelConfig({ serverName, port, dataDir: serverData });
    writeFileSync(configPath, config);
    const homeserver = startHomeserver("tuwunel", configPath, logPath, {
      serverName,
      port,
      dataDir: serverData,
    });
    trackPid(homeserver.pid);
    let driver = null;
    let wd = null;
    let native = null;
    let gpui = null;
    let reopenedDriver = null;
    let reopened = null;
    try {
      await waitForHomeserver(server, homeserver, 60000, logPath);
      const users = [];
      for (const name of ["alice", "bob", "carol"]) {
        const password = randomBytes(18).toString("base64url");
        const registration = await registerUser(server, `synthetic_${name}`, password);
        users.push({
          name,
          username: `synthetic_${name}`,
          password,
          userId: registration.user_id,
          accessToken: registration.access_token,
        });
      }
      const roomId = await createEncryptedRoom(server, users);

      driver = await startWebDriver(env);
      wd = await openTauriSession(driver);
      for (const [index, user] of users.entries()) {
        if (index > 0) {
          const add = await wd.find("css selector", 'button[aria-label="Add account"]');
          if (!add.length) throw new Error("Tauri Add account button not found");
          await wd.click(add[0]);
        }
        await signInTauri(wd, server, user);
        await waitFor("the Encrypted Room row", () =>
          wd.exec((roomName) => {
            const rows = Array.from(document.querySelectorAll('[data-testid="room-item"]'));
            const row = rows.find((candidate) =>
              (candidate.textContent ?? "").includes(roomName)
            );
            if (!row) return false;
            row.click();
            return true;
          }, [ROOM_NAME])
        );
        await sendTauriMessage(
          wd,
          `from tauri ${user.name}`,
          server,
          user.accessToken,
          user.userId,
          roomId
        );
      }
      const settingsButton = await wd.find("css selector", "button.app-settings-button");
      if (!settingsButton.length) throw new Error("Tauri App Settings button not found");
      await wd.click(settingsButton[0]);
      await waitFor("the appearance settings tab", () =>
        wd.exec(() => Boolean(document.querySelector("#settings-tab-appearance")))
      );
      const appearance = await wd.find("css selector", "#settings-tab-appearance");
      await wd.click(appearance[0]);
      await waitFor("the Dark theme control", () =>
        wd.exec(() =>
          Array.from(document.querySelectorAll("button")).some(
            (button) => button.textContent.trim() === "Dark"
          )
        )
      );
      await wd.clickText("Dark");
      await waitFor("the dark theme", () =>
        wd.exec(() => document.documentElement.dataset.theme === "dark")
      );
      await wd.close();
      wd = null;
      await killProcessGroup(driver.child);
      driver = null;
      await sleep(1500);

      const dataFolder = join(dirs.data, "koushi-desktop");
      const accounts = readdirSync(join(dataFolder, "accounts", "v2"), {
        withFileTypes: true,
      }).filter((entry) => entry.isDirectory());
      if (accounts.length !== users.length) {
        throw new Error("the Tauri client did not write every account into koushi-desktop");
      }
      if (!existsSync(join(dataFolder, "credentials", "credentials.v1.enc"))) {
        throw new Error("the Tauri client did not write its credential vault");
      }
      const settings = JSON.parse(
        readFileSync(join(dataFolder, "settings", "settings.json"), "utf8")
      );
      if (settings?.appearance?.theme !== "dark") {
        throw new Error("the Tauri client did not persist its settings");
      }

      const socketPath = join(dirs.tmp, "gpui.sock");
      native = trackGroup(
        spawn(nativeOfficialDriver, [], {
          env: {
            ...env,
            GPUI_KIT_DRIVER: `socket:${socketPath}`,
            GPUI_KIT_DRIVER_SIZE: "1200x800",
          },
          stdio: "ignore",
          detached: true,
        })
      );
      gpui = new GpuiDriver(socketPath);
      await gpui.connect();
      await waitFor(
        "the native client to restore every ready account",
        async () => {
          const found = await gpui.send("find role:tab");
          if (!found.ok || found.count !== users.length) return null;
          return found.elements.every((element) => element.label?.includes("Ready"))
            ? found
            : null;
        },
        60000
      );
      for (let index = 0; index < users.length; index += 1) {
        const selectedTab = await gpui.send(`click role:tab nth=${index}`);
        if (!selectedTab.ok) {
          throw new Error("the native client could not select a restored account");
        }
        await gpui.send("wait 200");
        const currentTabs = await gpui.send("find role:tab");
        if (!currentTabs.elements?.[index]?.selected) {
          throw new Error("the native client did not select the restored account");
        }
        await waitFor(
          "the Encrypted Room row in the native client",
          async () => {
            const found = await gpui.send(`find label:"${ROOM_NAME}"`);
            return found.ok && found.count >= 1 ? found : null;
          },
          30000
        );
        const clicked = await gpui.send(`click label:"${ROOM_NAME}"`);
        if (!clicked.ok) throw new Error("the native client could not open the room");
        await waitFor(
          "the native composer",
          async () => {
            const found = await gpui.send("find role:multiline-text-input");
            return found.ok && found.count >= 1 ? found : null;
          },
          30000
        );
      }
      const currentTabs = await gpui.send("find role:tab");
      const selected = currentTabs.elements?.find((element) => element.selected);
      const selectedLabel = selected?.label ?? "";
      const selectedUser = users.find(
        (user) =>
          selectedLabel.includes(`(${user.userId})`) ||
          selectedLabel.startsWith(`${user.userId}:`) ||
          selectedLabel.startsWith(`${user.username}:`)
      );
      if (!selectedUser) {
        throw new Error("the native client did not select a restored synthetic account");
      }
      for (const user of users) {
        const message = `from tauri ${user.name}`;
        await waitFor(
          "a Tauri encrypted message in the native timeline",
          async () => {
            const found = await gpui.send(`find label:"${message}"`);
            return found.ok && found.count >= 1 ? found : null;
          },
          30000
        );
      }
      const fieldClick = await gpui.send("click role:multiline-text-input");
      if (!fieldClick.ok) throw new Error("the native client could not focus its composer");
      const nativeMessage = `from native ${selectedUser.name}`;
      let typed = false;
      for (let attempt = 0; attempt < 3 && !typed; attempt += 1) {
        await gpui.send("key secondary-a");
        await gpui.send("key backspace");
        await gpui.send(`type ${nativeMessage}`);
        await gpui.send("wait 200");
        const field = await gpui.send("find role:multiline-text-input");
        typed = field.elements?.some((element) => element.value === nativeMessage) ?? false;
      }
      if (!typed) throw new Error("could not type into the native composer");
      const before = encryptedCount(
        await roomEvents(server, selectedUser.accessToken, roomId),
        selectedUser.userId
      );
      await gpui.send("key enter");
      await waitFor(
        "the native client to send its encrypted message",
        async () =>
          encryptedCount(
            await roomEvents(server, selectedUser.accessToken, roomId),
            selectedUser.userId
          ) > before,
        30000
      );
      const settingsClick = await gpui.send("click id:title-settings");
      if (!settingsClick.ok) {
        throw new Error("the native client could not open app settings");
      }
      await gpui.send("wait 300");
      await waitFor(
        "the dark theme in the native settings",
        async () => {
          const found = await gpui.send("find role:button label:Dark");
          return found.ok && found.elements?.some((element) => element.selected)
            ? found
            : null;
        },
        15000
      );
      const lightClick = await gpui.send("click role:button label:Light");
      if (!lightClick.ok) {
        throw new Error("the native client could not change the theme");
      }
      await waitFor(
        "the light theme in the native settings",
        async () => {
          const found = await gpui.send("find role:button label:Light");
          return found.ok && found.elements?.some((element) => element.selected)
            ? found
            : null;
        },
        15000
      );
      await gpui.send("wait 300");
      await gpui.send("quit");
      gpui.close();
      gpui = null;
      const nativeExit = await waitForExit(native, 15000);
      if (nativeExit === null) {
        throw new Error("the native client did not quit after its driver quit command");
      }
      native = null;
      await sleep(1500);

      reopenedDriver = await startWebDriver(env);
      reopened = await openTauriSession(reopenedDriver);
      await waitFor("the Tauri client to restore every ready account", () =>
        reopened.exec((expected) => {
          const tabs = Array.from(document.querySelectorAll(".account-tab"));
          const auth = Boolean(document.querySelector('[data-testid="auth-screen"]'));
          return (
            tabs.length === expected &&
            !auth &&
            tabs.every((tab) => tab.dataset.status === "ready")
          );
        }, [users.length])
      );
      await waitFor("the light theme from the native settings", () =>
        reopened.exec(() => document.documentElement.dataset.theme === "light")
      );
      const expectedMessages = [
        ...users.map((user) => `from tauri ${user.name}`),
        nativeMessage,
      ];
      for (let index = 0; index < users.length; index += 1) {
        await reopened.exec((tabIndex) => {
          document.querySelectorAll(".account-tab")[tabIndex]?.click();
        }, [index]);
        await waitFor("the selected Tauri account tab", () =>
          reopened.exec(
            (tabIndex) =>
              document.querySelectorAll(".account-tab")[tabIndex]?.dataset.selected ===
              "true",
            [index]
          )
        );
        await waitFor("the Encrypted Room row in Tauri", () =>
          reopened.exec((roomName) => {
            const rows = Array.from(document.querySelectorAll('[data-testid="room-item"]'));
            return rows.some((candidate) =>
              (candidate.textContent ?? "").includes(roomName)
            );
          }, [ROOM_NAME])
        );
        await reopened.exec((roomName) => {
          const rows = Array.from(document.querySelectorAll('[data-testid="room-item"]'));
          rows
            .find((candidate) => (candidate.textContent ?? "").includes(roomName))
            ?.click();
        }, [ROOM_NAME]);
        await waitFor("the Tauri composer", () =>
          reopened.exec(() =>
            Boolean(document.querySelector('.composer-inline-editor[role="textbox"]'))
          )
        );
        await waitFor("the Tauri timeline messages", () =>
          reopened.exec((messages) => {
            const body = document.body.innerText ?? "";
            return messages.every((message) => body.includes(message));
          }, [expectedMessages])
        );
      }
    } finally {
      if (gpui) gpui.close();
      if (wd) await wd.close();
      if (reopened) await reopened.close();
      await killProcessGroup(native);
      await killProcessGroup(driver?.child);
      await killProcessGroup(reopenedDriver?.child);
      await stopProcess(homeserver);
      activePids.delete(homeserver.pid);
    }
  });
}

async function main() {
  checkTools();
  await withSession("exclusion-tauri-first", async ({ env }) => {
    await testTauriFirst(env);
    console.log("exclusion_tauri_first=ok");
  });
  await withSession("exclusion-native-first", async ({ env }) => {
    await testNativeFirst(env);
    console.log("exclusion_native_first=ok");
  });
  await withSession("exclusion-no-session-bus", async ({ env }) => {
    await testWithoutSessionBus(env);
    console.log("exclusion_no_session_bus=ok");
  });
  await testTakeover();
  console.log("takeover_tauri_write=ok");
  console.log("takeover_native_open_and_send=ok");
  console.log("takeover_tauri_reopen=ok");
}

main().then(
  () => process.exit(0),
  (error) => {
    console.error(`linux-tauri-interop: ${error.message}`);
    process.exit(1);
  }
);
