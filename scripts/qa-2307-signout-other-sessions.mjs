#!/usr/bin/env node
// Live-Tuwunel verification harness for issue #2307 item 4
// (AccountCommand::SignOutOtherSessions against a live local Tuwunel instance).
//
// Starts a disposable local Tuwunel binary behind a wire-recording HTTP reverse
// proxy (redacting all bearer tokens and credential JSON fields before record),
// registers disposable throwaway users with runtime-generated passwords, runs
// the Rust CoreRuntime verification test in `crates/koushi-qa`, and probes
// passwordless `/delete_devices` UIAA behavior on the same live Tuwunel.
//
// Usage:
//   node scripts/qa-2307-signout-other-sessions.mjs [--output <path>]

import { createHash, randomBytes } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync
} from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  checkInstalledHomeserver,
  freePort,
  minimalEnvironment,
  registerUser,
  startHomeserver,
  stopProcess,
  tuwunelConfig,
  waitForHomeserver
} from "./lib/local-homeserver-qa.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const REDACTED_JSON_KEYS = new Set([
  "password",
  "access_token",
  "refresh_token",
  "login_token",
  "token"
]);

const RECORDED_PATH_PREFIXES = [
  "/.well-known/matrix/client",
  "/_matrix/client/v1/auth_metadata",
  "/_matrix/client/v3/login",
  "/_matrix/client/v1/login/get_token",
  "/_matrix/client/v3/devices",
  "/_matrix/client/v3/delete_devices",
  "/_matrix/client/v3/account/whoami"
];

function optionValue(flag) {
  const index = process.argv.indexOf(flag);
  if (index === -1 || index + 1 >= process.argv.length) return null;
  return process.argv[index + 1];
}

function randomSecret() {
  return `qa-${randomBytes(16).toString("hex")}`;
}

function redactJsonValue(value) {
  if (Array.isArray(value)) {
    return value.map(redactJsonValue);
  }
  if (value && typeof value === "object") {
    const out = {};
    for (const [key, entry] of Object.entries(value)) {
      out[key] = REDACTED_JSON_KEYS.has(key) ? "<REDACTED>" : redactJsonValue(entry);
    }
    return out;
  }
  return value;
}

function tryParseRedactedJson(buffer) {
  const text = buffer.toString("utf8").trim();
  if (!text) return null;
  try {
    return redactJsonValue(JSON.parse(text));
  } catch {
    return text.slice(0, 512);
  }
}

function redactHeaders(headers) {
  const out = {};
  for (const [key, value] of Object.entries(headers)) {
    const lower = key.toLowerCase();
    if (lower === "authorization") {
      out[lower] = "Bearer <REDACTED>";
    } else if (
      lower === "content-type" ||
      lower === "host" ||
      lower === "user-agent" ||
      lower === "accept"
    ) {
      out[lower] = Array.isArray(value) ? value.join(", ") : String(value);
    }
  }
  return out;
}

function shouldRecordPath(pathname, statusCode) {
  if (statusCode === 401) return true;
  return RECORDED_PATH_PREFIXES.some(
    (prefix) => pathname === prefix || pathname.startsWith(`${prefix}/`)
  );
}

function readStreamBuffer(stream) {
  return new Promise((resolvePromise, rejectPromise) => {
    const chunks = [];
    stream.on("data", (chunk) => chunks.push(chunk));
    stream.on("end", () => resolvePromise(Buffer.concat(chunks)));
    stream.on("error", rejectPromise);
  });
}

