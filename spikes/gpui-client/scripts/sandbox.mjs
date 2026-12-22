#!/usr/bin/env node
// Disposable local Tuwunel for the GPUI experiment (#2566), seeded with
// synthetic rooms that cover every timeline row the client draws.
//
//   node scripts/sandbox.mjs serve [--root=DIR]   run until interrupted
//   node scripts/sandbox.mjs viewer NAME          fresh user in every room; writes
//                                                 NAME.json for the client's --login
//   node scripts/sandbox.mjs say ROOM TEXT        post as "Member 1"
//   node scripts/sandbox.mjs typing ROOM          "Member 1" types for 20 s
//   node scripts/sandbox.mjs burst ROOM N         post N messages quickly
//
// Credentials stay in 0600 files under the ignored root. Output is counts only.
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { deflateSync } from "node:zlib";
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  checkInstalledHomeserver, createRoom, freePort, inviteUser, joinRoom, minimalEnvironment,
  registerUser, setDisplayName, startHomeserver, stopProcess, tuwunelConfig, waitForHomeserver
} from "../../../scripts/lib/local-homeserver-qa.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const rootArg = args.find((a) => a.startsWith("--root="));
const root = rootArg ? resolve(rootArg.slice(7)) : resolve(here, "../../../artifacts/gpui-sandbox");
const [command, ...rest] = args.filter((a) => !a.startsWith("--root="));
const statePath = join(root, "state.json");
const secret = () => randomBytes(12).toString("base64url");
let txn = 0;

function writePrivate(path, value) {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });
  chmodSync(path, 0o600);
}

async function api(hs, token, method, path, body, type = "application/json") {
  for (;;) {
    const res = await fetch(`${hs}/_matrix/${path}`, {
      method,
      headers: { authorization: `Bearer ${token}`, "content-type": type },
      body: body === undefined ? undefined : type === "application/json" ? JSON.stringify(body) : body
    });
    if (res.status === 429) {
      await new Promise((r) => setTimeout(r, 500));
      continue;
    }
    if (!res.ok) throw new Error(`${method} ${path.split("/").slice(0, 3).join("/")} failed: HTTP ${res.status}`);
    return res.json();
  }
}

async function send(hs, token, room, content, type = "m.room.message") {
  txn += 1;
  const id = `${process.pid}-${Date.now()}-${txn}`;
  const path = `client/v3/rooms/${encodeURIComponent(room)}/send/${type}/${id}`;
  return (await api(hs, token, "PUT", path, content)).event_id;
}

const text = (body, extra = {}) => ({ msgtype: "m.text", body, ...extra });
const html = (body, formatted_body, extra = {}) =>
  text(body, { format: "org.matrix.custom.html", formatted_body, ...extra });

function image(name, w, h, source) {
  const path = join(root, "media", name);
  mkdirSync(dirname(path), { recursive: true });
  const r = spawnSync("ffmpeg", ["-loglevel", "error", "-y", "-f", "lavfi", "-i", `${source}=size=${w}x${h}`,
    "-frames:v", "1", path], { env: minimalEnvironment(), stdio: "ignore" });
  return r.status === 0 && existsSync(path) ? readFileSync(path) : null;
}

async function sendImage(hs, token, room, name, w, h, source) {
  const bytes = image(name, w, h, source);
  if (!bytes) return;
  const { content_uri: url } = await api(hs, token, "POST", `media/v3/upload?filename=${name}`, bytes, "image/png");
  await send(hs, token, room, { msgtype: "m.image", body: name, url, info: { mimetype: "image/png", size: bytes.length, w, h } });
}

