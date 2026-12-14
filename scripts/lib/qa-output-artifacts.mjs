import { writeFileSync } from "node:fs";
import { join } from "node:path";

import { NIGHTLY_SCENARIOS } from "./headless-qa-lanes.mjs";
import {
  HEADLESS_LOCAL_QA_SCENARIO_TOKENS,
  requiredTokensForHeadlessScenario,
  tokensFromOutput
} from "./qa-token-contract.mjs";

const FAILURE_PREFIX = "Headless core QA failed: ";
const MAX_STAGE_LENGTH = 80;
const SAFE_NAME = /^[a-z0-9_]+$/;
const SAFE_FIELD_TOKEN = /^[a-z0-9][a-z0-9_-]{0,79}$/;
const SAFE_RAW_STAGE = /^[A-Za-z0-9 _-]+$/;
const STAGE_START_LINE = /^qa_stage_start stage=([a-z0-9_]+)$/;
const STAGE_TIMING_LINE = /^qa_stage_timing stage=([a-z0-9_]+) elapsed_ms=(\d+)$/;

export const QA_ERROR_CLASSES = Object.freeze([
  "timeout",
  "crash",
  "assertion",
  "transport",
  "unknown"
]);
const QA_ERROR_CLASS_SET = new Set(QA_ERROR_CLASSES);

// Map a progress token back to the scenarios that require it, so an aggregate
// `all` run can still name the scenario whose checkpoint was last observed.
const tokenScenarios = new Map();
for (const [scenario, tokens] of Object.entries(HEADLESS_LOCAL_QA_SCENARIO_TOKENS)) {
  if (scenario === "all") continue;
  for (const token of tokens) {
    const name = token.slice(0, token.indexOf("="));
    const owners = tokenScenarios.get(name) ?? [];
    owners.push(scenario);
    tokenScenarios.set(name, owners);
  }
}

/**
 * A QA child run that did not produce validatable output. Distinguished from a
 * private-data rejection: the run failed (build/scenario error or timeout), so
 * its output was never validated and must not be reported as a path leak.
 */
export class QaRunFailure extends Error {
  constructor(reason, { status = null } = {}) {
    super(
      reason === "timeout"
        ? "QA run timed out"
        : `QA run failed with status ${status ?? "unknown"}`
    );
    this.name = "QaRunFailure";
    this.reason = reason;
    this.status = status;
  }
}

function privateDataFree(candidate, validate) {
  if (typeof validate !== "function") return true;
  try {
    validate({ stdout: "", stderr: candidate });
    return true;
  } catch {
    return false;
  }
}

/**
 * The child's own stable stage, taken from its last
 * `Headless core QA failed: <stage>: ...` line. The whole line has to pass the
 * caller's private-data validation before any of it is used, so a leaky or
 * unparseable line contributes no stage instead of contributing a fragment.
 */
export function failureStageFromStderr(stderr, validate) {
  const line = String(stderr ?? "")
    .split(/\r?\n/)
    .filter((entry) => entry.startsWith(FAILURE_PREFIX))
    .at(-1);
  if (line === undefined || !privateDataFree(line, validate)) return undefined;

  const clause = line.slice(FAILURE_PREFIX.length).split(":")[0];
  // A stage is a stable phrase, not free-form child text. Reject punctuation
  // outright so a bare `@name` or URL fragment cannot survive sanitisation.
  if (!/^[A-Za-z0-9 _-]*$/.test(clause)) return undefined;
  const words = clause
    .toLowerCase()
    .replace(/[^a-z0-9 _-]+/g, " ")
    .split(/\s+/)
    .filter((word) => word !== "");
  // Keep the same measured-counter scrub as headless-qa-lane.mjs: numbers vary
  // per run and would otherwise file a new issue every night.
  const kept = [];
  for (const word of words) {
    if (/\d/.test(word)) {
      if (kept.length > 0 && !/\d/.test(kept.at(-1))) kept.pop();
      continue;
    }
    kept.push(word);
  }
  const stage = kept.join(" ").slice(0, MAX_STAGE_LENGTH).trim();
  return stage === "" ? undefined : stage;
}

