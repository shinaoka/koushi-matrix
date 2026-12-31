import assert from "node:assert/strict";
import childProcess, { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { syncBuiltinESMExports } from "node:module";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { pathToFileURL } from "node:url";

import {
  SYNAPSE_QA_IMAGE_LABEL,
  SYNAPSE_QA_IMAGE_REPOSITORY,
  cleanupDockerHomeserver,
  cleanupStaleDockerImages,
  dockerBuildFailureKind,
  dockerCleanupFailureKind,
  homeserverFixtureCapabilities,
  minimalEnvironment,
  selectedServers,
  startHomeserver,
  stopProcess,
  synapseDockerfile,
  synapseEntrypoint,
  tuwunelConfig,
  waitForHomeserver
} from "./local-homeserver-qa.mjs";

function extractedSlidingSyncBoolean(entrypoint) {
  const assignments = [
    ...[
      ...entrypoint.matchAll(
        /^\s*(?:export\s+)?KOUSHI_SYNAPSE_MSC3575_ENABLED=(true|false)\s*$/gm
      )
    ].map((match) => match[1]),
    ...[...entrypoint.matchAll(/^\s*msc3575_enabled:\s*(true|false)$/gm)].map(
      (match) => match[1]
    )
  ];
  assert.equal(assignments.length, 1, "expected exactly one Sliding Sync boolean");
  return assignments[0] === "true";
}

function extractedPythonUpdater(entrypoint) {
  const programs = [
    ...entrypoint.matchAll(/python3 - \/data\/homeserver\.yaml <<'PYTHON'\n([\s\S]*?)\nPYTHON/g)
  ];
  assert.equal(programs.length, 1, "expected exactly one structured YAML updater");
  return programs[0][1];
}

function mockReadiness(t, probe) {
  t.mock.method(globalThis, "fetch", async () => ({ ok: true }));
  t.mock.method(childProcess, "spawnSync", probe);
  syncBuiltinESMExports();
  t.after(() => {
    t.mock.restoreAll();
    syncBuiltinESMExports();
  });
}

test("minimalEnvironment forwards the kache miss-diagnostics switch unchanged", (t) => {
  const saved = process.env.KACHE_EXPLAIN_MISS;
  t.after(() => {
    if (saved === undefined) {
      delete process.env.KACHE_EXPLAIN_MISS;
    } else {
      process.env.KACHE_EXPLAIN_MISS = saved;
    }
  });

  process.env.KACHE_EXPLAIN_MISS = "";
  assert.equal(
    minimalEnvironment().KACHE_EXPLAIN_MISS,
    "",
    "the value must pass through as-is, so even an empty one survives a copy that only tests presence"
  );
  delete process.env.KACHE_EXPLAIN_MISS;
  assert.equal(
    "KACHE_EXPLAIN_MISS" in minimalEnvironment(),
    false,
    "an unset variable must not become an empty one"
  );
});

test("minimalEnvironment forwards Docker daemon selection variables unchanged", (t) => {
  const keys = ["DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_CONFIG"];
  const saved = Object.fromEntries(keys.map((key) => [key, process.env[key]]));
  t.after(() => {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) {
        delete process.env[key];
      } else {
        process.env[key] = value;
      }
    }
  });

  process.env.DOCKER_HOST = "unix:///synthetic/rootless/docker.sock";
  process.env.DOCKER_CONTEXT = "synthetic-rootless";
  process.env.DOCKER_CONFIG = "/synthetic/docker-config";
  const forwarded = minimalEnvironment();
  assert.equal(forwarded.DOCKER_HOST, "unix:///synthetic/rootless/docker.sock");
  assert.equal(forwarded.DOCKER_CONTEXT, "synthetic-rootless");
  assert.equal(forwarded.DOCKER_CONFIG, "/synthetic/docker-config");

  for (const key of keys) {
    delete process.env[key];
  }
  const omitted = minimalEnvironment();
  for (const key of keys) {
    assert.equal(key in omitted, false, `unset ${key} must not appear in minimalEnvironment`);
  }
});

test("Synapse readiness waits for its native membership-table migrations", async (t) => {
  const runPython = spawnSync;
  let probes = 0;
  let program;
  mockReadiness(t, (command, args, options) => {
    assert.equal(command, "docker");
    assert.deepEqual(args.slice(0, 4), ["exec", "synthetic-owned", "python3", "-c"]);
    assert.ok(options.timeout > 0 && options.timeout <= 2000);
    program = args[4];
    return { status: ++probes === 1 ? 2 : 0 };
  });
  await waitForHomeserver("http://example.invalid", {
    exitCode: null, koushiDockerContainerName: "synthetic-owned"
  }, 2000, "synthetic.log");
  assert.equal(probes, 2, "versions alone must not declare native Sliding Sync ready");

  const runDir = mkdtempSync(join(tmpdir(), "koushi-synapse-readiness-test-"));
  try {
    const database = join(runDir, "homeserver.db");
    const setup = runPython("python3", ["-c", `import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("CREATE TABLE background_updates (update_name TEXT)")
c.commit()
`, database]);
    assert.equal(setup.status, 0);
    assert.match(program, /mode=ro/);
    const probe = program.replace("/data/homeserver.db", database);
    for (const name of [
      "sliding_sync_prefill_joined_rooms_to_recalculate_table_bg_update",
      "sliding_sync_joined_rooms_bg_update",
      "sliding_sync_membership_snapshots_bg_update"
    ]) {
      const insert = runPython("python3", ["-c", `import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("INSERT INTO background_updates VALUES (?)", (sys.argv[2],))
c.commit()
`, database, name]);
      assert.equal(insert.status, 0);
      assert.equal(runPython("python3", ["-c", probe]).status, 2);
      const remove = runPython("python3", ["-c", `import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("DELETE FROM background_updates")
c.commit()
`, database]);
      assert.equal(remove.status, 0);
    }
    const unrelated = runPython("python3", ["-c", `import sqlite3, sys
c = sqlite3.connect(sys.argv[1])
c.execute("INSERT INTO background_updates VALUES ('synthetic_unrelated_job')")
c.commit()
`, database]);
    assert.equal(unrelated.status, 0);
    assert.equal(runPython("python3", ["-c", probe]).status, 0);
  } finally {
    rmSync(runDir, { recursive: true, force: true });
  }
});