function startWireRecordingProxy({ upstreamPort, proxyPort }) {
  const records = [];
  let phase = "startup";

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", `http://127.0.0.1:${proxyPort}`);
    if (url.pathname.startsWith("/__qa_marker/")) {
      phase = decodeURIComponent(url.pathname.slice("/__qa_marker/".length));
      res.writeHead(204);
      res.end();
      return;
    }

    const reqBody = await readStreamBuffer(req);
    const forwardHeaders = { ...req.headers, host: `127.0.0.1:${upstreamPort}` };
    delete forwardHeaders["content-length"];

    const upstreamReq = http.request(
      {
        hostname: "127.0.0.1",
        port: upstreamPort,
        method: req.method,
        path: req.url,
        headers: {
          ...forwardHeaders,
          connection: "close",
          ...(reqBody.length > 0 ? { "content-length": String(reqBody.length) } : {})
        }
      },
      async (upstreamRes) => {
        const resBody = await readStreamBuffer(upstreamRes);
        const statusCode = upstreamRes.statusCode ?? 502;
        if (shouldRecordPath(url.pathname, statusCode)) {
          records.push({
            timestamp: new Date().toISOString(),
            phase,
            method: req.method,
            path: url.pathname + url.search,
            request_headers: redactHeaders(req.headers),
            request_body: tryParseRedactedJson(reqBody),
            status: statusCode,
            response_body: tryParseRedactedJson(resBody)
          });
        }
        const responseHeaders = { ...upstreamRes.headers };
        delete responseHeaders["transfer-encoding"];
        responseHeaders["content-length"] = String(resBody.length);
        responseHeaders["connection"] = "close";
        if (!res.writableEnded) {
          res.writeHead(statusCode, responseHeaders);
          res.end(resBody);
        }
      }
    );

    res.on("close", () => {
      if (!res.writableEnded) {
        upstreamReq.destroy();
      }
    });
    upstreamReq.on("error", (error) => {
      if (!res.writableEnded) {
        res.writeHead(502, { "content-type": "application/json", connection: "close" });
        res.end(JSON.stringify({ errcode: "M_UNKNOWN", error: error.message }));
      }
    });
    if (reqBody.length > 0) upstreamReq.write(reqBody);
    upstreamReq.end();
  });

  return new Promise((resolvePromise, rejectPromise) => {
    server.once("error", rejectPromise);
    server.listen(proxyPort, "127.0.0.1", () => {
      resolvePromise({
        server,
        records,
        setPhase(nextPhase) {
          phase = nextPhase;
        },
        close() {
          server.closeAllConnections?.();
          return new Promise((done) => server.close(() => done()));
        }
      });
    });
  });
}

function resolveCargoEnv() {
  const env = minimalEnvironment();
  const cargoBin = join(process.env.HOME ?? "", ".cargo", "bin");
  if (cargoBin && existsSync(cargoBin) && !(env.PATH ?? "").split(":").includes(cargoBin)) {
    env.PATH = `${cargoBin}:${env.PATH ?? ""}`;
  }
  env.CARGO_BUILD_JOBS = process.env.CARGO_BUILD_JOBS ?? "8";
  env.RUST_TEST_THREADS = process.env.RUST_TEST_THREADS ?? "4";
  return env;
}

function tuwunelBinaryMetadata() {
  const versionRun = spawnSync("tuwunel", ["--version"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment()
  });
  const whichRun = spawnSync("which", ["tuwunel"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: minimalEnvironment()
  });
  const binaryPath = whichRun.stdout.trim();
  const sha256 = binaryPath && existsSync(binaryPath)
    ? createHash("sha256").update(readFileSync(binaryPath)).digest("hex")
    : null;
  return {
    version_output: versionRun.stdout.trim(),
    binary_sha256: sha256
  };
}