function lastProgressToken(stdout) {
  const matches = [...String(stdout ?? "").matchAll(/^([a-z0-9_]+)=ok\b/gm)];
  return matches.at(-1)?.[1];
}

function scenarioForToken(token) {
  if (token === undefined) return undefined;
  const owners = tokenScenarios.get(token);
  if (owners?.length === 1) return owners[0];
  // #2413: a token shared by an `all` stage and a focused scenario outside
  // `all` (thread_room_badge_cleared=ok: thread and thread_room_read) belongs
  // to the stage the aggregate run actually ran.
  const inAll = owners?.filter((owner) => !NIGHTLY_SCENARIOS.includes(owner));
  return inAll?.length === 1 ? inAll[0] : undefined;
}

function expectedToken(scenario, stdout) {
  const required = requiredTokensForHeadlessScenario(scenario);
  if (required.length === 0) return undefined;
  const observed = tokensFromOutput(stdout);
  let next = 0;
  for (const [index, token] of required.entries()) {
    if (observed.has(token)) next = index + 1;
  }
  return required.slice(next).find((token) => !observed.has(token));
}

/**
 * Map a structured error class onto the closed set (`timeout`, `crash`,
 * `assertion`, `transport`, `unknown`). Missing or unrecognized values always
 * map to `unknown` — never guessed from free-form log output.
 */
export function normalizeErrorClass(value) {
  return typeof value === "string" && QA_ERROR_CLASS_SET.has(value)
    ? value
    : "unknown";
}

function normalizeLaneToken(value, validate) {
  if (typeof value !== "string") return "unknown";
  const candidate = value.trim();
  if (!SAFE_FIELD_TOKEN.test(candidate)) return "unknown";
  return privateDataFree(candidate, validate) &&
    privateDataFree(`lane=${candidate}`, validate)
    ? candidate
    : "unknown";
}

function normalizeStageToken(value, validate) {
  if (typeof value !== "string") return "unknown";
  const trimmed = value.trim();
  if (trimmed === "" || !SAFE_RAW_STAGE.test(trimmed)) return "unknown";
  if (!privateDataFree(trimmed, validate)) return "unknown";
  const candidate = trimmed
    .toLowerCase()
    .replace(/\s+/g, "_")
    .slice(0, MAX_STAGE_LENGTH)
    .replace(/^_+|_+$/g, "");
  if (!SAFE_FIELD_TOKEN.test(candidate)) return "unknown";
  return privateDataFree(candidate, validate) &&
    privateDataFree(`stage=${candidate}`, validate)
    ? candidate
    : "unknown";
}

/**
 * #2336: format the single machine-readable error-class line written to a
 * failed QA scenario artifact (`error_class=<class> lane=<lane> stage=<stage>`).
 * Every field is bounded, private-data-free, and maps missing or unrecognized
 * inputs to `unknown`.
 */
export function formatErrorClassLine({ errorClass, lane, stage, validate } = {}) {
  const resolvedClass = normalizeErrorClass(errorClass);
  const resolvedLane = normalizeLaneToken(lane, validate);
  const resolvedStage = normalizeStageToken(stage, validate);
  const line = `error_class=${resolvedClass} lane=${resolvedLane} stage=${resolvedStage}`;
  if (privateDataFree(line, validate)) return line;
  return `error_class=${resolvedClass} lane=unknown stage=unknown`;
}

/**
 * Parse closed-shape per-stage start and wall-time lines emitted by
 * `headless-core-qa`. Ignores any non-matching output so raw child text can
 * never enter summaries or coordinates.
 */
