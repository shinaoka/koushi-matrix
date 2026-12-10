#!/usr/bin/env node
// Manual inspection sandbox: a disposable local Tuwunel seeded with synthetic
// users, a room, text, and generated media, plus a launcher that signs a
// desktop binary in as a fresh synthetic user on a throwaway profile.
//
//   node scripts/desktop-manual-sandbox.mjs serve [--root=DIR] [--no-media]
//   node scripts/desktop-manual-sandbox.mjs launch --binary=PATH [--root=DIR]
//
// `serve` runs until interrupted. Each `launch` registers a new user, so the
// new device never meets the device-verification gate of an existing account.
// Output is tokens, counts, and local paths only; credentials stay in 0600
// files under the ignored root directory.
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { chmodSync, closeSync, existsSync, mkdirSync, openSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import {
  checkInstalledHomeserver,
  createRoom,
  freePort,
  inviteUser,
  joinRoom,
  minimalEnvironment,
  registerUser,
  sendRoomMessage,
  startHomeserver,
  stopProcess,
  tuwunelConfig,
  waitForHomeserver
} from "./lib/local-homeserver-qa.mjs";
import { writeSensitivePayloadToPath } from "./lib/sensitive-fifo.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const defaultRoot = join(repoRoot, "artifacts", "manual-sandbox");
export const roomName = "Sandbox media room";

export const usage = `Usage:
  node scripts/desktop-manual-sandbox.mjs serve [--root=DIR] [--no-media]
  node scripts/desktop-manual-sandbox.mjs launch --binary=PATH [--root=DIR]`;

/** Synthetic media generated with ffmpeg's lavfi sources; no file is checked in. */
export const mediaPlan = [
  {
    file: "test-pattern.png",
    mimetype: "image/png",
    msgtype: "m.image",
    info: { w: 640, h: 360 },
    args: ["-f", "lavfi", "-i", "testsrc2=size=640x360", "-frames:v", "1"]
  },
  {
    file: "test-pattern.webm",
    mimetype: "video/webm",
    msgtype: "m.video",
    info: { w: 640, h: 360, duration: 6000 },
    args: [
      "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30",
      "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
      "-t", "6", "-c:v", "libvpx-vp9", "-b:v", "500k", "-c:a", "libopus", "-shortest"
    ]
  },
  {
    file: "test-pattern.mp4",
    mimetype: "video/mp4",
    msgtype: "m.video",
    info: { w: 640, h: 360, duration: 6000 },
    args: [
      "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30",
      "-f", "lavfi", "-i", "sine=frequency=440",
      "-t", "6", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
      "-movflags", "+faststart"
    ]
  },
  {
    file: "tone.mp3",
    mimetype: "audio/mpeg",
    msgtype: "m.audio",
    info: { duration: 4000 },
    args: ["-f", "lavfi", "-i", "sine=frequency=440", "-t", "4", "-c:a", "libmp3lame"]
  },
  {
    file: "tone.ogg",
    mimetype: "audio/ogg",
    msgtype: "m.audio",
    info: { duration: 4000 },
    args: ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000", "-t", "4", "-c:a", "libopus"]
  }
];

export function parseArgs(argv) {
  const [command, ...rest] = argv;
  if (command !== "serve" && command !== "launch") {
    throw new Error(usage);
  }
  const options = { command, root: defaultRoot, media: true, binary: null };
  for (const arg of rest) {
    if (arg.startsWith("--root=")) {
      const value = arg.slice("--root=".length);
      if (!value) {
        throw new Error(`--root requires a path\n${usage}`);
      }
      options.root = resolve(value);
    } else if (command === "serve" && arg === "--no-media") {
      options.media = false;
    } else if (command === "launch" && arg.startsWith("--binary=")) {
      const value = arg.slice("--binary=".length);
      if (!value) {
        throw new Error(`--binary requires a path\n${usage}`);
      }
      options.binary = resolve(value);
    } else {
      throw new Error(`unknown argument for ${command}\n${usage}`);
    }
  }
  if (command === "launch" && !options.binary) {
    throw new Error(`launch needs --binary=PATH\n${usage}`);
  }
  return options;
}

const secretEnvPattern = /(?:TOKEN|PASSWORD|SECRET|PRIVATE|CREDENTIAL|API[_-]?KEY|DSN|_KEY$)/i;

/**
 * The app inherits the caller's desktop session (display, audio, D-Bus) without
 * inherited KOUSHI_* switches or secret-like environment variables: profile,
 * keychain, and login all come from the sandbox.
 */
export function launchEnvironment(baseEnv, profileDir, loginPipe) {
  const env = {};
  for (const [key, value] of Object.entries(baseEnv)) {
    if (!key.startsWith("KOUSHI_") && !key.startsWith("VITE_KOUSHI_") && !secretEnvPattern.test(key)) {
      env[key] = value;
    }
  }
  return {
    ...env,
    KOUSHI_DATA_DIR: profileDir,
    KOUSHI_RESTORE_SESSION: "0",
    KOUSHI_SKIP_SAVED_SESSIONS: "1",
    KOUSHI_SKIP_KEYCHAIN_PERSISTENCE: "1",
    KOUSHI_QA_FILE_CREDENTIAL_STORE_DIR: join(profileDir, "qa-credential-store"),
    KOUSHI_QA_LOGIN_PIPE: loginPipe
  };
}

export function writePrivateJson(path, value) {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
  chmodSync(path, 0o600);
}

function randomSecret() {
  return randomBytes(12).toString("base64url");
}

function generateMedia(mediaDir) {
  if (spawnSync("ffmpeg", ["-version"], { env: minimalEnvironment(), stdio: "ignore" }).status !== 0) {
    console.log("manual_sandbox_media=skipped reason=ffmpeg_missing");
    return [];
  }
  mkdirSync(mediaDir, { recursive: true });
  const generated = [];
  for (const item of mediaPlan) {
    const path = join(mediaDir, item.file);
    const result = spawnSync("ffmpeg", ["-hide_banner", "-loglevel", "error", "-y", ...item.args, path], {
      env: minimalEnvironment(),
      stdio: "ignore"
    });
    if (result.status === 0 && existsSync(path)) {
      generated.push({ ...item, path });
    } else {
      console.log(`manual_sandbox_media_item=skipped file=${item.file}`);
    }
  }
  return generated;
}

async function uploadAndSend(homeserver, accessToken, roomId, item, transactionId) {
  const bytes = readFileSync(item.path);
  const upload = await fetch(
    `${homeserver}/_matrix/media/v3/upload?filename=${encodeURIComponent(item.file)}`,
    {
      method: "POST",
      headers: { authorization: `Bearer ${accessToken}`, "content-type": item.mimetype },
      body: bytes
    }
  );
  if (!upload.ok) {
    throw new Error(`media upload failed with HTTP ${upload.status}`);
  }
  const { content_uri: url } = await upload.json();
  const send = await fetch(
    `${homeserver}/_matrix/client/v3/rooms/${encodeURIComponent(roomId)}/send/m.room.message/${transactionId}`,
    {
      method: "PUT",
      headers: { authorization: `Bearer ${accessToken}`, "content-type": "application/json" },
      body: JSON.stringify({
        msgtype: item.msgtype,
        body: item.file,
        url,
        info: { mimetype: item.mimetype, size: statSync(item.path).size, ...item.info }
      })
    }
  );
  if (!send.ok) {
    throw new Error(`media send failed with HTTP ${send.status}`);
  }
}

export async function runWithChildGuards({
  root,
  child,
  setup,
  stopChild = stopProcess,
  exit = process.exit,
  signals = process
}) {
  const statePath = join(root, "state.json");
  let stopping = false;
  const onChildExit = () => {
    if (stopping) {
      return;
    }
    console.log("manual_sandbox_server=exited");
    rmSync(statePath, { force: true });
    exit(1);
  };
  const stop = async (code) => {
    if (stopping) {
      return;
    }
    stopping = true;
    child.off("exit", onChildExit);
    rmSync(statePath, { force: true });
    await stopChild(child);
    exit(code);
  };
  const onSigint = () => void stop(0);
  const onSigterm = () => void stop(0);
  signals.once("SIGINT", onSigint);
  signals.once("SIGTERM", onSigterm);
  child.once("exit", onChildExit);
  try {
    await setup();
  } catch (error) {
    stopping = true;
    signals.off("SIGINT", onSigint);
    signals.off("SIGTERM", onSigterm);
    child.off("exit", onChildExit);
    rmSync(statePath, { force: true });
    await stopChild(child);
    throw error;
  }
  return { stop };
}

async function serve({ root, media }) {
  checkInstalledHomeserver("tuwunel");
  rmSync(join(root, "state.json"), { force: true });
  rmSync(join(root, "server"), { recursive: true, force: true });
  rmSync(join(root, "profiles"), { recursive: true, force: true });
  rmSync(join(root, "media"), { recursive: true, force: true });
  const serverDir = join(root, "server");
  mkdirSync(serverDir, { recursive: true });

  const port = await freePort();
  const homeserver = `http://127.0.0.1:${port}`;
  const configPath = join(serverDir, "tuwunel.toml");
  const logPath = join(serverDir, "tuwunel.log");
  writeFileSync(configPath, tuwunelConfig({ serverName: "localhost", port, dataDir: join(serverDir, "db") }));
  const child = startHomeserver("tuwunel", configPath, logPath);
  let items = [];
  await runWithChildGuards({
    root,
    child,
    setup: async () => {
      await waitForHomeserver(homeserver, child, 30000, logPath);

      const sender = await registerUser(homeserver, `sender-${randomBytes(3).toString("hex")}`, randomSecret());
      const room = await createRoom(homeserver, sender.access_token, { name: roomName, preset: "private_chat" });
      await sendRoomMessage(homeserver, sender.access_token, room.room_id, "Synthetic sandbox message.", "sandbox-text-1");
      items = media ? generateMedia(join(root, "media")) : [];
      let transaction = 0;
      for (const item of items) {
        transaction += 1;
        await uploadAndSend(homeserver, sender.access_token, room.room_id, item, `sandbox-media-${transaction}`);
      }

      writePrivateJson(join(root, "state.json"), {
        homeserver,
        senderAccessToken: sender.access_token,
        roomIds: [room.room_id]
      });
    }
  });
  console.log(`manual_sandbox_ready homeserver=${homeserver} rooms=1 media=${items.length}`);
  console.log("manual_sandbox_hint=run launch --binary=PATH in another shell; Ctrl-C stops the server");
  setInterval(() => {}, 1 << 30);
}

async function launch({ root, binary }) {
  const statePath = join(root, "state.json");
  if (!existsSync(statePath)) {
    throw new Error(`no running sandbox under ${root}; start one with serve first`);
  }
  if (!existsSync(binary)) {
    throw new Error("binary not found");
  }
  const state = JSON.parse(readFileSync(statePath, "utf8"));
  const versions = await fetch(`${state.homeserver}/_matrix/client/versions`).catch(() => null);
  if (!versions?.ok) {
    throw new Error("sandbox homeserver is not answering; restart serve");
  }

  const username = `viewer-${randomBytes(3).toString("hex")}`;
  const password = randomSecret();
  const viewer = await registerUser(state.homeserver, username, password);
  for (const roomId of state.roomIds) {
    await inviteUser(state.homeserver, state.senderAccessToken, roomId, viewer.user_id);
    await joinRoom(state.homeserver, viewer.access_token, roomId);
  }

  const profileDir = join(root, "profiles", username);
  mkdirSync(profileDir, { recursive: true });
  const credentials = {
    homeserver: state.homeserver,
    username,
    password,
    device_display_name: "Manual sandbox"
  };
  // A release build ignores the login pipe; sign in by hand from this file.
  writePrivateJson(join(profileDir, "login.json"), credentials);
  const loginPipe = join(profileDir, "qa-login.pipe");
  const fifo = spawnSync("mkfifo", ["-m", "600", loginPipe], {
    env: minimalEnvironment(),
    stdio: "ignore"
  });
  if (fifo.status !== 0) {
    throw new Error("failed to create sandbox login FIFO");
  }

  const logFd = openSync(join(profileDir, "app.log"), "a");
  const app = spawn(binary, [], {
    env: launchEnvironment(process.env, profileDir, loginPipe),
    stdio: ["ignore", logFd, logFd],
    detached: true
  });
  closeSync(logFd);
  app.unref();
  try {
    await writeSensitivePayloadToPath(loginPipe, `${JSON.stringify(credentials)}\n`, 30000);
    console.log(`manual_sandbox_launch=ok pid=${app.pid} profile=${profileDir}`);
  } catch {
    // Release builds and an already-running Koushi (single instance) never open the pipe.
    console.log(`manual_sandbox_launch=no_auto_login pid=${app.pid} profile=${profileDir}`);
    console.log("manual_sandbox_hint=quit any other Koushi, or sign in with the profile's login.json");
  }
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  mkdirSync(options.root, { recursive: true });
  if (options.command === "serve") {
    await serve(options);
  } else {
    await launch(options);
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(1);
  });
}