function sanitizeTuwunelLogs(rawLog, runDir) {
  return rawLog
    .split("\n")
    .map((line) =>
      line
        .replace(/\u001b\[[0-9;]*m/g, "")
        .replaceAll(runDir, "<RUN_DIR>")
    )
    .filter(Boolean);
}

async function run() {
  checkInstalledHomeserver("tuwunel");
  const binaryMeta = tuwunelBinaryMetadata();

  const runDir = mkdtempSync(join(tmpdir(), "koushi-qa-2307-"));
  const dataDir = join(runDir, "tuwunel-data");
  const configPath = join(runDir, "tuwunel.toml");
  const logPath = join(runDir, "tuwunel.log");
  const reportPath = join(runDir, "rust-report.json");
  mkdirSync(dataDir, { recursive: true });

  let homeserverChild = null;
  let proxy = null;

  try {
    const tuwunelPort = await freePort();
    const proxyPort = await freePort();
    const serverName = `localhost:${tuwunelPort}`;
    const tuwunelUrl = `http://127.0.0.1:${tuwunelPort}`;
    const proxyUrl = `http://127.0.0.1:${proxyPort}`;

    const configText = tuwunelConfig({ serverName, port: tuwunelPort, dataDir });
    writeFileSync(configPath, configText);

    homeserverChild = startHomeserver("tuwunel", configPath, logPath);
    await waitForHomeserver(tuwunelUrl, homeserverChild, 30000, logPath);

    const versionsResponse = await fetch(`${tuwunelUrl}/_matrix/client/versions`);
    const versionsJson = await versionsResponse.json();
    const loginFlowsResponse = await fetch(`${tuwunelUrl}/_matrix/client/v3/login`);
    const loginFlowsJson = await loginFlowsResponse.json();

    proxy = await startWireRecordingProxy({ upstreamPort: tuwunelPort, proxyPort });

    // Register three disposable throwaway users with runtime-generated passwords.
    const pwUser = "qa_2307_pw";
    const pwPass = randomSecret();
    const uiaUser = "qa_2307_uia";
    const uiaPass = randomSecret();
    const tokUser = "qa_2307_tok";
    const tokPass = randomSecret();

    await registerUser(tuwunelUrl, pwUser, pwPass);
    await registerUser(tuwunelUrl, uiaUser, uiaPass);
    await registerUser(tuwunelUrl, tokUser, tokPass);

    // Run the real Rust CoreRuntime verification test through the wire proxy.
    const cargoEnv = {
      ...resolveCargoEnv(),
      KOUSHI_2307_HOMESERVER: proxyUrl,
      KOUSHI_2307_MARKER_URL: proxyUrl,
      KOUSHI_2307_REPORT_PATH: reportPath,
      KOUSHI_2307_PW_USER: pwUser,
      KOUSHI_2307_PW_PASSWORD: pwPass,
      KOUSHI_2307_UIA_USER: uiaUser,
      KOUSHI_2307_UIA_PASSWORD: uiaPass,
      KOUSHI_2307_TOK_USER: tokUser,
      KOUSHI_2307_TOK_PASSWORD: tokPass
    };

    const cargoArgs = [
      "test",
      "-p",
      "koushi-qa",
      "--features",
      "qa-bin",
      "--test",
      "issue_2307_signout_other_sessions",
      "--",
      "--ignored",
      "--nocapture"
    ];
    const cargoStatus = await new Promise((resolvePromise, rejectPromise) => {
      const child = spawn("cargo", cargoArgs, {
        cwd: repoRoot,
        env: cargoEnv,
        stdio: "inherit"
      });
      child.once("error", rejectPromise);
      child.once("exit", (code, signal) => {
        if (signal) {
          rejectPromise(new Error(`cargo test terminated by signal ${signal}`));
        } else {
          resolvePromise(code ?? 1);
        }
      });
    });
    if (cargoStatus !== 0) {
      throw new Error(`cargo test failed with exit code ${cargoStatus}`);
    }

    const rustReport = JSON.parse(readFileSync(reportPath, "utf8"));

    // Scenario 4 (direct server probe): passwordless account registered without
    // a password calling POST /_matrix/client/v3/delete_devices on live Tuwunel.
    proxy.setPhase("scenario_4_passwordless_account_probe");
    const regNoPwRes = await fetch(`${tuwunelUrl}/_matrix/client/v3/register`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        username: "qa_2307_nopw",
        inhibit_login: false,
        auth: { type: "m.login.dummy" }
      })
    });
    const regNoPwJson = await regNoPwRes.json();
    const delNoPwRes = await fetch(`${proxyUrl}/_matrix/client/v3/delete_devices`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${regNoPwJson.access_token}`,
        "content-type": "application/json"
      },
      body: JSON.stringify({ devices: ["SYNTHETIC_OTHER"] })
    });
    const delNoPwJson = await delNoPwRes.json();

    const tuwunelLogs = sanitizeTuwunelLogs(readFileSync(logPath, "utf8"), runDir);

    const summary = {
      tuwunel: {
        ...binaryMeta,
        server_metadata: versionsJson["net.zemos.msc4383.server"] ?? null,
        login_flows: loginFlowsJson.flows ?? [],
        command_line: "tuwunel --config <RUN_DIR>/tuwunel.toml",
        config_template: configText
          .replaceAll(dataDir, "<RUN_DIR>/tuwunel-data")
          .replaceAll(String(tuwunelPort), "<PORT>")
      },
      core_runtime_report: rustReport,
      passwordless_account_probe: {
        user_id: regNoPwJson.user_id,
        device_id: regNoPwJson.device_id,
        delete_devices_status: delNoPwRes.status,
        delete_devices_body: delNoPwJson
      },
      wire_trace: proxy.records,
      tuwunel_log_lines: tuwunelLogs
    };

    const outputPath = optionValue("--output");
    const serialized = `${JSON.stringify(summary, null, 2)}\n`;
    if (outputPath) {
      writeFileSync(resolve(outputPath), serialized);
      console.log(`qa-2307-signout-other-sessions: wrote report to ${outputPath}`);
    } else {
      process.stdout.write(serialized);
    }
  } finally {
    if (proxy) await proxy.close();
    if (homeserverChild) await stopProcess(homeserverChild);
    rmSync(runDir, { recursive: true, force: true });
  }
}

run().catch((error) => {
  console.error(`qa-2307-signout-other-sessions failed: ${error.message}`);
  process.exit(1);
});