export function parseStageTimings(stdout) {
  const completed = [];
  let activeStage;
  for (const rawLine of String(stdout ?? "").split(/\r?\n/)) {
    const line = rawLine.trim();
    const startMatch = STAGE_START_LINE.exec(line);
    if (startMatch !== null) {
      activeStage = startMatch[1];
      continue;
    }
    const timingMatch = STAGE_TIMING_LINE.exec(line);
    if (timingMatch !== null) {
      const stage = timingMatch[1];
      const elapsedMs = Number(timingMatch[2]);
      if (Number.isSafeInteger(elapsedMs) && elapsedMs >= 0) {
        completed.push({ stage, elapsedMs });
        if (activeStage === stage) activeStage = undefined;
      }
    }
  }
  return { completed, activeStage };
}

/**
 * Format private-data-free per-scenario wall-time summaries for the console log
 * and GitHub Actions step summary. Returns `undefined` when no timing markers
 * were observed or when any formatted line fails private-data validation.
 */
export function formatStageTimingSummary({
  serverKind,
  scenario,
  timings,
  totalElapsedMs,
  timedOut = false,
  failed = false,
  validate
} = {}) {
  if (!timings) return undefined;
  const completed = Array.isArray(timings.completed) ? timings.completed : [];
  const activeStage =
    typeof timings.activeStage === "string" && SAFE_NAME.test(timings.activeStage)
      ? timings.activeStage
      : undefined;
  if (completed.length === 0 && activeStage === undefined) return undefined;

  const safeServer =
    typeof serverKind === "string" && SAFE_FIELD_TOKEN.test(serverKind)
      ? serverKind
      : "unknown";
  const safeScenario =
    typeof scenario === "string" && SAFE_FIELD_TOKEN.test(scenario)
      ? scenario
      : "unknown";
  const status = timedOut ? "timeout" : failed ? "failed" : "ok";
  const totalMs =
    typeof totalElapsedMs === "number" && Number.isFinite(totalElapsedMs) && totalElapsedMs >= 0
      ? Math.round(totalElapsedMs)
      : completed.reduce((sum, entry) => sum + entry.elapsedMs, 0);

  const sorted = [...completed].sort(
    (left, right) => right.elapsedMs - left.elapsedMs || left.stage.localeCompare(right.stage)
  );
  const parts = [];
  if (activeStage !== undefined) {
    parts.push(`active_stage=${activeStage}(${timedOut ? "timed_out" : "incomplete"})`);
  }
  for (const entry of sorted) {
    parts.push(`${entry.stage}=${entry.elapsedMs}ms`);
  }
  const consoleLine =
    `headless core QA stage timings (server=${safeServer} scenario=${safeScenario} ` +
    `total_ms=${totalMs} status=${status}): ${parts.join(", ")}`;

  const totalSeconds = (totalMs / 1000).toFixed(1);
  const rows = [
    `### Headless Core QA Stage Timings (\`${safeServer}\` / \`${safeScenario}\`, total \`${totalSeconds}s\`, status \`${status}\`)`,
    "",
    "| Stage | Wall time (s) | Wall time (ms) | State |",
    "| --- | ---: | ---: | --- |"
  ];
  if (activeStage !== undefined) {
    const completedSum = completed.reduce((sum, entry) => sum + entry.elapsedMs, 0);
    const activeApproxMs = Math.max(0, totalMs - completedSum);
    rows.push(
      `| \`${activeStage}\` | \`~${(activeApproxMs / 1000).toFixed(1)}\` | \`~${activeApproxMs}\` | ${timedOut ? "timed out (hit wall)" : "incomplete"} |`
    );
  }
  for (const entry of sorted) {
    rows.push(
      `| \`${entry.stage}\` | ${(entry.elapsedMs / 1000).toFixed(2)} | ${entry.elapsedMs} | finished |`
    );
  }
  const markdownSummary = `${rows.join("\n")}\n`;

  if (!privateDataFree(consoleLine, validate) || !privateDataFree(markdownSummary, validate)) {
    return undefined;
  }
  return { consoleLine, markdownSummary };
}

function resolveNamedScenario(scenario, stdout) {
  const concreteScenario =
    typeof scenario === "string" && scenario !== "all" && SAFE_NAME.test(scenario)
      ? scenario
      : undefined;
  const observed = lastProgressToken(stdout);
  const { activeStage } = parseStageTimings(stdout);
  return {
    observed,
    namedScenario: concreteScenario ?? activeStage ?? scenarioForToken(observed)
  };
}

