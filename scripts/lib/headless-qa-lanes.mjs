// Single source for which automated lane runs each headless Core QA scenario.
// `scripts/check-headless-qa-lanes.mjs` fails when a scenario registered in
// `registry.rs` is in none of these lists, so a new scenario cannot be
// orphaned outside every lane again.

// Scenarios whose stages `--scenario=all` already runs (nightly aggregate).
export const COVERED_BY_ALL = Object.freeze([
  "safety",
  "login_sync",
  "session_status",
  "credential_health",
  "native_attention",
  "e2ee_trust",
  "invites_dm",
  "room_space",
  "directory",
  "room_management",
  "room_people_projection",
  "timeline",
  "activity",
  "composer",
  "reply",
  "media",
  "live_signals",
  "thread",
  "edit_redact_search",
  "redact_edit_convergence",
  "search_crawler",
  "room_history_export",
  "scheduled_send",
  "send_queue",
  "restore_cleanup",
  "link_preview"
]);

// Short focused scenarios run on every PR (core-invites job, both servers).
export const PR_CI_SCENARIOS = Object.freeze(["invites_dm", "gate_no_proof"]);

// Focused scenarios outside `all` that run nightly, one run per scenario, so
// one failure does not hide the others. `all` runs in its own nightly job.
export const NIGHTLY_SCENARIOS = Object.freeze([
  "history_key_recovery_window",
  "gate_negative",
  "gate_restore",
  "device_cleanup",
  "e2ee_login_store",
  "timeline_reconnect",
  "timeline_stress",
  "avatar_demand",
  "read_state_convergence",
  "cached_read_before_first_sync",
  "hidden_state_acl",
  "search_crawler_catchup",
  "search_indexing_policy",
  "thread_room_read",
  "thread_late_joiner",
  "thread_receipt_fresh_session",
  "account_notifications",
  "user_verification",
  "idle_sync_gap_inspection",
  "scroll_back_cached_history",
  "inactive_room_history",
  "notification_delivery",
  "mcp_message_actions",
  "saved_messages",
  "image_packs",
  "polls",
  "gif_picker"
]);

// Registered scenarios deliberately in no automated lane, with the reason.
export const EXCLUDED_SCENARIOS = Object.freeze({});

// Nightly scenarios a named server cannot satisfy, each with the reason and the
// condition that lifts the skip. The scenario stays in NIGHTLY_SCENARIOS, so
// every other server's lane is unchanged. `scripts/headless-qa-lane.mjs` prints
// an explicit `SKIPPED (server exclusion)` line naming the scenario and the
// reason, and `scripts/nightly-qa-record-passes.mjs` does not count a skipped
// scenario as a pass. Do not list the scenario anywhere else to hide it.
//
// `thread_receipt_fresh_session` is skipped on tuwunel only: Tuwunel 2.0.0's
// Simplified Sliding Sync receipt packing keeps one slot per user per event
// (`pack_receipts_fallible` / `merge_receipts`; extend overwrites the earlier
// scope), so the unthreaded `m.read` never reaches the client:
// `num_unread_messages` stays 2 and `room_activity_unread_count` is 2 + 0.
// There is nothing client-side to change. #1715 is the open upstream blocker
// tracker. Remove this server exclusion once a Tuwunel release packs threaded
// receipts and honours MSC4102 (the condition tracked in #1715); the synapse
// lane keeps running the scenario, where receipt merging is green.
export const SERVER_EXCLUDED_SCENARIOS = Object.freeze({
  tuwunel: Object.freeze({
    thread_receipt_fresh_session:
      "Tuwunel 2.0.0 Simplified Sliding Sync receipt packing keeps one slot per " +
      "user per event (pack_receipts_fallible / merge_receipts; extend overwrites " +
      "the earlier scope), so the unthreaded m.read never reaches the " +
      "client: num_unread_messages stays 2 and room_activity_unread_count is " +
      "2 + 0. There is nothing client-side to change. #1715 is the open upstream " +
      "blocker tracker; remove this server exclusion once a Tuwunel release packs " +
      "threaded receipts and honours MSC4102 (the condition tracked in #1715). " +
      "The synapse lane keeps running the scenario."
  })
});

export const SCENARIO_TIMEOUT_MS = 600000;

// The nightly aggregate lane (`--scenario=all`) runs every `COVERED_BY_ALL`
// stage in one invocation; give it explicit outer headroom above a single
// focused scenario while per-stage timeouts inside `headless-core-qa` still
// catch any stalled stage deterministically by name.
export const AGGREGATE_TIMEOUT_MS = 1200000;

export function headlessStageTimeoutMs(stage, override) {
  // Core's reply lane exceeds 90 s on slower ci-profile hosts (#2426).
  return Number(override ?? (stage === "core" ? 240000 : 90000));
}

const scenarioArm = /^\s*"([a-z0-9_]+)"\s*=>\s*Ok\(Self::([A-Za-z0-9]+)\)/;
const coverageArm = /^\s*Self::([A-Za-z0-9]+)\s*=>\s*QaCoverage::([A-Za-z0-9]+)\s*,/;
const coverageRoles = new Set(["SdkSuite", "SdkSuiteRequiringCore", "CoreOnly"]);

// The lines of `QaScenario::<name>` in registry.rs, up to the function that
// follows it (`should_run_stage`, which both readers rely on as the end marker).
function registryFunctionBody(registrySource, name) {
  const marker = `fn ${name}`;
  const start = registrySource.indexOf(marker);
  if (start < 0) throw new Error(`registry.rs: QaScenario::${name} not found`);
  const end = registrySource.indexOf("fn should_run_stage", start);
  if (end < 0) throw new Error("registry.rs: fn should_run_stage not found");
  return registrySource.slice(start, end);
}

