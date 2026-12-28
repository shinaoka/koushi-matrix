#!/usr/bin/env node

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { failureStage, resultLine, skipLine } from "./headless-qa-lane.mjs";
import {
  AGGREGATE_TIMEOUT_MS,
  NIGHTLY_SCENARIOS,
  SCENARIO_TIMEOUT_MS,
  coreRequiredScenarios,
  headlessStageTimeoutMs,
  laneCoverageViolations,
  registeredScenarios,
  scenarioCoverage,
  scenarioPlan,
  sdkSkippedScenarios
} from "./lib/headless-qa-lanes.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const registryPath = join(
  repoRoot,
  "crates/koushi-qa/src/bin/headless_core_qa/registry.rs"
);
const runnerPath = join(repoRoot, "scripts/desktop-headless-local-qa.mjs");

test("Core stages (including reply) get four minutes without extending cheap stages", () => {
  assert.equal(headlessStageTimeoutMs("core"), 240000);
  assert.equal(headlessStageTimeoutMs("sdk"), 90000);
  assert.equal(headlessStageTimeoutMs("startup"), 90000);
});

test("explicit timeout strings override every stage, even below the defaults", () => {
  for (const override of ["1000", "90000", "240000", "600000"]) {
    for (const stage of ["startup", "sdk", "core"]) {
      assert.equal(headlessStageTimeoutMs(stage, override), Number(override));
    }
  }
});

const registryFixture = `
impl QaScenario {
    pub(super) fn from_env_value(value: &str) -> Result<Self, String> {
        match value {
            "all" => Ok(Self::All),
            "safety" => Ok(Self::Safety),
            "gate_no_proof" => Ok(Self::GateNoProof),
            "fresh_scenario" => Ok(Self::FreshScenario),
            other => Err(format!("got {other}")),
        }
    }

    pub(super) fn coverage(self) -> QaCoverage {
        match self {
            Self::All => QaCoverage::SdkSuite,
            Self::Safety => QaCoverage::SdkSuite,
            Self::GateNoProof => QaCoverage::SdkSuiteRequiringCore,
            Self::FreshScenario => QaCoverage::CoreOnly,
        }
    }

    pub(super) fn should_run_stage(self, stage: QaStage) -> bool {
        "not_a_scenario" => Ok(Self::Nope),
    }
}
`;

const lanes = {
  coveredByAll: ["safety"],
  prCi: ["gate_no_proof"],
  nightly: [],
  excluded: {},
  serverExcluded: {}
};

test("parses only from_env_value scenario arms and skips all", () => {
  assert.deepEqual(registeredScenarios(registryFixture), [
    "safety",
    "gate_no_proof",
    "fresh_scenario"
  ]);
});

test("a registered scenario outside every lane is reported", () => {
  assert.deepEqual(laneCoverageViolations(registeredScenarios(registryFixture), lanes), [
    "scenario is in no QA lane and has no exclusion reason: fresh_scenario"
  ]);
});

test("a nightly entry or a reasoned exclusion covers the scenario", () => {
  const registered = registeredScenarios(registryFixture);
  assert.deepEqual(
    laneCoverageViolations(registered, { ...lanes, nightly: ["fresh_scenario"] }),
    []
  );
  assert.deepEqual(
    laneCoverageViolations(registered, {
      ...lanes,
      excluded: { fresh_scenario: "needs a 30 minute soak" }
    }),
    []
  );
});

test("empty exclusion reasons, stale names, and duplicates are rejected", () => {
  const registered = registeredScenarios(registryFixture);
  assert.deepEqual(
    laneCoverageViolations(registered, {
      ...lanes,
      nightly: ["retired_scenario", "safety", "safety"],
      excluded: { fresh_scenario: " " }
    }),    [
      "nightly lists unregistered scenario: retired_scenario",
      "nightly lists a scenario twice",
      "excluded scenario has no reason: fresh_scenario"
    ]
  );
});