/**
 * Private-data-free failure coordinate when the outer runner deadline kills
 * `headless-core-qa`. Names the active stage (or last progress scenario) in
 * standard `scenario= expected= observed=` form so both console output and
 * `scripts/nightly-qa-failure-coordinate.mjs` surface the slow/stalled stage.
 */
export function timeoutCoordinate({ scenario, stdout = "", validate } = {}) {
  const safeScenario =
    typeof scenario === "string" && SAFE_NAME.test(scenario) ? scenario : "unknown";
  const stage = `timeout ${safeScenario}`;
  const { observed, namedScenario } = resolveNamedScenario(scenario, stdout);

  const details = [];
  const scenarioField = namedScenario === undefined ? undefined : `scenario=${namedScenario}`;
  if (scenarioField !== undefined && privateDataFree(scenarioField, validate)) {
    details.push(scenarioField);
  }
  const expected = expectedToken(namedScenario, stdout);
  const expectedField = expected === undefined ? undefined : `expected=${expected}`;
  if (expectedField !== undefined && privateDataFree(expectedField, validate)) {
    details.push(expectedField);
  }
  const observedField = observed === undefined ? undefined : `observed=${observed}=ok`;
  if (observedField !== undefined && privateDataFree(observedField, validate)) {
    details.push(observedField);
  } else if (details.length === 0 && privateDataFree("progress=none", validate)) {
    details.push("progress=none");
  }

  const line = `${FAILURE_PREFIX}${stage}: ${details.join(" ")}`;
  if (privateDataFree(line, validate)) return line;
  const fallback = `${FAILURE_PREFIX}${stage}: progress=none`;
  return privateDataFree(fallback, validate) ? fallback : undefined;
}

/**
 * Write the outer-timeout error-class line and validated coordinate (naming the
 * active/overrunning scenario) to `${label}-stderr.log`.
 */
export function writeTimeoutQaCoordinate({
  directory,
  label,
  scenario,
  lane,
  stdout = "",
  validate
}) {
  const resolvedLane =
    lane !== undefined ? lane : scenario === "all" ? "aggregate" : scenario;
  const errorLine = formatErrorClassLine({
    errorClass: "timeout",
    lane: resolvedLane,
    stage: `timeout ${scenario}`,
    validate
  });
  const coordinate = timeoutCoordinate({ scenario, stdout, validate });
  const lines = [errorLine];
  if (coordinate !== undefined) lines.push(coordinate);
  writeFileSync(join(directory, `${label}-stderr.log`), `${lines.join("\n")}\n`);
  return coordinate;
}

/**
 * #2274: a private-data-free failure coordinate for a non-zero child exit. It
 * carries the child's stage when that line validates, the concrete or inferred
 * scenario, and the next expected / last observed progress token. Every field
 * is validated independently and dropped on its own if it leaks, so one bad
 * value cannot suppress the whole coordinate. Never returns raw child output.
 */
export function failureCoordinate({ scenario, stdout = "", stderr = "", validate } = {}) {
  const { observed, namedScenario } = resolveNamedScenario(scenario, stdout);
  const stage =
    failureStageFromStderr(stderr, validate) ?? namedScenario ?? "failed";

  const details = [];
  const scenarioField = namedScenario === undefined ? undefined : `scenario=${namedScenario}`;
  if (scenarioField !== undefined && privateDataFree(scenarioField, validate)) {
    details.push(scenarioField);
  }
  const expected = expectedToken(namedScenario, stdout);
  const expectedField = expected === undefined ? undefined : `expected=${expected}`;
  if (expectedField !== undefined && privateDataFree(expectedField, validate)) {
    details.push(expectedField);
  }
  const observedField = observed === undefined ? undefined : `observed=${observed}=ok`;
  if (observedField !== undefined && privateDataFree(observedField, validate)) {
    details.push(observedField);
  } else if (privateDataFree("progress=none", validate)) {
    details.push("progress=none");
  }

  const line = `${FAILURE_PREFIX}${stage}: ${details.join(" ")}`;
  if (privateDataFree(line, validate)) return line;
  // The field checks above should have caught the leak; if concatenation still
  // trips a validator, keep the stable stage rather than emit nothing.
  const fallback = `${FAILURE_PREFIX}${stage}: progress=none`;
  return privateDataFree(fallback, validate) ? fallback : undefined;
}