test("Synapse readiness probe errors fail without exposing child output", async (t) => {
  mockReadiness(t, () => ({ status: 1, stderr: "synthetic-private-output" }));
  await assert.rejects(waitForHomeserver("http://example.invalid", {
    exitCode: null, koushiDockerContainerName: "synthetic-owned"
  }, 1000, "synthetic.log"), { message: "Synapse Sliding Sync readiness probe failed" });
});

test("Synapse pending readiness expires on one monotonic deadline", { timeout: 1000 }, async (t) => {
  let probes = 0;
  let now = 0;
  mockReadiness(t, () => { probes++; now = 20; return { status: 2 }; });
  t.mock.method(Date, "now", () => 0);
  t.mock.method(performance, "now", () => now);
  await assert.rejects(waitForHomeserver("http://example.invalid", {
    exitCode: null, koushiDockerContainerName: "synthetic-owned"
  }, 20, "synthetic.log"), /Synapse Sliding Sync table migrations pending/);
  assert.equal(probes, 1);
});

test("Synapse readiness rejects a probe that finishes beyond its deadline", async (t) => {
  let now = 0;
  mockReadiness(t, () => { now = 20; return { status: 0 }; });
  t.mock.method(performance, "now", () => now);
  await assert.rejects(waitForHomeserver("http://example.invalid", {
    exitCode: null, koushiDockerContainerName: "synthetic-owned"
  }, 20, "synthetic.log"), /Synapse Sliding Sync readiness deadline expired/);
});

test("Tuwunel readiness never invokes the Synapse probe", async (t) => {
  mockReadiness(t, () => assert.fail("unexpected container probe"));
  await waitForHomeserver("http://example.invalid", { exitCode: null }, 1000, "synthetic.log");
});

test("docker build failures map to allow-listed kinds without echoing output", () => {
  const cases = [
    ["ERROR: toomanyrequests: You have reached your unauthenticated pull rate limit.", "registry_rate_limited"],
    ["ERROR: failed to authorize: failed to fetch oauth token: 401 Unauthorized", "registry_auth"],
    ["error getting credentials - err: exit status 1", "registry_auth"],
    ["docker.io/matrixdotorg/synapse:v9.9.9: not found: manifest unknown", "manifest_unknown"],
    ['failed to do request: Head "https://registry-1.docker.io/v2/": dial tcp: i/o timeout', "registry_network"],
    ["Cannot connect to the Docker daemon at unix:///var/run/docker.sock.", "daemon_unavailable"],
    ["ERROR: BuildKit is enabled but the buildx component is missing or broken.", "buildx_missing"],
    ["write /var/lib/docker/tmp: no space left on device", "disk_full"],
    ['ERROR: process "/bin/sh -c chmod 755 /x" did not complete successfully: exit code: 1', "dockerfile_step"],
    ["something nobody anticipated /home/someone/private", "unknown"]
  ];
  for (const [output, kind] of cases) {
    assert.equal(dockerBuildFailureKind(output), kind, output);
  }
  assert.equal(dockerBuildFailureKind("", new Error("spawn docker ENOENT")), "spawn_failed");
  assert.match(dockerBuildFailureKind("anything"), /^[a-z_]+$/);
});

test("Synapse fixture pins matrixdotorg/synapse v1.157.0", () => {
  const dockerfile = synapseDockerfile();
  const baseImages = dockerfile.split("\n").filter((line) => /^\s*FROM\s+/i.test(line));

  assert.equal(baseImages.length, 1);
  assert.equal(baseImages[0].trim(), "FROM docker.io/matrixdotorg/synapse:v1.157.0");
});

test("Synapse fixture raises the separate per-room join limit for population QA", () => {
  assert.match(synapseEntrypoint(), /\nrc_joins_per_room:\n  per_second: 1000\n  burst_count: 1000\n/);
});

test("Tuwunel fixture raises the repeated-login limits for QA", () => {
  const config = tuwunelConfig({
    serverName: "localhost:8008",
    port: 8008,
    dataDir: "/tmp/tuwunel-config-test"
  });

  for (const bucket of ["account", "address", "failed"]) {
    assert.match(
      config,
      new RegExp(
        `\\[global\\.rate_limiting\\.login\\.${bucket}\\]\\nper_second = 1000\\nburst_count = 1000\\n`
      ),
      `Tuwunel's ${bucket} login bucket must not throttle repeated QA sign-ins`
    );
  }
});

test("Synapse positive fixture enables simplified Sliding Sync", () => {
  const entrypoint = synapseEntrypoint();

  assert.equal(extractedSlidingSyncBoolean(entrypoint), true);
});

test("Synapse negative fixture disables simplified Sliding Sync", () => {
  const entrypoint = synapseEntrypoint({ slidingSyncEnabled: false });

  assert.equal(extractedSlidingSyncBoolean(entrypoint), false);
});