test("an automated scenario cannot also be excluded", () => {
  const registered = registeredScenarios(registryFixture);
  assert.deepEqual(
    laneCoverageViolations(registered, {
      ...lanes,
      nightly: ["fresh_scenario"],
      excluded: { safety: "duplicate" }
    }),
    ["scenario is both automated and excluded: safety"]
  );
});

test("the repository registry is fully covered", () => {
  const source = readFileSync(registryPath, "utf8");
  const registered = registeredScenarios(source);
  assert.ok(registered.includes("gate_no_proof"));
  assert.deepEqual(laneCoverageViolations(registered), []);
});

// #2245: `QaScenario::coverage` now drives the local QA runner's fixed-SDK skip
// and its `--core` admission guards. These two lists are the behaviour the
// runner hand-maintained at d811e7e0e (the skip chain in `runForServer` and one
// `if` per guarded name in `run`), so deriving them may not change which stage
// runs for any accepted name. Moving a scenario between the classes changes QA
// behaviour and has to change this test, `registry_tests.rs`, and
// `docs/agents/qa-lanes.md` together.
const SDK_SKIPPED_AT_D811E7E0E = [
  "timeline_stress",
  "thread_room_read",
  "history_key_recovery_window",
  "scroll_back_cached_history",
  "inactive_room_history",
  "notification_delivery",
  "avatar_demand",
  "account_notifications",
  "user_verification",
  "saved_messages",
  "image_packs",
  "polls",
  "gif_picker",
  "search_indexing_policy"
];
const CORE_REQUIRED_AT_D811E7E0E = [
  "timeline_stress",
  "thread_room_read",
  "redact_edit_convergence",
  "search_crawler_catchup",
  "read_state_convergence",
  "hidden_state_acl",
  "thread_late_joiner",
  "thread_receipt_fresh_session",
  "history_key_recovery_window",
  "scroll_back_cached_history",
  "inactive_room_history",
  "notification_delivery",
  "mcp_message_actions",
  "cached_read_before_first_sync",
  "avatar_demand",
  "account_notifications",
  "user_verification",
  "saved_messages",
  "image_packs",
  "polls",
  "gif_picker",
  "search_indexing_policy"
];

const sorted = (names) => [...names].sort();

test("the runner's SDK skip and --core guards are the registry coverage table", () => {
  const source = readFileSync(registryPath, "utf8");
  assert.deepEqual(sorted(sdkSkippedScenarios(source)), sorted(SDK_SKIPPED_AT_D811E7E0E));
  assert.deepEqual(sorted(coreRequiredScenarios(source)), sorted(CORE_REQUIRED_AT_D811E7E0E));

  // A skipped fixed SDK stage is never admitted without the Core stage either:
  // that combination would leave the name with no coverage at all.
  const coreRequired = new Set(coreRequiredScenarios(source));
  for (const scenario of sdkSkippedScenarios(source)) {
    assert.ok(coreRequired.has(scenario), `${scenario} requires --core`);
  }
  // Every registered scenario is classified, and `all` stays admitted as-is.
  const coverage = scenarioCoverage(source);
  assert.deepEqual(sorted(coverage.keys()), sorted(registeredScenarios(source)));
  assert.equal(coverage.has("all"), false);
});

