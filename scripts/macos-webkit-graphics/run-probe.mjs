#!/usr/bin/env node
// #2504 WebKit graphics attribution run (parent #2503). macOS only.
//
// Drives scripts/macos-webkit-graphics/WebKitGraphicsProbe.swift (a system
// WKWebView host) through one scenario page and samples the probe's own
// WebKit helpers with CLI tools only (no Instruments): `vmmap --summary`,
// full `vmmap` (IOSurface regions only), and `footprint`. Helper PIDs come
// from the probe's WKWebView SPI (`_webProcessIdentifier`,
// `_gpuProcessIdentifier`, `_networkProcessIdentifier`), so no `sudo` or
// `launchctl procinfo` is needed and helper replacement is detected per sample.
//
// Usage:
//   node scripts/macos-webkit-graphics/run-probe.mjs \
//     --probe=/tmp/wkgfx-probe --harness-dir=/tmp/koushi-2504-harness \
//     --page=app|control --out=/path/run.json [--idle-short=10 --idle-long=120 --idle-leave=300]
//
// Output is aggregates only: byte/area/count sums per process role, layer
// census aggregates and IOSurface survival counts. Region addresses are used
// in memory to match surfaces across samples and are never written.

import { spawn, execFile } from "node:child_process";
import { createServer } from "node:http";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { createInterface } from "node:readline";
import { dirname, extname, join, resolve, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const args = Object.fromEntries(
  process.argv.slice(2).map((a) => {
    const [k, ...v] = a.replace(/^--/, "").split("=");
    return [k, v.join("=") || "1"];
  })
);
const PAGE = args.page ?? "app";
const OUT = resolve(args.out ?? `/tmp/koushi-2504-${PAGE}.json`);
const PROBE = resolve(args.probe ?? "/tmp/wkgfx-probe");
const HARNESS_DIR = resolve(args["harness-dir"] ?? "/tmp/koushi-2504-harness");
const IDLE_SHORT = Number(args["idle-short"] ?? 10);
const IDLE_LONG = Number(args["idle-long"] ?? 120);
const IDLE_LEAVE = Number(args["idle-leave"] ?? 300);
const ROWS = Number(args.rows ?? 3000);
const WIDTH = 1280;
const HEIGHT = 820;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const t0 = Date.now();
const log = (msg) => console.log(`[${((Date.now() - t0) / 1000).toFixed(0)}s] ${msg}`);

function run(cmd, argv, timeoutMs = 90_000) {
  return new Promise((res) => {
    execFile(cmd, argv, { timeout: timeoutMs, maxBuffer: 256 * 1024 * 1024 }, (err, stdout, stderr) => {
      res({ ok: !err, code: err?.code ?? 0, stdout: String(stdout), stderr: String(stderr) });
    });
  });
}

// ---------- parsing (aggregates only) ----------
const UNIT = { B: 1, K: 1024, M: 1024 ** 2, G: 1024 ** 3, T: 1024 ** 4 };
function size(tok) {
  const m = /^([\d.]+)\s*([BKMGT])?B?$/i.exec(String(tok).trim());
  if (!m) return null;
  return Math.round(Number(m[1]) * (UNIT[(m[2] ?? "B").toUpperCase()] ?? 1));
}

const SUMMARY_COLS = ["virtual", "resident", "dirty", "swapped", "volatile", "nonvol", "empty"];
export function parseVmmapSummary(text) {
  const out = { footprint: null, footprint_peak: null, regions: {} };
  const fp = /^Physical footprint:\s+(\S+)/m.exec(text);
  const pk = /^Physical footprint \(peak\):\s+(\S+)/m.exec(text);
  if (fp) out.footprint = size(fp[1]);
  if (pk) out.footprint_peak = size(pk[1]);
  const start = text.indexOf("REGION TYPE");
  if (start < 0) return out;
  const block = text.slice(start).split("\n");
  for (const line of block.slice(2)) {
    if (/^=+/.test(line.trim()) && Object.keys(out.regions).length) break;
    const m = /^(.+?)\s+((?:[\d.]+[KMGT]?\s+){7})(\d+)\b/.exec(line);
    if (!m) continue;
    const name = m[1].trim();
    if (name.startsWith("===")) continue;
    const vals = m[2].trim().split(/\s+/).map(size);
    const row = Object.fromEntries(SUMMARY_COLS.map((c, i) => [c, vals[i]]));
    row.count = Number(m[3]);
    out.regions[name] = row;
  }
  return out;
}

// Full vmmap: IOSurface (and IOAccelerator) region lines with PURGE state.
export function parseVmmapSurfaces(text) {
  const re =
    /^(IOSurface|IOAccelerator|CoreAnimation)\s+([0-9a-f]+)-([0-9a-f]+)\s+\[\s*(\S+)\s+(\S+)\s+(\S+)\s+(\S+)\s*\]\s+\S+\s+SM=(\S+)(?:\s+PURGE=(\S))?/gim;
  const kinds = {};
  const keys = new Set();
  for (const m of text.matchAll(re)) {
    const kind = m[1];
    const k = (kinds[kind] ??= { count: 0, virtual: 0, resident: 0, dirty: 0, swapped: 0, purge: {} });
    k.count += 1;
    k.virtual += size(m[4]) ?? 0;
    k.resident += size(m[5]) ?? 0;
    k.dirty += size(m[6]) ?? 0;
    k.swapped += size(m[7]) ?? 0;
    const p = m[9] ?? "-";
    const pp = (k.purge[p] ??= { count: 0, virtual: 0, resident: 0 });
    pp.count += 1;
    pp.virtual += size(m[4]) ?? 0;
    pp.resident += size(m[5]) ?? 0;
    if (kind === "IOSurface") keys.add(`${m[2]}:${size(m[4])}`);
  }
  return { kinds, keys };
}

// footprint text (formatted units): Dirty Clean Reclaimable Regions Category
export function parseFootprint(text) {
  const out = { footprint: null, peak: null, categories: {} };
  const fp = /phys_footprint:\s+([\d.]+\s*[KMGT]?B)/.exec(text);
  const pk = /phys_footprint_peak:\s+([\d.]+\s*[KMGT]?B)/.exec(text);
  if (fp) out.footprint = size(fp[1].replace(/\s+/g, ""));
  if (pk) out.peak = size(pk[1].replace(/\s+/g, ""));
  const re = /^\s*([\d.]+\s*[KMGT]?B)\s+([\d.]+\s*[KMGT]?B)\s+([\d.]+\s*[KMGT]?B)\s+(\d+)\s+(.+?)\s*$/gm;
  for (const m of text.matchAll(re)) {
    const name = m[5];
    if (name === "TOTAL" || name.startsWith("---")) continue;
    out.categories[name] = {
      dirty: size(m[1].replace(/\s+/g, "")),
      clean: size(m[2].replace(/\s+/g, "")),
      reclaimable: size(m[3].replace(/\s+/g, "")),
      regions: Number(m[4])
    };
  }
  return out;
}

const GRAPHICS_SUMMARY = [
  "owned unmapped (graphics)",
  "IOSurface",
  "IOAccelerator",
  "IOAccelerator (graphics)",
  "CoreAnimation",
  "CG image",
  "CG raster data",
  "Image IO",
  "CoreUI image data"
];

function summarizeProcess(summary, surfaces, fpt) {
  const g = {};
  for (const name of GRAPHICS_SUMMARY) {
    const r = summary.regions[name];
    if (r) g[name] = { dirty: r.dirty, swapped: r.swapped, resident: r.resident, volatile: r.volatile, nonvol: r.nonvol, empty: r.empty, count: r.count };
  }
  const graphicsDirtySwapped = Object.values(g).reduce((a, r) => a + (r.dirty ?? 0) + (r.swapped ?? 0), 0);
  const fcat = {};
  for (const [name, c] of Object.entries(fpt?.categories ?? {})) {
    if (/graphics|IOSurface|IOAccel|CoreAnimation|WebKit malloc|MALLOC_|JS /i.test(name)) fcat[name] = c;
  }
  return {
    footprint: summary.footprint,
    footprint_peak: summary.footprint_peak,
    graphics_regions: g,
    graphics_dirty_plus_swapped: graphicsDirtySwapped,
    non_graphics_derived: summary.footprint !== null ? Math.max(0, summary.footprint - graphicsDirtySwapped) : null,
    webkit_malloc_dirty: summary.regions["WebKit Malloc"]?.dirty ?? null,
    mapped_surfaces: surfaces?.kinds ?? null,
    footprint_tool: fpt ? { footprint: fpt.footprint, peak: fpt.peak, categories: fcat } : null
  };
}

// ---------- probe protocol ----------
class Probe {
  constructor(url) {
    this.child = spawn(PROBE, ["--width", String(WIDTH), "--height", String(HEIGHT), "--url", url], {
      stdio: ["pipe", "pipe", "inherit"]
    });
    this.waiters = [];
    this.events = [];
    this.nextId = 1;
    createInterface({ input: this.child.stdout }).on("line", (line) => {
      let msg;
      try {
        msg = JSON.parse(line);
      } catch {
        return;
      }
      this.events.push(msg);
      if (msg.event === "webcontent_terminated") log("WebContent terminated");
      this.waiters = this.waiters.filter((w) => !w(msg));
    });
  }
  wait(pred, timeoutMs = 60_000) {
    const hit = this.events.find(pred);
    if (hit) return Promise.resolve(hit);
    return new Promise((res, rej) => {
      const timer = setTimeout(() => rej(new Error("probe timeout")), timeoutMs);
      this.waiters.push((msg) => {
        if (pred(msg)) {
          clearTimeout(timer);
          res(msg);
          return true;
        }
        return false;
      });
    });
  }
  async send(cmd, extra = {}, timeoutMs = 60_000) {
    const id = this.nextId++;
    this.child.stdin.write(JSON.stringify({ cmd, id, ...extra }) + "\n");
    return this.wait((m) => m.id === id && (cmd === "resize" || cmd === "load" || m.event !== "ack"), timeoutMs);
  }
  async eval(js, timeoutMs = 120_000) {
    const r = await this.send("eval", { js }, timeoutMs);
    if (!r.ok) throw new Error(`eval failed: ${r.error}`);
    return JSON.parse(r.value);
  }
  quit() {
    try {
      this.child.stdin.write(JSON.stringify({ cmd: "quit" }) + "\n");
    } catch {}
  }
}

// ---------- page scripts ----------
const DOM_SCAN = `
  const vw = innerWidth, vh = innerHeight;
  const reasons = {};
  const add = (k, r) => {
    const a = (reasons[k] ??= { count: 0, area: 0, visible_area: 0 });
    a.count += 1;
    a.area += Math.round(r.width * r.height);
    const w = Math.max(0, Math.min(r.right, vw) - Math.max(r.left, 0));
    const h = Math.max(0, Math.min(r.bottom, vh) - Math.max(r.top, 0));
    a.visible_area += Math.round(w * h);
  };
  const all = document.querySelectorAll("*");
  for (const el of all) {
    const s = getComputedStyle(el);
    let r = null;
    const rect = () => (r ??= el.getBoundingClientRect());
    if (s.position === "fixed" || s.position === "sticky") add("position_" + s.position, rect());
    if (s.willChange && s.willChange !== "auto") add("will_change", rect());
    if (s.transform && s.transform !== "none") add(s.transform.startsWith("matrix3d") ? "transform_3d" : "transform_2d", rect());
    if ((s.backdropFilter && s.backdropFilter !== "none") || (s.webkitBackdropFilter && s.webkitBackdropFilter !== "none")) add("backdrop_filter", rect());
    if (s.filter && s.filter !== "none") add("filter", rect());
    if (s.animationName && s.animationName !== "none") add("animation", rect());
    if (s.mixBlendMode && s.mixBlendMode !== "normal") add("blend_mode", rect());
    if ((s.overflowY === "auto" || s.overflowY === "scroll" || s.overflowX === "auto" || s.overflowX === "scroll") && (el.scrollHeight > el.clientHeight || el.scrollWidth > el.clientWidth)) add("scroller", rect());
    if (el.tagName === "VIDEO" || el.tagName === "CANVAS" || el.tagName === "IFRAME") add("media_" + el.tagName.toLowerCase(), rect());
    if (el.tagName === "IMG") add("img", rect());
  }
  const tl = document.querySelector("[data-testid=timeline-view]");
  return {
    dom_nodes: all.length,
    reasons,
    visibility: document.visibilityState,
    timeline_total: tl ? Number(tl.dataset.totalItems) : document.querySelectorAll("#tl > .row").length,
    timeline_rendered: tl ? Number(tl.dataset.renderedItems) : document.querySelectorAll("#tl > .row").length,
    js_heap: performance.memory ? performance.memory.usedJSHeapSize : null
  };
`;

const SCROLLER = `document.querySelector("[data-testid=timeline-view]") ?? document.getElementById("tl")`;
const frames = `const frame = () => new Promise((r) => requestAnimationFrame(() => r()));`;
const SCROLL_WORKLOAD = `
  ${frames}
  const el = ${SCROLLER};
  const steps = 60;
  let moved = 0;
  for (let pass = 0; pass < 2; pass += 1) {
    for (let i = 0; i < steps; i += 1) {
      const max = el.scrollHeight - el.clientHeight;
      const target = pass === 0 ? max * (1 - (i + 1) / steps) : max * ((i + 1) / steps);
      el.dispatchEvent(new WheelEvent("wheel", { deltaY: pass === 0 ? -400 : 400, bubbles: true }));
      el.scrollTop = target;
      el.dispatchEvent(new Event("scroll", { bubbles: true }));
      moved += 1;
      await frame(); await frame(); await frame();
    }
  }
  return { steps: moved, scroll_height: el.scrollHeight };
`;

// Synthetic rooms: same row shape as e2e/support/rendererBudgetFixtures.ts.
const APP_SETUP = (rows) => `
  const USER = "@harness-user:example.invalid";
  const SPACE = "!harness-space:example.invalid";
  const rooms = [
    { roomId: "!probe-long-a:example.invalid", name: "Probe Long A", rowCount: ${rows}, isDm: false },
    { roomId: "!probe-long-b:example.invalid", name: "Probe Long B", rowCount: ${rows}, isDm: false },
    { roomId: "!probe-quiet-dm:example.invalid", name: "Probe Quiet DM", rowCount: 30, isDm: true }
  ];
  for (let i = 0; i < 200 && !(window.__harness && document.querySelector("[data-testid=timeline-view]")); i += 1)
    await new Promise((r) => setTimeout(r, 100));
  const h = window.__harness;
  if (!h) throw new Error("harness not ready");
  const summary = (room) => ({ room_id: room.roomId, display_name: room.name, display_label: room.name,
    original_display_label: room.name, avatar: null, is_dm: room.isDm,
    dm_user_ids: room.isDm ? ["@probe-dm-peer:example.invalid"] : [], tags: { favourite: null, low_priority: null },
    unread_count: 0, notification_count: 0, highlight_count: 0, parent_space_ids: room.isDm ? [] : [SPACE],
    dm_space_ids: [], is_encrypted: false, latest_event: null });
  const side = (room) => ({ room_id: room.roomId, display_name: room.name, avatar: null,
    tags: { favourite: null, low_priority: null }, unread_count: 0, highlight_count: 0, notification_count: 0,
    display_count: 0, has_unread_content: false, is_attention_highlighted: false, has_unread_mention: false, is_muted: false });
  const base = h.currentSnapshot();
  const ids = new Set(rooms.map((r) => r.roomId));
  const keep = (rows) => rows.filter((r) => !ids.has(r.room_id));
  const sidebarRooms = rooms.filter((r) => !r.isDm).map(side);
  const people = rooms.filter((r) => r.isDm).map(side);
  h.setSnapshot({ ...base,
    state: { ...base.state,
      domain: { ...base.state.domain, rooms: [...keep(base.state.domain.rooms), ...rooms.map(summary)] },
      ui: { ...base.state.ui, room_list: { ...base.state.ui.room_list,
        items: [...keep(base.state.ui.room_list.items), ...rooms.map((r) => ({ room_id: r.roomId, kind: "room" }))] } } },
    sidebar: { ...base.sidebar,
      space_rooms: [...keep(base.sidebar.space_rooms), ...sidebarRooms],
      global_dms: [...keep(base.sidebar.global_dms), ...people],
      sections: { ...base.sidebar.sections, rooms: [...keep(base.sidebar.sections.rooms), ...sidebarRooms],
        people: [...keep(base.sidebar.sections.people), ...people] } } });
  h.pushStateUpdate();
  const item = (room, i) => {
    const it = { id: { Event: { event_id: "$probe-" + room.roomId.slice(7, 13) + "-" + i + ":example.invalid" } },
      sender: USER, sender_label: "Harness User",
      body: "probe row " + i + "\\nSecond line so the row has a stable two-line height.",
      timestamp_ms: 1800000000000 + i * 1000, in_reply_to_event_id: null, thread_root: null, thread_summary: null,
      can_react: true, is_redacted: false, is_hidden: false, can_redact: true, is_edited: false, can_edit: true,
      reactions: [], send_state: null };
    if (i % 5 === 2) it.reactions = [{ key: "+1", count: 2, reacted_by_me: false, my_reaction_event_id: null,
      sender_preview: [{ user_id: "@reactor-a:example.invalid", display_label: "Reactor A" }] }];
    return it;
  };
  window.__probeRooms = rooms;
  window.__probeGen = {};
  window.__probeOpen = async (index) => {
    const room = rooms[index];
    for (let i = 0; i < 100; i += 1) {
      const btn = [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === room.name || b.getAttribute("aria-label") === room.name);
      if (btn) { btn.click(); break; }
      await new Promise((r) => setTimeout(r, 50));
    }
    const gen = (window.__probeGen[room.roomId] ?? 1) + 1;
    window.__probeGen[room.roomId] = gen;
    await h.pushCoreEvent({ kind: "Timeline", event: { InitialItems: { request_id: null,
      key: { account_key: USER, kind: { Room: { room_id: room.roomId } } }, generation: gen,
      items: Array.from({ length: room.rowCount }, (_, i) => item(room, i)) } } });
    for (let i = 0; i < 200; i += 1) {
      const tl = document.querySelector("[data-testid=timeline-view]");
      if (tl && Number(tl.dataset.totalItems) === room.rowCount) return { total: room.rowCount, rendered: Number(tl.dataset.renderedItems) };
      await new Promise((r) => setTimeout(r, 50));
    }
    throw new Error("room rows did not land");
  };
  return { seeded: rooms.length };
`;

// ---------- sampling ----------
const surfaceHistory = new Map(); // role -> Set of keys from the previous sample
const surfaceFirst = new Map(); // role -> Set of keys seen at the "peak" mark
const samples = [];

async function sample(probe, label, phase) {
  const startedAt = Date.now();
  const layers = await probe.send("layers");
  let dom = null;
  try {
    dom = await probe.eval(DOM_SCAN);
  } catch (e) {
    dom = { error: String(e.message).slice(0, 80) };
  }
  const pids = { webcontent: layers.webcontent_pid, gpu: layers.gpu_pid, networking: layers.networking_pid, ui: layers.ui_pid };
  const procs = {};
  for (const [role, pid] of Object.entries(pids)) {
    if (!pid) {
      procs[role] = { status: "unattributed" };
      continue;
    }
    const s = await run("vmmap", ["--summary", String(pid)]);
    const full = role === "networking" ? null : await run("vmmap", [String(pid)], 180_000);
    const f = await run("footprint", [String(pid)]);
    const summary = s.ok ? parseVmmapSummary(s.stdout) : null;
    const surfaces = full?.ok ? parseVmmapSurfaces(full.stdout) : null;
    const fpt = f.ok ? parseFootprint(f.stdout) : null;
    procs[role] = summary
      ? { status: "available", ...summarizeProcess(summary, surfaces, fpt) }
      : { status: "failed", detail: s.stderr.split("\n")[0].slice(0, 120) };
    if (surfaces) {
      const prev = surfaceHistory.get(role);
      const mark = surfaceFirst.get(role);
      procs[role].iosurface_survival = {
        current: surfaces.keys.size,
        kept_from_previous_sample: prev ? [...surfaces.keys].filter((k) => prev.has(k)).length : null,
        kept_from_peak_mark: mark ? [...surfaces.keys].filter((k) => mark.has(k)).length : null,
        peak_mark_size: mark ? mark.size : null
      };
      surfaceHistory.set(role, surfaces.keys);
      if (phase === "peak_mark") surfaceFirst.set(role, surfaces.keys);
    }
  }
  const multi = await run("footprint", Object.values(pids).filter(Boolean).map(String));
  const total = /^\s*([\d.]+\s*[KMGT]?B)\s+TOTAL/m.exec(multi.stdout);
  const dedup = /Footprint:\s+([\d.]+\s*[KMGT]?B)/g;
  const rec = {
    label,
    phase,
    t_s: Math.round((startedAt - t0) / 1000),
    sample_duration_s: Math.round((Date.now() - startedAt) / 1000),
    pids_stable: null,
    window: { backing_scale: layers.backing_scale, occlusion_visible: layers.occlusion_visible, w: layers.frame_w, h: layers.frame_h },
    layers: layers.census,
    dom,
    processes: procs,
    footprint_multi: { ok: multi.ok, total_dirty: total ? size(total[1].replace(/\s+/g, "")) : null, per_process: [...multi.stdout.matchAll(dedup)].length }
  };
  const prevPids = samples.at(-1)?.pids;
  rec.pids = pids;
  rec.pids_stable = prevPids ? Object.keys(pids).every((k) => prevPids[k] === pids[k]) : true;
  samples.push(rec);
  const wc = procs.webcontent, gpu = procs.gpu;
  const mib = (b) => (b === null || b === undefined ? "n/a" : (b / 1048576).toFixed(1));
  log(
    `${label}: layers=${layers.census.layers} contents=${layers.census.with_contents} ` +
      `WC fp=${mib(wc?.footprint)} gfx=${mib(wc?.graphics_dirty_plus_swapped)} ` +
      `GPU fp=${mib(gpu?.footprint)} UI fp=${mib(procs.ui?.footprint)} rendered=${dom?.timeline_rendered}`
  );
}

async function idleSamples(probe, prefix) {
  await sample(probe, `${prefix}.immediate`, "immediate");
  await sleep(IDLE_SHORT * 1000);
  await sample(probe, `${prefix}.idle_${IDLE_SHORT}s`, "idle");
  await sleep(IDLE_LONG * 1000);
  await sample(probe, `${prefix}.idle_${IDLE_LONG}s`, "idle");
}

const WIDTHS = [1024, 760, 1440, 1280];
async function widthWorkload(probe) {
  for (let cycle = 0; cycle < 3; cycle += 1) {
    for (const w of WIDTHS) {
      await probe.send("resize", { w, h: HEIGHT });
      await sleep(600);
    }
  }
}

// ---------- server ----------
function startServer() {
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".json": "application/json", ".svg": "image/svg+xml", ".woff2": "font/woff2", ".png": "image/png" };
  const server = createServer((req, res) => {
    const path = decodeURIComponent(new URL(req.url, "http://x").pathname);
    const file =
      path === "/static-control.html"
        ? join(here, "static-control.html")
        : normalize(join(HARNESS_DIR, path));
    if (!file.startsWith(HARNESS_DIR) && !file.startsWith(here)) {
      res.writeHead(403).end();
      return;
    }
    if (!existsSync(file)) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { "content-type": types[extname(file)] ?? "application/octet-stream" });
    res.end(readFileSync(file));
  });
  return new Promise((r) => server.listen(0, "127.0.0.1", () => r(server)));
}