test("Synapse reapplies Sliding Sync to persisted config on every startup", () => {
  const runDir = mkdtempSync(join(tmpdir(), "koushi-synapse-config-test-"));
  try {
    const yamlShim = `import json
def safe_load(stream):
    return json.load(stream)
def safe_dump(value, stream, sort_keys=False):
    json.dump(value, stream)
`;
    writeFileSync(join(runDir, "yaml.py"), yamlShim);

    for (const requested of [true, false]) {
      const configPath = join(runDir, `homeserver-${requested}.yaml`);
      writeFileSync(
        configPath,
        JSON.stringify({ experimental_features: { msc3575_enabled: !requested } })
      );
      const entrypoint = synapseEntrypoint({ slidingSyncEnabled: requested });
      const updateStartsAfterCreation = entrypoint.indexOf("python3 - /data/homeserver.yaml");
      assert.ok(updateStartsAfterCreation > entrypoint.indexOf("\nfi\n"));
      assert.ok(entrypoint.indexOf("/start.py run") > updateStartsAfterCreation);

      const update = spawnSync("python3", ["-", configPath], {
        encoding: "utf8",
        env: {
          PATH: process.env.PATH,
          KOUSHI_SYNAPSE_MSC3575_ENABLED: String(requested),
          PYTHONPATH: runDir
        },
        input: extractedPythonUpdater(entrypoint)
      });
      assert.equal(update.status, 0, update.stderr);
      assert.equal(
        JSON.parse(readFileSync(configPath, "utf8")).experimental_features.msc3575_enabled,
        requested
      );
    }
  } finally {
    rmSync(runDir, { recursive: true, force: true });
  }
});

test("Tuwunel fixture intrinsically advertises simplified Sliding Sync", () => {
  const capabilities = homeserverFixtureCapabilities("tuwunel");

  assert.deepEqual(capabilities, {
    simplifiedSlidingSync: {
      unstableFeature: "org.matrix.simplified_msc3575",
      enabled: true,
      configuration: "intrinsic"
    },
    multiReaderReceipts: {
      supported: true,
      limitation: ""
    }
  });
});

test("obsolete core backend selector is rejected", () => {
  const result = spawnSync(
    process.execPath,
    [
      "scripts/desktop-headless-local-qa.mjs",
      "--check-core-backend-map",
      "--core-backend=probed"
    ],
    {
      cwd: join(import.meta.dirname, "../.."),
      encoding: "utf8"
    }
  );

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--core-backend is obsolete/);
});

test("forced backend environment is rejected", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/desktop-headless-local-qa.mjs", "--list"],
    {
      cwd: join(import.meta.dirname, "../.."),
      encoding: "utf8",
      env: { ...process.env, KOUSHI_QA_FORCE_SYNC_BACKEND: "legacy" }
    }
  );

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /KOUSHI_QA_FORCE_SYNC_BACKEND is obsolete/);
});

test("legacy fallback scenarios are rejected", () => {
  const result = spawnSync(
    process.execPath,
    [
      "scripts/desktop-headless-local-qa.mjs",
      "--run",
      "--server=tuwunel",
      "--core",
      "--scenario=timeline_legacy_fallback"
    ],
    {
      cwd: join(import.meta.dirname, "../.."),
      encoding: "utf8"
    }
  );

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /legacy fallback scenarios are obsolete/);
});

test("supported core QA has one engine-neutral run", () => {
  const runner = readFileSync(join(import.meta.dirname, "../desktop-headless-local-qa.mjs"), "utf8");

  assert.doesNotMatch(runner, /selectedCoreBackendLegs|coreBackendLegConfig|forceBackend|expectSyncBackend/);
  assert.doesNotMatch(runner, /env\.KOUSHI_QA_FORCE_SYNC_BACKEND\s*=/);
  assert.equal((runner.match(/runCoreHeadlessQa\(/g) ?? []).length, 2);
});

test("obsolete core backend values are no longer accepted", () => {
  const result = spawnSync(
    process.execPath,
    [
      "scripts/desktop-headless-local-qa.mjs",
      "--check-core-backend-map",
      "--core-backend=sync-service"
    ],
    {
      cwd: join(import.meta.dirname, "../.."),
      encoding: "utf8"
    }
  );

  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--core-backend is obsolete/);
});

test("server selection keeps individual Sliding Sync fixtures", () => {
  assert.deepEqual(selectedServers("tuwunel"), ["tuwunel"]);
  assert.deepEqual(selectedServers("synapse"), ["synapse"]);
});

test("both selects Tuwunel and Synapse without Conduit", () => {
  assert.deepEqual(selectedServers("both"), ["tuwunel", "synapse"]);
});

test("server selection rejects retired Conduit and compatibility aliases", () => {
  assert.throws(() => selectedServers("conduit"), /--server must be tuwunel, synapse, or both/);
  assert.throws(() => selectedServers("all"), /--server must be tuwunel, synapse, or both/);
  assert.throws(() => selectedServers("matrixorg"), /--server must be tuwunel, synapse, or both/);
});

test("server selection rejects unknown values", () => {
  assert.throws(
    () => selectedServers("unknown"),
    /--server must be tuwunel, synapse, or both/
  );
});