test("the runner derives its --list, usage text, and admission from the registry", () => {
  const registered = registeredScenarios(readFileSync(registryPath, "utf8"));
  const run = (args) =>
    spawnSync(process.execPath, [runnerPath, ...args], { encoding: "utf8" });

  const listed = run(["--list"])
    .stdout.split("\n")
    .map((line) => /^scenario ([a-z0-9_]+)$/.exec(line.trim())?.[1])
    .filter((name) => name !== undefined);
  assert.deepEqual(sorted(listed), sorted(registered));

  const usage = run([]).stdout;
  const usageList = /--scenario=([^ \]]+)/.exec(usage)?.[1] ?? "";
  const advertised = usageList.split("[")[0].split("|").filter((name) => name !== "all");
  assert.deepEqual(sorted(advertised), sorted(registered));

  // The `--cargo-profile=bogus` sentinel is rejected after all scenario
  // admission, so reaching it proves the name was admitted, and the whole check
  // runs without a homeserver, toolchain, or network.
  const admitted = run(["--run", "--scenario=safety", "--cargo-profile=bogus"]);
  assert.equal(admitted.status, 1);
  assert.match(admitted.stderr, /--cargo-profile must be dev, ci, or release/);
  assert.doesNotMatch(admitted.stderr, /requires --core/);

  // A core-only name must fail at admission, before a homeserver is started and
  // before the fixed SDK suite can pass in its place (#2079, #2245).
  for (const scenario of sdkSkippedScenarios(readFileSync(registryPath, "utf8"))) {
    const rejected = run(["--run", `--scenario=${scenario}`]);
    assert.equal(rejected.status, 1, `${scenario} was accepted without --core`);
    assert.match(
      rejected.stderr,
      new RegExp(`--scenario=${scenario} requires --core because it validates Core state`)
    );
    assert.doesNotMatch(rejected.stderr, /headless SDK QA skipped/);
  }
});

test("a registered scenario the coverage table omits fails instead of defaulting", () => {
  const unclassified = registryFixture.replace(
    "            Self::FreshScenario => QaCoverage::CoreOnly,\n",
    ""
  );
  assert.throws(
    () => scenarioCoverage(unclassified),
    /QaScenario::coverage classifies no role for fresh_scenario/
  );
});

test("an unknown coverage role is rejected", () => {
  const unknown = registryFixture.replace(
    "Self::FreshScenario => QaCoverage::CoreOnly",
    "Self::FreshScenario => QaCoverage::Coreish"
  );
  assert.throws(() => scenarioCoverage(unknown), /unknown QaCoverage role Coreish/);
});

test("the coverage table drives the derived lists", () => {
  assert.deepEqual(sdkSkippedScenarios(registryFixture), ["fresh_scenario"]);
  assert.deepEqual(coreRequiredScenarios(registryFixture), [
    "gate_no_proof",
    "fresh_scenario"
  ]);
});