async function main() {
  if (process.platform !== "darwin") throw new Error("macOS only");
  const server = await startServer();
  const port = server.address().port;
  const url = PAGE === "app" ? `http://127.0.0.1:${port}/appHarness.html` : `http://127.0.0.1:${port}/static-control.html`;
  const probe = new Probe(url);
  const meta = { page: PAGE, rows: ROWS, window: `${WIDTH}x${HEIGHT}`, idle_short_s: IDLE_SHORT, idle_long_s: IDLE_LONG, idle_leave_s: IDLE_LEAVE, started: new Date().toISOString() };
  try {
    await probe.wait((m) => m.event === "loaded", 60_000);
    const open = async (i) => (PAGE === "app" ? probe.eval(`return await window.__probeOpen(${i});`) : probe.eval(`return window.fillRows(${i + 1}, ${i === 2 ? 30 : ROWS});`));
    if (PAGE === "app") meta.setup = await probe.eval(APP_SETUP(ROWS));
    meta.first_open = await open(0);
    await sleep(5000);
    await sample(probe, "baseline.before", "before");

    log("scroll workload");
    meta.scroll = await probe.eval(SCROLL_WORKLOAD, 300_000);
    await idleSamples(probe, "scroll");

    log("room change workload");
    for (let i = 0; i < 6; i += 1) {
      await open(i % 2 === 0 ? 1 : 0);
      await sleep(800);
      await probe.eval(SCROLL_WORKLOAD.replace("const steps = 60", "const steps = 10"), 120_000);
    }
    await idleSamples(probe, "room_change");

    log("width change workload (high usage)");
    await open(0);
    await probe.eval(SCROLL_WORKLOAD.replace("const steps = 60", "const steps = 20"), 120_000);
    await widthWorkload(probe);
    await probe.eval(SCROLL_WORKLOAD.replace("const steps = 60", "const steps = 20"), 120_000);
    await sample(probe, "high_usage.peak_mark", "peak_mark");
    await sleep(IDLE_SHORT * 1000);
    await sample(probe, `width_change.idle_${IDLE_SHORT}s`, "idle");
    await sleep(IDLE_LONG * 1000);
    await sample(probe, `width_change.idle_${IDLE_LONG}s`, "idle");

    log("leave the long room");
    await probe.eval(SCROLL_WORKLOAD.replace("const steps = 60", "const steps = 20"), 120_000);
    await sample(probe, "pre_leave", "peak_mark");
    meta.leave = await open(2);
    await sample(probe, "leave.immediate", "immediate");
    await sleep(IDLE_SHORT * 1000);
    await sample(probe, `leave.idle_${IDLE_SHORT}s`, "idle");
    await sleep(IDLE_LONG * 1000);
    await sample(probe, `leave.idle_${IDLE_LONG}s`, "idle");
    await sleep(Math.max(0, IDLE_LEAVE - IDLE_LONG) * 1000);
    await sample(probe, `leave.idle_${IDLE_LEAVE}s`, "idle");

    // Capability checks for the doc (exit status only).
    const wc = samples.at(-1).pids.webcontent;
    const caps = {};
    for (const [name, argv] of [
      ["heap_webcontent", ["heap", "-s", String(wc)]],
      ["leaks_webcontent", ["leaks", "--quiet", String(wc)]],
      ["footprint_unmapped_scan", ["footprint", "--unmapped", String(wc)]]
    ]) {
      const r = await run(argv[0], argv.slice(1), 120_000);
      caps[name] = { ok: r.ok, code: r.code, first_line: (r.stderr || r.stdout).split("\n").find((l) => l.trim())?.slice(0, 100) ?? "" };
      if (name === "footprint_unmapped_scan" && r.ok) caps[name].parsed = parseFootprint(r.stdout).categories;
    }
    meta.capabilities = caps;
  } finally {
    meta.finished = new Date().toISOString();
    meta.events = probe.events.filter((e) => e.event === "webcontent_terminated").length;
    probe.quit();
    server.close();
    writeFileSync(OUT, JSON.stringify({ meta, samples }, null, 2));
    log(`wrote ${OUT}`);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main().catch((e) => {
    console.error(e);
    process.exit(1);
  });
}