for (const serverKind of ["synapse", "tuwunel"]) {
  test(`startHomeserver (${serverKind}) logs >256 KiB without deadlocking while spawnSync blocks the event loop`, async () => {
    const directory = mkdtempSync(join(tmpdir(), `koushi-log-deadlock-${serverKind}-`));
    const previousPath = process.env.PATH;
    let child;
    try {
      const donePath = join(directory, "done.txt");
      const logPath = join(directory, "homeserver.log");
      const chunkBytes = 256 * 1024;
      const emitLogs = `
const { writeFileSync, writeSync } = require("node:fs");
const outChunk = Buffer.from("S".repeat(${chunkBytes - 1}) + "\\n");
const errChunk = Buffer.from("E".repeat(${chunkBytes - 1}) + "\\n");
function writeAll(fd, buf) {
  let offset = 0;
  while (offset < buf.length) {
    offset += writeSync(fd, buf, offset, buf.length - offset);
  }
}
writeAll(1, outChunk);
writeAll(2, errChunk);
writeFileSync(${JSON.stringify(donePath)}, "ok");
`;
      if (serverKind === "synapse") {
        const docker = join(directory, "docker");
        writeFileSync(
          docker,
          `#!${process.execPath}
if (process.argv[2] === 'info') {
  process.stdout.write('["name=seccomp,profile=builtin","name=rootless"]\\n');
  process.exit(0);
}
if (process.argv[2] === 'build') {
  process.exit(0);
}
if (process.argv[2] === 'container' && process.argv[3] === 'inspect') {
  process.stderr.write('Error response from daemon: No such container\\n');
  process.exit(1);
}
if (process.argv[2] === 'image' && process.argv[3] === 'rm') {
  process.exit(0);
}
if (process.argv[2] === 'run') {
${emitLogs}
}
`
        );
        chmodSync(docker, 0o700);
      } else {
        const tuwunel = join(directory, "tuwunel");
        writeFileSync(tuwunel, `#!${process.execPath}\n${emitLogs}`);
        chmodSync(tuwunel, 0o700);
      }
      process.env.PATH = `${directory}:${previousPath}`;
      child = startHomeserver(
        serverKind,
        join(directory, "config"),
        logPath,
        serverKind === "synapse"
          ? { serverName: "deadlock.localhost", port: 18008, dataDir: join(directory, "data") }
          : {}
      );
      // Mirror desktop-headless-local-qa.mjs calling spawnSync("cargo", ...):
      // while this synchronous child runs, the parent Node event loop cannot
      // drain piped stdout/stderr from the homeserver child.
      const blocker = spawnSync(
        process.execPath,
        [
          "-e",
          `const { existsSync } = require("node:fs");
const deadline = Date.now() + 3000;
while (!existsSync(${JSON.stringify(donePath)})) {
  if (Date.now() >= deadline) process.exit(1);
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 25);
}`
        ],
        { encoding: "utf8", timeout: 5000 }
      );
      assert.equal(
        blocker.status,
        0,
        `${serverKind} homeserver deadlocked on stdout/stderr while spawnSync blocked the Node event loop`
      );
      if (child.exitCode === null) {
        await once(child, "exit");
      }
      assert.equal(child.exitCode, 0);
      const logged = readFileSync(logPath, "utf8");
      assert.ok(
        logged.length >= chunkBytes * 2,
        `expected at least ${chunkBytes * 2} logged bytes, got ${logged.length}`
      );
      assert.ok(logged.includes("S".repeat(64)), "expected stdout output in homeserver log");
      assert.ok(logged.includes("E".repeat(64)), "expected stderr output in homeserver log");
    } finally {
      if (child) {
        if (child.exitCode === null && child.signalCode === null) {
          child.kill("SIGKILL");
          await once(child, "exit");
        }
        await cleanupDockerHomeserver(child);
      }
      process.env.PATH = previousPath;
      rmSync(directory, { recursive: true, force: true });
    }
  });
}