// A flat-colour square with a lighter disc, as PNG bytes; no tools needed.
function avatarPng(size, [r, g, b]) {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (buf) => {
    let c = 0xffffffff;
    for (const byte of buf) c = crcTable[(c ^ byte) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const out = Buffer.alloc(12 + data.length);
    out.writeUInt32BE(data.length, 0);
    out.write(type, 4, "ascii");
    data.copy(out, 8);
    out.writeUInt32BE(crc(out.subarray(4, 8 + data.length)), 8 + data.length);
    return out;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 2, 0, 0, 0], 8);
  const raw = Buffer.alloc((size * 3 + 1) * size);
  const c = size / 2;
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      const inside = (x - c) ** 2 + (y - c) ** 2 < (size * 0.28) ** 2;
      const at = y * (size * 3 + 1) + 1 + x * 3;
      raw.set(inside ? [255 - (255 - r) / 3, 255 - (255 - g) / 3, 255 - (255 - b) / 3] : [r, g, b], at);
    }
  }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", header),
    chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

async function uploadAvatar(hs, token, name, colour) {
  const { content_uri } = await api(hs, token, "POST", `media/v3/upload?filename=${name}.png`, avatarPng(96, colour), "image/png");
  return content_uri;
}

const LONG_JA = "これは折り返しを確認するための長い日本語の文章です。句読点、半角 English words、数字 12345 が混ざっても、行の高さと折り返し位置が正しく計算される必要があります。";