/**
 * Write the #2274 coordinate and #2336 error-class line to the same stderr
 * artifact the lane scrapes. Returns the coordinate line written, or undefined
 * when no coordinate field survived validation.
 */
export function writeFailedQaCoordinate({
  directory,
  label,
  scenario,
  lane,
  stage,
  errorClass,
  stdout = "",
  stderr = "",
  validate
}) {
  const coordinate = failureCoordinate({ scenario, stdout, stderr, validate });
  const { namedScenario } = resolveNamedScenario(scenario, stdout);
  const resolvedLane =
    lane !== undefined ? lane : scenario === "all" ? "aggregate" : scenario;
  const resolvedStage =
    stage !== undefined
      ? stage
      : (failureStageFromStderr(stderr, validate) ?? namedScenario);
  const errorLine = formatErrorClassLine({
    errorClass,
    lane: resolvedLane,
    stage: resolvedStage,
    validate
  });
  // #1516 / #2336: allow-listed diagnostics and the error-class line go before
  // the coordinate so the coordinate stays the last `Headless core QA failed: `
  // line the lane scrapers read.
  const diagnostics = allowListedDiagnostics(stderr, validate);
  const lines = [...diagnostics, errorLine];
  if (coordinate !== undefined) lines.push(coordinate);
  writeFileSync(
    join(directory, `${label}-stderr.log`),
    `${lines.join("\n")}\n`
  );
  return coordinate;
}

// Closed shape: a fixed name, then `key=value` pairs of lowercase tokens,
// digits, and the `requested(recipients=N)` status form. No free text.
const DIAGNOSTIC_LINE =
  /^(?:history_key_request_stall( [a-z_]+=[a-z0-9_]+(\(recipients=\d+\))?)+|(?:anchored_seed_send_stall|scheduled_send_fire_failure|anchored_gap_isolation_restore_failed)( [a-z_]+=[a-z0-9_]+)+)$/;
const MAX_DIAGNOSTIC_LINES = 3;

/**
 * Allow-listed child stderr lines that may survive a failed run. Each line must
 * match the closed shape above and pass the caller's private-data validation.
 * Keeps the most recent line per diagnostic name in order of last appearance so
 * repeated lines of one diagnostic cannot evict another.
 */
export function allowListedDiagnostics(stderr, validate) {
  const latestByName = new Map();
  for (const line of String(stderr ?? "").split(/\r?\n/)) {
    if (!DIAGNOSTIC_LINE.test(line) || !privateDataFree(line, validate)) continue;
    const name = line.slice(0, line.indexOf(" "));
    latestByName.delete(name);
    latestByName.set(name, line);
  }
  return [...latestByName.values()].slice(-MAX_DIAGNOSTIC_LINES);
}

export function writeValidatedQaOutputFiles({
  directory,
  label,
  stdout = "",
  stderr = "",
  status = 0,
  timedOut = false,
  validate
}) {
  // #2225: classify the run outcome before inspecting its output. A failed
  // build or a killed scenario writes compiler diagnostics that legitimately
  // carry local paths; validating that text would report a path leak instead
  // of the failure the run actually hit. Unvalidated output is never written,
  // so a real leak on a successful run is still rejected below.
  if (timedOut) {
    throw new QaRunFailure("timeout", { status });
  }
  if (status !== 0) {
    throw new QaRunFailure("failed", { status });
  }
  const output = { stdout: stdout || "", stderr: stderr || "" };
  validate(output);
  writeFileSync(join(directory, `${label}-stdout.log`), output.stdout);
  writeFileSync(join(directory, `${label}-stderr.log`), output.stderr);
}