function writeFakeDocker(directory, initialState = {}) {
  const statePath = join(directory, "docker-state.json");
  const logPath = join(directory, "docker-log.ndjson");
  const state = {
    logPath,
    images: {},
    containers: {},
    runBehavior: "exit1",
    containerRemoveDelay: 0,
    ...initialState
  };
  writeFileSync(statePath, JSON.stringify(state));
  const dockerPath = join(directory, "docker");
  const source = `#!${process.execPath}
${String.raw`
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
const statePath = ${JSON.stringify(statePath)};
const logPath = ${JSON.stringify(logPath)};
const args = process.argv.slice(2);
const state = JSON.parse(readFileSync(statePath, "utf8"));
const save = () => writeFileSync(statePath, JSON.stringify(state));
appendFileSync(logPath, JSON.stringify(args) + "\n");
const fail = (message) => {
  process.stderr.write(message + "\n");
  process.exit(1);
};
if (args[0] === "--version") {
  process.stdout.write("Docker version 0.0.0, build fake\n");
  process.exit(0);
}
if (args[0] === "info") {
  if (args.includes("{{json .SecurityOptions}}")) {
    process.stdout.write(JSON.stringify(["name=seccomp,profile=builtin"]) + "\n");
  } else {
    process.stdout.write("fake docker\n");
  }
  process.exit(0);
}
if (args[0] === "image" && args[1] === "ls") {
  const filter = args.find((arg) => arg.startsWith("label="));
  const label = filter ? filter.slice("label=".length) : null;
  const ids = Object.entries(state.images)
    .filter(([, image]) => !label || image.labels.includes(label))
    .map(([id]) => id);
  process.stdout.write(ids.join("\n") + (ids.length ? "\n" : ""));
  process.exit(0);
}
if (args[0] === "image" && args[1] === "inspect") {
  const id = args[args.length - 1];
  const image = state.images[id];
  if (!image) fail("Error response from daemon: No such image: " + id);
  const format = args[args.indexOf("--format") + 1] ?? "";
  if (format.includes("RepoTags")) {
    process.stdout.write(image.created + "\t" + JSON.stringify(image.tags ?? []) + "\n");
  } else {
    process.stdout.write(image.created + "\n");
  }
  process.exit(0);
}
if (args[0] === "image" && args[1] === "rm") {
  if (state.imageRmFailure) fail(state.imageRmFailure);
  const ref = args[args.length - 1];
  const force = args.includes("-f") || args.includes("--force");
  const entry = Object.entries(state.images).find(([id, image]) => id === ref || image.tags.includes(ref));
  if (!entry) fail("Error response from daemon: No such image: " + ref);
  const [id, image] = entry;
  if (id === ref && !force && image.tags.length > 1) {
    fail("Error response from daemon: conflict: unable to delete " + id + " (must be forced) - image is referenced in multiple repositories");
  }
  image.tags = image.tags.filter((tag) => tag !== ref);
  if (id === ref || image.tags.length === 0) delete state.images[id];
  save();
  process.exit(0);
}
if (args[0] === "container" && args[1] === "inspect") {
  const name = args[args.length - 1];
  const container = state.containers[name];
  if (!container) fail("Error response from daemon: No such container: " + name);
  if (container.removeAfterInspections !== undefined) {
    if (container.removeAfterInspections > 0) {
      container.removeAfterInspections -= 1;
      save();
    } else {
      delete state.containers[name];
      save();
      fail("Error response from daemon: No such container: " + name);
    }
  }
  process.stdout.write(name + "\n");
  process.exit(0);
}
if (args[0] === "container" && args[1] === "ls") {
  const filter = args.find((arg) => arg.startsWith("ancestor="));
  const ancestor = filter ? filter.slice("ancestor=".length) : null;
  const names = Object.entries(state.containers)
    .filter(([, container]) => !ancestor || container.imageId === ancestor)
    .map(([name]) => name);
  process.stdout.write(names.join("\n") + (names.length ? "\n" : ""));
  process.exit(0);
}
if (args[0] === "rm") {
  const name = args[args.length - 1];
  const container = state.containers[name];
  if (!container) fail("Error response from daemon: No such container: " + name);
  if (!state.containerNeverRemoved) {
    container.removeAfterInspections = state.containerRemoveDelay ?? 0;
  }
  save();
  process.exit(0);
}
if (args[0] === "stop") process.exit(0);
if (args[0] === "build") {
  const tag = args[args.indexOf("-t") + 1];
  const label = args[args.indexOf("--label") + 1];
  const existing = Object.entries(state.images).find(([, image]) => image.tags.includes(tag));
  const id = existing ? existing[0] : "img" + (Object.keys(state.images).length + 1);
  const image = state.images[id] ?? {
    created: state.buildCreated ?? new Date().toISOString(),
    labels: [],
    tags: []
  };
  if (!image.labels.includes(label)) image.labels.push(label);
  if (!image.tags.includes(tag)) image.tags.push(tag);
  state.images[id] = image;
  save();
  process.stdout.write(id + "\n");
  process.exit(0);
}
if (args[0] === "run") {
  const name = args[args.indexOf("--name") + 1];
  const tag = args[args.length - 1];
  const imageEntry = Object.entries(state.images).find(([, image]) => image.tags.includes(tag));
  state.containers[name] = { imageId: imageEntry ? imageEntry[0] : tag, imageTag: tag };
  save();
  if (state.runBehavior === "exit1") process.exit(1);
  if (state.runBehavior === "stay") {
    process.on("SIGTERM", () => process.exit(0));
    process.on("SIGINT", () => process.exit(0));
    setInterval(() => {}, 1000);
  } else {
    process.exit(0);
  }
} else {
  fail("unexpected fake docker command: " + args.join(" "));
}
`}`;
  writeFileSync(dockerPath, source);
  chmodSync(dockerPath, 0o700);
  return {
    statePath,
    logPath,
    readState: () => JSON.parse(readFileSync(statePath, "utf8")),
    readLog: () =>
      existsSync(logPath)
        ? readFileSync(logPath, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
        : []
  };
}

async function waitUntil(predicate, timeoutMs = 5000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      if (predicate()) return;
    } catch {
      // retry while a child writes its state file
    }
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
  throw new Error("timed out waiting for test condition");
}

function synapseOptions(directory) {
  return {
    serverName: "cleanup.localhost",
    port: 18008,
    dataDir: join(directory, "data")
  };
}

test("docker cleanup failures map to allow-listed kinds without echoing output", () => {
  const cases = [
    ["Error response from daemon: No such container: synthetic", "not_found"],
    ["Error response from daemon: No such image: synthetic", "not_found"],
    ["Error response from daemon: conflict: unable to delete abc (must be forced) - image is being used by running container def", "image_in_use"],
    ["Error response from daemon: conflict: unable to delete abc (must be forced) - image is referenced in multiple repositories", "referenced_multiple_repositories"],
    ["Error response from daemon: conflict: unable to delete abc (must be forced) - image has dependent child images", "dependent_child_images"],
    ["Cannot connect to the Docker daemon at unix:///var/run/docker.sock.", "daemon_unavailable"],
    ["permission denied while trying to connect to the Docker daemon socket", "daemon_unavailable"],
    ["mkdir /var/lib/docker: permission denied", "permission_denied"],
    ["something nobody anticipated /home/someone/private", "unknown"]
  ];
  for (const [output, kind] of cases) {
    assert.equal(dockerCleanupFailureKind(output), kind, output);
  }
  const timeout = new Error("spawnSync docker ETIMEDOUT");
  timeout.code = "ETIMEDOUT";
  assert.equal(dockerCleanupFailureKind("", timeout), "timeout");
  assert.equal(dockerCleanupFailureKind("", new Error("spawn docker ENOENT")), "spawn_failed");
  assert.match(dockerCleanupFailureKind("anything"), /^[a-z_]+$/);
});