async function seed(hs) {
  const people = [];
  for (let i = 1; i <= 3; i += 1) {
    const user = await registerUser(hs, `member${i}`, secret());
    await setDisplayName(hs, user.access_token, user.user_id, `Member ${i}`);
    people.push(user);
  }
  const [a, b, c] = people.map((p) => p.access_token);
  // Members 1 and 2 have pictures; member 3 keeps initials.
  for (const [person, colour] of [[people[0], [214, 96, 77]], [people[1], [64, 130, 109]]]) {
    const url = await uploadAvatar(hs, person.access_token, person.user_id.slice(1, 8), colour);
    await api(hs, person.access_token, "PUT", `client/v3/profile/${encodeURIComponent(person.user_id)}/avatar_url`, { avatar_url: url });
  }
  const rooms = {};
  const make = async (key, body) => {
    const { room_id } = await createRoom(hs, a, { preset: "private_chat", ...body });
    rooms[key] = room_id;
    for (const p of people.slice(1)) {
      await inviteUser(hs, a, room_id, p.user_id);
      await joinRoom(hs, p.access_token, room_id);
    }
    return room_id;
  };

  const history = await make("history", { name: "Long history", topic: "Pagination and scrolling" });
  let early;
  for (let i = 1; i <= 400; i += 1) {
    const body = i % 7 === 0 ? `#${i} ${LONG_JA}` : i % 11 === 0 ? `#${i}\nline two\nline three` : `History message #${i}`;
    const id = await send(hs, [a, b, c][Math.floor(i / 4) % 3], history, text(body));
    if (i === 20) early = id;
  }
  await send(hs, b, history, text("Replying to message #20, far above.", { "m.relates_to": { "m.in_reply_to": { event_id: early } } }));

  const plain = await make("empty", { name: "とても長い名前のルーム：サイドバーで省略表示されることを確認するための名前" });
  await send(hs, b, plain, text("短いメッセージ"));
  await make("invite", { name: "Pending invitation" });

  const main = await make("main", { name: "General", topic: "Every kind of row" });
  const roomPicture = await uploadAvatar(hs, a, "general", [66, 99, 184]);
  await api(hs, a, "PUT", `client/v3/rooms/${encodeURIComponent(main)}/state/m.room.avatar`, { url: roomPicture });
  await send(hs, a, main, text("Welcome to the synthetic room."));
  await send(hs, a, main, text("A second message from the same sender should be grouped."));
  await send(hs, b, main, text(LONG_JA));
  await send(hs, b, main, text("https://example.invalid/a/very/long/path/without/any/spaces/that/has/to/wrap/somewhere/or/it/will/overflow/the/window?query=abcdefghijklmnopqrstuvwxyz0123456789"));
  await send(hs, c, main, html("bold italic code list", "<p><strong>Bold</strong>, <em>italic</em>, <code>inline code</code>, <del>struck</del> and a <a href=\"https://example.invalid/\">link</a>.</p><ul><li>First item</li><li>Second item<ul><li>Nested item</li></ul></li></ul><ol><li>One</li><li>Two</li></ol>"));
  await send(hs, a, main, html("fn main() {}", "<pre><code class=\"language-rust\">fn main() {\n    let answer = 42;\n    println!(\"a fairly long line of source code that does not fit a narrow window: {answer}\");\n}\n</code></pre>"));
  const quoted = await send(hs, b, main, html("> quoted\n\nafter", "<blockquote><p>A quoted paragraph.</p></blockquote><p>Text after the quote.</p>"));
  await send(hs, c, main, text("Replying to the quote.", { "m.relates_to": { "m.in_reply_to": { event_id: quoted } } }));
  await sendImage(hs, a, main, "landscape.png", 1280, 720, "testsrc2");
  await sendImage(hs, b, main, "portrait.png", 360, 900, "smptebars");
  await sendImage(hs, c, main, "tiny.png", 24, 24, "testsrc2");
  await send(hs, a, main, { msgtype: "m.emote", body: "waves" });
  await send(hs, b, main, { msgtype: "m.notice", body: "Automated notice." });
  const edited = await send(hs, c, main, text("Before the edit"));
  await send(hs, c, main, { ...text("* After the edit"), "m.new_content": text("After the edit"), "m.relates_to": { rel_type: "m.replace", event_id: edited } });
  const gone = await send(hs, a, main, text("This will be removed"));
  await api(hs, a, "PUT", `client/v3/rooms/${encodeURIComponent(main)}/redact/${encodeURIComponent(gone)}/r1`, {});
  const popular = await send(hs, b, main, text("A message with reactions 🎉"));
  for (const [t, keys] of [[a, ["👍", "🎉", "❤️"]], [b, ["👍"]], [c, ["👍", "🎉", "👀", "🚀"]]]) {
    for (const key of keys) {
      await send(hs, t, main, { "m.relates_to": { rel_type: "m.annotation", event_id: popular, key } }, "m.reaction");
    }
  }
  const threadRoot = await send(hs, a, main, text("Thread root: shall we discuss this in a thread?"));
  for (let i = 1; i <= 5; i += 1) {
    await send(hs, [b, c][i % 2], main, text(i === 3 ? LONG_JA : `Thread reply ${i}`, { "m.relates_to": { rel_type: "m.thread", event_id: threadRoot } }));
  }
  await send(hs, c, main, text("The newest message."));
  // Rows: runs of member changes, a poll, audio and video, a link.
  const rows = await make("rows", { name: "Rows", topic: "Notice runs, polls, media, links" });
  await send(hs, a, rows, text("Before the run of member changes."));
  const memberState = `client/v3/rooms/${encodeURIComponent(rows)}/state/m.room.member/${encodeURIComponent(people[2].user_id)}`;
  for (let i = 1; i <= 4; i += 1) {
    await api(hs, c, "PUT", memberState, { membership: "join", displayname: `Member 3 v${i}` });
  }
  await send(hs, a, rows, text("After the run of member changes."));
  const pollAnswers = [["yes", "Yes"], ["no", "No"], ["maybe", "Maybe later"]];
  const poll = await send(hs, a, rows, {
    "org.matrix.msc1767.text": "Shall we ship it?",
    "org.matrix.msc3381.poll.start": {
      kind: "org.matrix.msc3381.poll.disclosed",
      max_selections: 1,
      question: { "org.matrix.msc1767.text": "Shall we ship it?" },
      answers: pollAnswers.map(([id, label]) => ({ id, "org.matrix.msc1767.text": label }))
    }
  }, "org.matrix.msc3381.poll.start");
  for (const [token, answer] of [[b, "yes"], [c, "maybe"]]) {
    await send(hs, token, rows, {
      "m.relates_to": { rel_type: "m.reference", event_id: poll },
      "org.matrix.msc3381.poll.response": { answers: [answer] }
    }, "org.matrix.msc3381.poll.response");
  }
  await send(hs, b, rows, text("A link to read: https://example.invalid/article"));
  for (const [name, mime, msgtype, args] of [
    ["tone.wav", "audio/wav", "m.audio", ["-f", "lavfi", "-i", "sine=frequency=440:duration=3"]],
    ["clip.mp4", "video/mp4", "m.video", ["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=10:duration=2", "-pix_fmt", "yuv420p"]]
  ]) {
    const path = join(root, "media", name);
    mkdirSync(dirname(path), { recursive: true });
    const r = spawnSync("ffmpeg", ["-loglevel", "error", "-y", ...args, path], { env: minimalEnvironment(), stdio: "ignore" });
    if (r.status !== 0 || !existsSync(path)) continue;
    const bytes = readFileSync(path);
    const { content_uri: url } = await api(hs, c, "POST", `media/v3/upload?filename=${name}`, bytes, mime);
    await send(hs, c, rows, { msgtype, body: name, url, info: { mimetype: mime, size: bytes.length, duration: msgtype === "m.audio" ? 3000 : 2000 } });
  }
  // A space with two rooms, for the space switcher.
  const { room_id: space } = await createRoom(hs, a, {
    preset: "private_chat", name: "Project space", creation_content: { type: "m.space" }
  });
  rooms.space = space;
  for (const p of people.slice(1)) {
    await inviteUser(hs, a, space, p.user_id);
    await joinRoom(hs, p.access_token, space);
  }
  for (const [key, name] of [["spaceA", "Space room A"], ["spaceB", "Space room B"]]) {
    const child = await make(key, { name });
    await api(hs, a, "PUT", `client/v3/rooms/${encodeURIComponent(space)}/state/m.space.child/${encodeURIComponent(child)}`, { via: ["localhost"] });
    await api(hs, a, "PUT", `client/v3/rooms/${encodeURIComponent(child)}/state/m.space.parent/${encodeURIComponent(space)}`, { via: ["localhost"], canonical: true });
    await send(hs, a, child, text(`Hello from ${name}.`));
  }
  // Navigation fixtures: a public room in the directory (alias #lounge), and a
  // space with a joined child, an unjoined child and two suggested children.
  // Unjoined rooms live under `extra` so the viewer does not join them.
  const extra = {};
  const publicRoom = async (name, alias) => {
    const { room_id } = await createRoom(hs, a, {
      preset: "public_chat", visibility: "public", name, topic: `${name} for the room directory`,
      ...(alias ? { room_alias_name: alias } : {})
    });
    await send(hs, a, room_id, text(`Welcome to ${name}.`));
    return room_id;
  };
  extra.lounge = await publicRoom("Public Lounge", "lounge");
  extra.library = await publicRoom("Public Library", "library");
  const { room_id: navSpace } = await createRoom(hs, a, {
    preset: "public_chat", name: "Navigation space", room_alias_name: "navspace",
    creation_content: { type: "m.space" }
  });
  rooms.navSpace = navSpace;
  const navJoined = await make("navJoined", { name: "Nav joined" });
  const child = async (room, suggested) => {
    await api(hs, a, "PUT", `client/v3/rooms/${encodeURIComponent(navSpace)}/state/m.space.child/${encodeURIComponent(room)}`,
      { via: ["localhost"], ...(suggested ? { suggested: true } : {}) });
  };
  await child(navJoined, false);
  extra.navUnjoined = await publicRoom("Nav unjoined");
  await child(extra.navUnjoined, false);
  extra.navSuggested1 = await publicRoom("Nav suggested one");
  extra.navSuggested2 = await publicRoom("Nav suggested two");
  await child(extra.navSuggested1, true);
  await child(extra.navSuggested2, true);
  return { rooms, extra, tokens: [a, b, c], userIds: people.map((p) => p.user_id) };
}