test("a server exclusion is explicit and leaves the other server's lane intact", () => {
  const scenario = "thread_receipt_fresh_session";
  assert.ok(NIGHTLY_SCENARIOS.includes(scenario));

  const tuwunel = scenarioPlan(NIGHTLY_SCENARIOS, "tuwunel");
  assert.deepEqual(tuwunel.skipped.map(({ scenario: name }) => name), [scenario]);
  assert.match(tuwunel.skipped[0].reason, /Tuwunel 2\.0\.0/);
  assert.match(tuwunel.skipped[0].reason, /MSC4102/);
  assert.match(tuwunel.skipped[0].reason, /#1715/);
  assert.ok(!tuwunel.run.includes(scenario));

  const synapse = scenarioPlan(NIGHTLY_SCENARIOS, "synapse");
  assert.deepEqual(synapse.skipped, []);
  assert.ok(synapse.run.includes(scenario));
});

test("server exclusions must name a known server, a nightly scenario, and a reason", () => {
  const registered = registeredScenarios(registryFixture);
  assert.deepEqual(
    laneCoverageViolations(registered, {
      ...lanes,
      nightly: ["fresh_scenario"],
      serverExcluded: {
        tuwunel: { fresh_scenario: " " },
        elsewhere: { fresh_scenario: "reason" }
      }
    }),
    [
      "tuwunel exclusion has no reason: fresh_scenario",
      "server exclusion names unknown server: elsewhere"
    ]
  );
});

test("failure stage is the first clause of the last core QA failure line", () => {
  assert.equal(
    failureStage(
      "[koushi] noise\nHeadless core QA failed: gate negative primary trust loss: timed out; phase=x\n"
    ),
    "gate negative primary trust loss"
  );
  assert.equal(failureStage("Headless core QA failed: no-proof rejection timed out\n"), "no-proof rejection timed out");
  assert.equal(failureStage("no failure line\n"), "unknown");
  // Measured counters must not change the dedupe signature between runs.
  assert.equal(
    failureStage(
      "Headless core QA failed: avatar connection wait timed out held=1 closed=0 media_http_requests=33\n"
    ),
    "avatar connection wait timed out"
  );
  assert.equal(
    failureStage("Headless core QA failed: avatar model timed out observed_total=1 media_http_requests=0\n"),
    "avatar model timed out"
  );
});

// The failure line carries the stage so the CI console shows where the run
// broke; a passing line keeps its existing shape.
test("lane result line adds the stage only on failure", () => {
  assert.equal(
    resultLine({ scenario: "safety", server: "tuwunel", status: 0, seconds: 12 }),
    "headless-qa-lane: safety on tuwunel EXIT=0 (12s)"
  );
  assert.equal(
    resultLine({
      scenario: "safety",
      server: "tuwunel",
      status: 1,
      seconds: 297,
      stage: "gate negative primary trust loss"
    }),
    "headless-qa-lane: safety on tuwunel EXIT=1 (297s) stage=gate negative primary trust loss"
  );
  assert.equal(
    resultLine({ scenario: "safety", server: "synapse", status: 1, seconds: 3, stage: "unknown" }),
    "headless-qa-lane: safety on synapse EXIT=1 (3s) stage=unknown"
  );
});

// A skip is loud enough to be noticed in the lane log and names both the
// scenario and the reason, so it cannot pass for a silent drop.
test("a server exclusion prints the scenario and its reason", () => {
  assert.equal(
    skipLine({
      scenario: "thread_receipt_fresh_session",
      server: "tuwunel",
      reason: "Tuwunel receipt packing"
    }),
    "headless-qa-lane: thread_receipt_fresh_session on tuwunel SKIPPED " +
      "(server exclusion): Tuwunel receipt packing"
  );
});

// #1191: an outer-deadline timeout keeps a stable per-scenario signature, with
// the validated progress coordinate after the first clause.
test("outer timeout failure line keeps a scenario stage", () => {
  assert.equal(
    failureStage(
      "Headless core QA failed: timeout timeline_stress: last=timeline_stress_batches=ok\n"
    ),
    "timeout timeline_stress"
  );
  assert.equal(
    failureStage("Headless core QA failed: timeout timeline_stress: progress=none\n"),
    "timeout timeline_stress"
  );
});

// #2274: a non-zero exit writes a validated coordinate after the same stage
// clause, so the lane gets the child's stage instead of `unknown`.
test("failed-scenario coordinate keeps the child's stage", () => {
  assert.equal(
    failureStage(
      "Headless core QA failed: history recovery crash replay: " +
        "scenario=history_key_recovery_window " +
        "expected=history_recovery_policy_race_guard=ok " +
        "observed=history_recovery_crash_replay=ok\n"
    ),
    "history recovery crash replay"
  );
});

test("nightly aggregate workflow prebuilds QA binaries before its AGGREGATE_TIMEOUT_MS stage", () => {
  assert.ok(AGGREGATE_TIMEOUT_MS > SCENARIO_TIMEOUT_MS);
  const workflow = readFileSync(join(repoRoot, ".github/workflows/nightly-qa.yml"), "utf8");
  const aggregateStart = workflow.indexOf("\n  aggregate:\n");
  const focusedStart = workflow.indexOf("\n  focused:\n");
  assert.ok(aggregateStart >= 0 && focusedStart > aggregateStart);
  const aggregateJob = workflow.slice(aggregateStart, focusedStart);
  const buildStep = aggregateJob.indexOf("Build aggregate QA binaries");
  const runStep = aggregateJob.indexOf("Aggregate headless lane (Core, every scenario)");
  assert.ok(buildStep >= 0 && runStep > buildStep, "prebuild step must precede aggregate QA run");
  assert.match(
    aggregateJob,
    new RegExp(`--scenario=all[\\s\\S]*?--timeout-ms=${AGGREGATE_TIMEOUT_MS}\\b`)
  );
  assert.doesNotMatch(aggregateJob, /--timeout-ms=600000\b/);
});