test("Synapse cleanup waits for the container to be gone before removing its labelled image tag", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-cleanup-"));
  const previousPath = process.env.PATH;
  t.after(() => {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  });
  const fake = writeFakeDocker(directory, {
    runBehavior: "stay",
    containerRemoveDelay: 1
  });
  process.env.PATH = `${directory}:${previousPath}`;
  let child;
  try {
    child = startHomeserver(
      "synapse",
      join(directory, "config"),
      join(directory, "log"),
      synapseOptions(directory)
    );
    await waitUntil(() => Object.keys(fake.readState().containers).length === 1);
    await stopProcess(child);

    const state = fake.readState();
    assert.deepEqual(state.containers, {});
    assert.deepEqual(state.images, {});
    const log = fake.readLog();
    const build = log.find((args) => args[0] === "build");
    assert.ok(build, "expected a docker build");
    assert.equal(build[build.indexOf("--label") + 1], SYNAPSE_QA_IMAGE_LABEL);
    const tag = build[build.indexOf("-t") + 1];
    assert.ok(tag.startsWith(`${SYNAPSE_QA_IMAGE_REPOSITORY}:`));
    const rmContainerIndex = log.findIndex((args) => args[0] === "rm");
    const imageRmIndex = log.findIndex((args) => args[0] === "image" && args[1] === "rm");
    assert.ok(rmContainerIndex >= 0, "expected container removal");
    assert.ok(imageRmIndex > rmContainerIndex, "image must be removed after the container");
    const inspectionsAfterRm = log
      .slice(rmContainerIndex + 1, imageRmIndex)
      .filter((args) => args[0] === "container" && args[1] === "inspect");
    assert.ok(
      inspectionsAfterRm.length >= 2,
      "cleanup must wait until the container is gone before removing the image"
    );
    assert.deepEqual(log[imageRmIndex], ["image", "rm", tag]);
    assert.ok(!log.some((args) => args.includes("prune")));
  } finally {
    if (child) await cleanupDockerHomeserver(child).catch(() => {});
  }
});

test("Synapse failed run still removes its container and image tag", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-failed-cleanup-"));
  const previousPath = process.env.PATH;
  t.after(() => {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  });
  const fake = writeFakeDocker(directory, { runBehavior: "exit1" });
  process.env.PATH = `${directory}:${previousPath}`;
  let child;
  try {
    child = startHomeserver(
      "synapse",
      join(directory, "config"),
      join(directory, "log"),
      synapseOptions(directory)
    );
    const [status] = await once(child, "exit");
    assert.equal(status, 1);
    await stopProcess(child);

    const state = fake.readState();
    assert.deepEqual(state.containers, {});
    assert.deepEqual(state.images, {});
    const log = fake.readLog();
    const imageRm = log.find((args) => args[0] === "image" && args[1] === "rm");
    assert.ok(imageRm, "expected image removal");
    assert.ok(!imageRm.includes("-f"), "image removal must not force only the tag away");
    assert.ok(!log.some((args) => args.includes("prune")));
  } finally {
    if (child) await cleanupDockerHomeserver(child).catch(() => {});
  }
});

test("Synapse cleanup reports a failed image removal by kind without Docker output", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-rm-failure-"));
  const previousPath = process.env.PATH;
  t.after(() => {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  });
  const fake = writeFakeDocker(directory, {
    runBehavior: "exit1",
    imageRmFailure:
      "Error response from daemon: conflict: unable to delete abc (must be forced) - image is being used by running container private-container-name"
  });
  process.env.PATH = `${directory}:${previousPath}`;
  let child;
  try {
    child = startHomeserver(
      "synapse",
      join(directory, "config"),
      join(directory, "log"),
      synapseOptions(directory)
    );
    await once(child, "exit");
    await assert.rejects(stopProcess(child), (error) => {
      assert.match(error.message, /kind=image_in_use/);
      assert.doesNotMatch(error.message, /private-container-name|conflict|unable to delete/);
      return true;
    });
    assert.deepEqual(fake.readState().containers, {});
  } finally {
    if (child) await cleanupDockerHomeserver(child).catch(() => {});
  }
});

test("Synapse cleanup never removes the image while its container is still present", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-container-stuck-"));
  const previousPath = process.env.PATH;
  t.after(() => {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  });
  const fake = writeFakeDocker(directory, {
    runBehavior: "exit1",
    containerNeverRemoved: true
  });
  process.env.PATH = `${directory}:${previousPath}`;
  let child;
  try {
    child = startHomeserver(
      "synapse",
      join(directory, "config"),
      join(directory, "log"),
      synapseOptions(directory)
    );
    await once(child, "exit");
    await assert.rejects(
      cleanupDockerHomeserver(child, { timeoutMs: 80, pollMs: 10 }),
      /kind=container_not_removed/
    );
    const log = fake.readLog();
    assert.ok(!log.some((args) => args[0] === "image" && args[1] === "rm"));
    assert.ok(!log.some((args) => args.includes("prune")));
    const images = Object.values(fake.readState().images);
    assert.equal(images.length, 1);
    assert.ok(images[0].tags.length > 0, "the image must stay tagged, not unnamed");
  } finally {
    if (child) await cleanupDockerHomeserver(child).catch(() => {});
  }
});