async function serve() {
  checkInstalledHomeserver("tuwunel");
  rmSync(root, { recursive: true, force: true });
  mkdirSync(join(root, "server"), { recursive: true, mode: 0o700 });
  const port = await freePort();
  const hs = `http://127.0.0.1:${port}`;
  const config = join(root, "server/tuwunel.toml");
  const log = join(root, "server/tuwunel.log");
  writeFileSync(config, tuwunelConfig({ serverName: "localhost", port, dataDir: join(root, "server/db") }));
  const child = startHomeserver("tuwunel", config, log);
  let stopping = false;
  const stop = async (code) => {
    if (stopping) return;
    stopping = true;
    rmSync(statePath, { force: true });
    await stopProcess(child);
    process.exit(code);
  };
  process.once("SIGINT", () => void stop(0));
  process.once("SIGTERM", () => void stop(0));
  child.once("exit", () => void stop(1));
  try {
    await waitForHomeserver(hs, child, 30000, log);
    const seeded = await seed(hs);
    writePrivate(statePath, { homeserver: hs, ...seeded });
    console.log(`gpui_sandbox=ready rooms=${Object.keys(seeded.rooms).length}`);
  } catch (error) {
    console.error(error.message);
    await stop(1);
  }
}

async function viewer() {
  const state = JSON.parse(readFileSync(statePath, "utf8"));
  const [name] = rest;
  if (!/^[a-z0-9-]+$/.test(name ?? "")) throw new Error("viewer needs a lower-case NAME");
  const hs = state.homeserver;
  const [a] = state.tokens;
  const password = secret();
  const me = await registerUser(hs, name, password);
  await setDisplayName(hs, me.access_token, me.user_id, `Viewer ${name}`);
  for (const [key, room] of Object.entries(state.rooms)) {
    if (key.startsWith("dm")) continue;
    await inviteUser(hs, a, room, me.user_id);
    if (key !== "invite") await joinRoom(hs, me.access_token, room);
  }
  const dm = await createRoom(hs, a, { is_direct: true, preset: "trusted_private_chat", invite: [me.user_id] });
  await send(hs, a, dm.room_id, text("Direct message 👋"));
  await joinRoom(hs, me.access_token, dm.room_id);
  await api(hs, me.access_token, "PUT", `client/v3/user/${encodeURIComponent(me.user_id)}/account_data/m.direct`,
    { [state.userIds[0]]: [dm.room_id] });
  state.rooms.dm = dm.room_id;
  writePrivate(statePath, state);
  writePrivate(join(root, `${name}.json`), { homeserver: hs, username: name, password });
  console.log("gpui_sandbox_viewer=ok");
}

async function poke() {
  const state = JSON.parse(readFileSync(statePath, "utf8"));
  const [name, value] = rest;
  const room = state.rooms[name];
  if (!room) throw new Error(`unknown room; one of ${Object.keys(state.rooms).join(", ")}`);
  const token = state.tokens[0];
  if (command === "say") await send(state.homeserver, token, room, text(value));
  else if (command === "burst") {
    for (let i = 1; i <= Number(value); i += 1) await send(state.homeserver, token, room, text(`Burst ${i}`));
  } else {
    const user = encodeURIComponent(state.userIds[0]);
    await api(state.homeserver, token, "PUT", `client/v3/rooms/${encodeURIComponent(room)}/typing/${user}`, { typing: true, timeout: 20000 });
  }
  console.log(`gpui_sandbox_${command}=ok`);
}

if (command === "serve") await serve();
else if (command === "viewer") await viewer();
else if (["say", "burst", "typing"].includes(command)) await poke();
else {
  console.error("usage: sandbox.mjs serve | viewer NAME | say ROOM TEXT | burst ROOM N | typing ROOM  [--root=DIR]");
  process.exit(2);
}
