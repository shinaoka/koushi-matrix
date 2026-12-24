#!/usr/bin/env node
// #2701: per-room payload baseline. Builds the release test binary, seeds each
// synthetic room once, copies the store for every run, and prints Markdown.
//
//   node scripts/measure-timeline-payload.mjs [--runs=3] [--parallel=3]
//     [--rooms=10000-none,100000-none] [--output=<file>]
//
// Linux/glibc only. Every phase is its own process: heap and footprint are
// process-wide. Use --parallel=1 for the page times: runs that share the host
// slow each other down.
import { execFile, execFileSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { cpus, tmpdir, totalmem, release } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const option = (name) =>
  process.argv.find((arg) => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
const runs = Number(option("runs") ?? 3);
const parallel = Number(option("parallel") ?? 3);
const only = option("rooms")?.split(",");
const TESTS = "timeline::manager::payload_baseline_tests::baseline::";
const ROOMS = [1_000, 10_000, 100_000].flatMap((events) =>
  ["none", "visible", "deep"]
    // 1,000 events fill 8 chunks: no room for a gap behind 40.
    .filter((gap) => gap !== "deep" || events > 1_000)
    .filter((gap) => !only || only.includes(`${events}-${gap}`))
    .map((gap) => ({ events, gap }))
);

function testBinary() {
  const output = execFileSync(
    "cargo",
    ["test", "--release", "-p", "koushi-core", "--lib", "--no-run", "--message-format=json"],
    { encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"] }
  );
  const artifact = output
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line))
    .find((message) => message.executable && message.target?.name === "koushi_core");
  if (!artifact) throw new Error("no koushi-core test binary was built");
  return artifact.executable;
}

async function phase(binary, name, room, store) {
  const { stdout } = await run(binary, ["--exact", TESTS + name, "--ignored", "--nocapture"], {
    maxBuffer: 1 << 26,
    timeout: 480_000,
    env: {
      ...process.env,
      RUST_MIN_STACK: "4194304",
      KOUSHI_PAYLOAD_STORE: store,
      KOUSHI_PAYLOAD_EVENTS: String(room.events),
      KOUSHI_PAYLOAD_GAP: room.gap
    }
  });
  if (!stdout.includes("1 passed")) throw new Error(`${name} did not run: ${stdout.slice(-500)}`);
  return stdout
    .split("\n")
    .filter((line) => line.includes("PAYLOAD {"))
    .map((line) => JSON.parse(line.slice(line.indexOf("{"))));
}

async function pool(jobs) {
  const queue = [...jobs];
  await Promise.all(
    Array.from({ length: parallel }, async () => {
      for (let job = queue.shift(); job; job = queue.shift()) await job();
    })
  );
}

const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const kib = (bytes) => (bytes / 1_024).toFixed(0);
const mib = (bytes) => (bytes / 1_048_576).toFixed(1);
const range = (values, show = String) => {
  const [low, high] = [Math.min(...values), Math.max(...values)];
  const middle = show(median(values));
  return show(low) === show(high) ? middle : `${middle} (${show(low)}–${show(high)})`;
};

const binary = testBinary();
const work = mkdtempSync(join(tmpdir(), "koushi-payload-"));
try {
  const samples = ROOMS.map(() => []);
  const seedOf = (room) => join(work, `seed-${room.events}-${room.gap}`);
  await pool(
    ROOMS.map((room) => async () => {
      mkdirSync(seedOf(room));
      await phase(binary, "seed_store", room, seedOf(room));
    })
  );
  await pool(
    Array.from({ length: runs }, (_, index) => index).flatMap((index) =>
      ROOMS.map((room, slot) => async () => {
        const store = join(work, `run-${room.events}-${room.gap}-${index}`);
        cpSync(seedOf(room), store, { recursive: true });
        samples[slot].push(await phase(binary, "measure", room, store));
        rmSync(store, { recursive: true, force: true });
      })
    )
  );

  const lines = [
    `Host: ${cpus()[0].model}, ${cpus().length} CPUs, ${Math.round(totalmem() / 2 ** 30)} GiB, Linux ${release()}. ` +
      `Release profile, ${runs} runs, up to ${parallel} at once; median (range).`,
    "",
    "| Room | Step | Cached chunks | Cache events | Cache JSON KiB | SDK timeline events | SDK timeline JSON KiB | Core events | Core struct + text KiB | Live heap MiB | RSS MiB | Peak RSS MiB | History requests | Notes |",
    "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |"
  ];
  ROOMS.forEach((room, slot) => {
    samples[slot][0].forEach(({ step }, index) => {
      const at = (key) => samples[slot].map((sample) => sample[index][key]);
      const extra = Object.keys(samples[slot][0][index].extra)
        .map((key) => {
          const values = samples[slot].map((sample) => sample[index].extra[key]);
          return `${key.replaceAll("_", " ")} ${range(values, (v) => String(Math.round(v * 10) / 10))}`;
        })
        .join(", ");
      const core = samples[slot].map((sample) => sample[index].core_struct + sample[index].core_text);
      lines.push(
        `| ${room.events / 1_000}k, gap ${room.gap} | ${step} | ${range(at("chunks"))} | ${range(at("cache_events"))} | ` +
          `${range(at("cache_json"), kib)} | ${range(at("timeline_events"))} | ${range(at("timeline_json"), kib)} | ` +
          `${range(at("core_events"))} | ${range(core, kib)} | ${range(at("heap"), mib)} | ${range(at("rss"), mib)} | ` +
          `${range(at("peak_rss"), mib)} | ${range(at("history_requests"))} | ${extra} |`
      );
    });
  });
  const report = lines.join("\n");
  console.log(report);
  const output = option("output");
  if (output) writeFileSync(output, `${report}\n`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