test("stale cleanup removes only labelled images older than a day and unused", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-stale-"));
  const previousPath = process.env.PATH;
  try {
    const now = Date.parse("2026-12-30T00:00:00Z");
    const old = new Date(now - 48 * 60 * 60 * 1000).toISOString();
    const recent = new Date(now - 60 * 60 * 1000).toISOString();
    const fake = writeFakeDocker(directory, {
      images: {
        "sha256:old-unused": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [`${SYNAPSE_QA_IMAGE_REPOSITORY}:old-unused`]
        },
        "sha256:old-used": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [`${SYNAPSE_QA_IMAGE_REPOSITORY}:old-used`]
        },
        "sha256:recent": {
          created: recent,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [`${SYNAPSE_QA_IMAGE_REPOSITORY}:recent`]
        },
        "sha256:unlabelled": {
          created: old,
          labels: [],
          tags: [`${SYNAPSE_QA_IMAGE_REPOSITORY}:legacy`]
        }
      },
      containers: {
        "old-container": {
          imageId: "sha256:old-used",
          imageTag: `${SYNAPSE_QA_IMAGE_REPOSITORY}:old-used`
        }
      }
    });
    process.env.PATH = `${directory}:${previousPath}`;
    cleanupStaleDockerImages({ now, maxAgeMs: 24 * 60 * 60 * 1000 });

    const images = fake.readState().images;
    assert.equal("sha256:old-unused" in images, false);
    assert.equal("sha256:old-used" in images, true);
    assert.equal("sha256:recent" in images, true);
    assert.equal("sha256:unlabelled" in images, true);
    const log = fake.readLog();
    const list = log.find((args) => args[0] === "image" && args[1] === "ls");
    assert.ok(list.includes(`label=${SYNAPSE_QA_IMAGE_LABEL}`));
    const removals = log.filter((args) => args[0] === "image" && args[1] === "rm");
    assert.deepEqual(removals, [["image", "rm", `${SYNAPSE_QA_IMAGE_REPOSITORY}:old-unused`]]);
    assert.ok(!log.some((args) => args.includes("prune")));
  } finally {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  }
});

test("stale cleanup untags multi-tag labelled images one tag at a time without forcing", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-stale-multi-tag-"));
  const previousPath = process.env.PATH;
  try {
    const now = Date.parse("2026-12-30T00:00:00Z");
    const oldMs = now - 48 * 60 * 60 * 1000;
    const old = new Date(oldMs).toISOString();
    const tagA = `${SYNAPSE_QA_IMAGE_REPOSITORY}:111-${oldMs}`;
    const tagB = `${SYNAPSE_QA_IMAGE_REPOSITORY}:222-${oldMs}`;
    const tagC = `${SYNAPSE_QA_IMAGE_REPOSITORY}:333-${oldMs}`;
    const foreignTag = "other-repository:keep";
    const fake = writeFakeDocker(directory, {
      images: {
        "sha256:two-qa-tags": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [tagA, tagB]
        },
        "sha256:mixed-tags": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [tagC, foreignTag]
        }
      }
    });
    process.env.PATH = `${directory}:${previousPath}`;
    cleanupStaleDockerImages({ now, maxAgeMs: 24 * 60 * 60 * 1000 });

    const images = fake.readState().images;
    assert.equal("sha256:two-qa-tags" in images, false);
    assert.deepEqual(images["sha256:mixed-tags"].tags, [foreignTag]);
    const log = fake.readLog();
    const removals = log.filter((args) => args[0] === "image" && args[1] === "rm");
    assert.deepEqual(removals, [
      ["image", "rm", tagA],
      ["image", "rm", tagB],
      ["image", "rm", tagC]
    ]);
    assert.ok(removals.every((args) => !args.includes("-f")), "stale cleanup must never force");
    assert.ok(removals.every((args) => !String(args[2]).startsWith("sha256:")));
    assert.ok(!log.some((args) => args.includes("prune")));
  } finally {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  }
});

test("stale cleanup preserves a cached image with an old Created time and a recent per-run tag", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-stale-cached-"));
  const previousPath = process.env.PATH;
  try {
    const now = Date.parse("2026-12-30T00:00:00Z");
    const old = new Date(now - 48 * 60 * 60 * 1000).toISOString();
    const recentTag = `${SYNAPSE_QA_IMAGE_REPOSITORY}:4321-${now - 60 * 60 * 1000}`;
    const fake = writeFakeDocker(directory, {
      images: {
        "sha256:cached": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [recentTag]
        }
      }
    });
    process.env.PATH = `${directory}:${previousPath}`;
    cleanupStaleDockerImages({ now, maxAgeMs: 24 * 60 * 60 * 1000 });

    const images = fake.readState().images;
    assert.equal("sha256:cached" in images, true);
    assert.deepEqual(images["sha256:cached"].tags, [recentTag]);
    const log = fake.readLog();
    assert.ok(!log.some((args) => args[0] === "image" && args[1] === "rm"));
  } finally {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  }
});