// `from_env_value` arms as { name, variant }, in registry order.
function registeredEntries(registrySource) {
  const entries = [];
  for (const line of registryFunctionBody(registrySource, "from_env_value").split("\n")) {
    const match = scenarioArm.exec(line);
    if (match !== null) entries.push({ name: match[1], variant: match[2] });
  }
  return entries;
}

// Scenario names accepted by `QaScenario::from_env_value` in registry.rs.
export function registeredScenarios(registrySource) {
  return registeredEntries(registrySource)
    .map((entry) => entry.name)
    .filter((name) => name !== "all");
}

// `QaCoverage` role for every registered scenario, in registry order (#2245).
//
// `QaScenario::coverage` in registry.rs is the single source: which stages cover
// a scenario used to be a skip chain and one `--core` guard per name in
// `scripts/desktop-headless-local-qa.mjs`, so a scenario registered in Rust could
// leave both stale and a core-only name could exit 0 from the fixed SDK suite
// alone. A registered scenario the table does not classify is an error, never a
// silent default.
export function scenarioCoverage(registrySource) {
  const roles = new Map();
  for (const line of registryFunctionBody(registrySource, "coverage(self)").split("\n")) {
    const match = coverageArm.exec(line);
    if (match === null) continue;
    const [, variant, role] = match;
    if (!coverageRoles.has(role)) {
      throw new Error(`registry.rs: unknown QaCoverage role ${role} for ${variant}`);
    }
    roles.set(variant, role);
  }
  const coverage = new Map();
  for (const { name, variant } of registeredEntries(registrySource)) {
    // `all` is the aggregate pseudo-scenario, not a scenario a stage covers.
    if (name === "all") continue;
    const role = roles.get(variant);
    if (role === undefined) {
      throw new Error(`registry.rs: QaScenario::coverage classifies no role for ${name}`);
    }
    coverage.set(name, role);
  }
  return coverage;
}

// Registered scenarios the local QA runner runs without its fixed SDK stage: the
// fixed suite exercises nothing they are about, only the Core stage covers them,
// so running it would report a pass for the name it did not test.
export function sdkSkippedScenarios(registrySource) {
  return [...scenarioCoverage(registrySource)]
    .filter(([, role]) => role === "CoreOnly")
    .map(([name]) => name);
}

// Registered scenarios the local QA runner admits only with `--core`. Every
// `CoreOnly` scenario is here too: skipping the fixed suite without running the
// Core stage would leave the name with no coverage at all.
export function coreRequiredScenarios(registrySource) {
  return [...scenarioCoverage(registrySource)]
    .filter(([, role]) => role !== "SdkSuite")
    .map(([name]) => name);
}

export function laneCoverageViolations(
  registered,
  {
    coveredByAll = COVERED_BY_ALL,
    prCi = PR_CI_SCENARIOS,
    nightly = NIGHTLY_SCENARIOS,
    excluded = EXCLUDED_SCENARIOS,
    serverExcluded = SERVER_EXCLUDED_SCENARIOS
  } = {}
) {
  const violations = [];
  const known = new Set(registered);
  const lanes = { all: coveredByAll, "PR CI": prCi, nightly, excluded: Object.keys(excluded) };
  for (const [lane, names] of Object.entries(lanes)) {
    for (const name of names) {
      if (!known.has(name)) violations.push(`${lane} lists unregistered scenario: ${name}`);
    }
    if (new Set(names).size !== names.length) violations.push(`${lane} lists a scenario twice`);
  }
  for (const [name, reason] of Object.entries(excluded)) {
    if (typeof reason !== "string" || reason.trim() === "") {
      violations.push(`excluded scenario has no reason: ${name}`);
    }
  }
  for (const [server, perServer] of Object.entries(serverExcluded)) {
    if (!["tuwunel", "synapse"].includes(server)) {
      violations.push(`server exclusion names unknown server: ${server}`);
    }
    for (const [name, reason] of Object.entries(perServer)) {
      if (!known.has(name)) violations.push(`${server} excludes unregistered scenario: ${name}`);
      if (!nightly.includes(name)) {
        violations.push(`${server} excludes a scenario outside the nightly lane: ${name}`);
      }
      if (typeof reason !== "string" || reason.trim() === "") {
        violations.push(`${server} exclusion has no reason: ${name}`);
      }
    }
  }
  for (const name of registered) {
    const automated = [coveredByAll, prCi, nightly].some((names) => names.includes(name));
    if (automated && Object.hasOwn(excluded, name)) {
      violations.push(`scenario is both automated and excluded: ${name}`);
    }
    if (!automated && !Object.hasOwn(excluded, name)) {
      violations.push(`scenario is in no QA lane and has no exclusion reason: ${name}`);
    }
  }
  return violations;
}

// Split a lane's scenario list into what this server runs and what it skips
// explicitly. A skip carries its reason so the lane can name it instead of
// silently dropping the scenario.
export function scenarioPlan(laneScenarios, server, serverExcluded = SERVER_EXCLUDED_SCENARIOS) {
  const excluded = serverExcluded[server] ?? {};
  const run = [];
  const skipped = [];
  for (const scenario of laneScenarios) {
    if (Object.hasOwn(excluded, scenario)) {
      skipped.push({ scenario, reason: excluded[scenario] });
    } else {
      run.push(scenario);
    }
  }
  return { run, skipped };
}