test("stale cleanup removes unnamed labelled images by ID only when old", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-stale-unnamed-"));
  const previousPath = process.env.PATH;
  try {
    const now = Date.parse("2026-12-30T00:00:00Z");
    const old = new Date(now - 48 * 60 * 60 * 1000).toISOString();
    const fake = writeFakeDocker(directory, {
      images: {
        "sha256:unnamed-old": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: ["<none>:<none>"]
        }
      }
    });
    process.env.PATH = `${directory}:${previousPath}`;
    cleanupStaleDockerImages({ now, maxAgeMs: 24 * 60 * 60 * 1000 });

    assert.equal("sha256:unnamed-old" in fake.readState().images, false);
    const log = fake.readLog();
    const removals = log.filter((args) => args[0] === "image" && args[1] === "rm");
    assert.deepEqual(removals, [["image", "rm", "sha256:unnamed-old"]]);
  } finally {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  }
});

test("Synapse startup failure after build removes its image tag and unregisters the owner", (t) => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-startup-failure-"));
  const previousPath = process.env.PATH;
  const beforeSigint = process.listenerCount("SIGINT");
  const beforeSigterm = process.listenerCount("SIGTERM");
  t.after(() => {
    t.mock.restoreAll();
    syncBuiltinESMExports();
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  });
  const fake = writeFakeDocker(directory);
  process.env.PATH = `${directory}:${previousPath}`;
  const realSpawn = childProcess.spawn;
  t.mock.method(childProcess, "spawn", function (command, args, options) {
    if (command === "docker" && args?.[0] === "run") {
      throw new Error("synthetic spawn failure");
    }
    return realSpawn.call(this, command, args, options);
  });
  syncBuiltinESMExports();

  assert.throws(
    () =>
      startHomeserver(
        "synapse",
        join(directory, "config"),
        join(directory, "log"),
        synapseOptions(directory)
      ),
    /synthetic spawn failure/
  );
  assert.deepEqual(fake.readState().images, {});
  assert.equal(process.listenerCount("SIGINT"), beforeSigint);
  assert.equal(process.listenerCount("SIGTERM"), beforeSigterm);
});

test("stale cleanup reports failed removals by kind without Docker output", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-synapse-stale-failure-"));
  const previousPath = process.env.PATH;
  try {
    const now = Date.parse("2026-12-30T00:00:00Z");
    const old = new Date(now - 48 * 60 * 60 * 1000).toISOString();
    const fake = writeFakeDocker(directory, {
      images: {
        "sha256:old": {
          created: old,
          labels: [SYNAPSE_QA_IMAGE_LABEL],
          tags: [`${SYNAPSE_QA_IMAGE_REPOSITORY}:old`]
        }
      },
      imageRmFailure: "permission denied: /home/someone/private"
    });
    process.env.PATH = `${directory}:${previousPath}`;
    assert.throws(
      () => cleanupStaleDockerImages({ now, maxAgeMs: 24 * 60 * 60 * 1000 }),
      (error) => {
        assert.match(error.message, /kind=permission_denied/);
        assert.doesNotMatch(error.message, /\/home\/someone\/private/);
        return true;
      }
    );
    assert.equal("sha256:old" in fake.readState().images, true);
  } finally {
    process.env.PATH = previousPath;
    rmSync(directory, { recursive: true, force: true });
  }
});

for (const [signal, expectedExitCode] of [["SIGINT", 130], ["SIGTERM", 143]]) {
  test(`Synapse interrupted by ${signal} removes its container and image tag`, async (t) => {
    const directory = mkdtempSync(join(tmpdir(), `koushi-synapse-${signal}-`));
    t.after(() => {
      rmSync(directory, { recursive: true, force: true });
    });
    const fake = writeFakeDocker(directory, { runBehavior: "stay" });
    const readyPath = join(directory, "ready.txt");
    const moduleUrl = pathToFileURL(join(import.meta.dirname, "local-homeserver-qa.mjs")).href;
    const driverPath = join(directory, "driver.mjs");
    writeFileSync(
      driverPath,
      `import { writeFileSync } from "node:fs";
import { startHomeserver } from ${JSON.stringify(moduleUrl)};
const child = startHomeserver("synapse", ${JSON.stringify(join(directory, "config"))}, ${JSON.stringify(join(directory, "log"))}, ${JSON.stringify(synapseOptions(directory))});
writeFileSync(${JSON.stringify(readyPath)}, String(child.pid));
setInterval(() => {}, 1000);
`
    );
    const driver = spawn(process.execPath, [driverPath], {
      cwd: directory,
      env: { ...process.env, PATH: `${directory}:${process.env.PATH}` },
      stdio: ["ignore", "pipe", "pipe"]
    });
    t.after(() => {
      if (driver.exitCode === null && driver.signalCode === null) {
        driver.kill("SIGKILL");
      }
    });
    await waitUntil(() => existsSync(readyPath));
    await waitUntil(() => Object.keys(fake.readState().containers).length === 1);
    driver.kill(signal);
    const [code, exitSignal] = await once(driver, "exit");
    assert.equal(exitSignal, null);
    assert.equal(code, expectedExitCode);

    const state = fake.readState();
    assert.deepEqual(state.containers, {});
    assert.deepEqual(state.images, {});
    const log = fake.readLog();
    const rmContainerIndex = log.findIndex((args) => args[0] === "rm");
    const imageRmIndex = log.findIndex((args) => args[0] === "image" && args[1] === "rm");
    assert.ok(rmContainerIndex >= 0, "expected container removal on signal");
    assert.ok(imageRmIndex > rmContainerIndex, "image must be removed after the container");
    assert.deepEqual(log[imageRmIndex].slice(0, 2), ["image", "rm"]);
    assert.ok(!log[imageRmIndex].includes("-f"));
    assert.ok(!log.some((args) => args.includes("prune")));
  });
}
