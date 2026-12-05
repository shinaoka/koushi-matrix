import { writeFileSync } from "node:fs";
import { join } from "node:path";

import {
  HEADLESS_LOCAL_QA_SCENARIO_TOKENS,
  requiredTokensForHeadlessScenario,
  tokensFromOutput
} from "./qa-token-contract.mjs";

const FAILURE_PREFIX = "Headless core QA failed: ";
const MAX_STAGE_LENGTH = 80;
const SAFE_NAME = /^[a-z0-9_]+$/;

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
  return owners?.length === 1 ? owners[0] : undefined;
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
 * #2274: a private-data-free failure coordinate for a non-zero child exit. It
 * carries the child's stage when that line validates, the concrete or inferred
 * scenario, and the next expected / last observed progress token. Every field
 * is validated independently and dropped on its own if it leaks, so one bad
 * value cannot suppress the whole coordinate. Never returns raw child output.
 */
export function failureCoordinate({ scenario, stdout = "", stderr = "", validate } = {}) {
  const concreteScenario =
    typeof scenario === "string" && scenario !== "all" && SAFE_NAME.test(scenario)
      ? scenario
      : undefined;
  const observed = lastProgressToken(stdout);
  const namedScenario = concreteScenario ?? scenarioForToken(observed);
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
 * Write the #2274 coordinate to the same stderr artifact the lane scrapes.
 * Returns the line written, or undefined when no field survived validation.
 */
export function writeFailedQaCoordinate({
  directory,
  label,
  scenario,
  stdout = "",
  stderr = "",
  validate
}) {
  const coordinate = failureCoordinate({ scenario, stdout, stderr, validate });
  if (coordinate === undefined) return undefined;
  writeFileSync(join(directory, `${label}-stderr.log`), `${coordinate}\n`);
  return coordinate;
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

const REPORT_TAIL_LINES = 200;

function redactLine(line, secrets) {
  let out = line;
  for (const secret of secrets) {
    if (secret) out = out.split(secret).join("<secret>");
  }
  return out
    .replace(/[@!#$][A-Za-z0-9._=\/+-]+:[A-Za-z0-9.-]+(?::\d+)?/g, "<matrix-id>")
    .replace(/(?:\/[A-Za-z0-9._@+-]+){2,}/g, "<path>")
    .replace(/[A-Za-z]:\\(?:[^\\\s]+\\?)+/g, "<path>");
}

/**
 * Failure report for the job log: the child's exit status and the tail of its
 * stdout/stderr, with passwords, Matrix identifiers and local paths masked, so
 * a failing run names the stage and coordinate instead of vanishing.
 */
export function redactedFailureReport({ status, stdout = "", stderr = "", secrets = [] } = {}) {
  const tail = (text) =>
    String(text ?? "")
      .split(/\r?\n/)
      .filter((line) => line !== "")
      .slice(-REPORT_TAIL_LINES)
      .map((line) => redactLine(line, secrets))
      .join("\n");
  return [
    `[core QA child exit status: ${status ?? "unknown"}]`,
    "[core QA child stdout (redacted tail)]",
    tail(stdout),
    "[core QA child stderr (redacted tail)]",
    tail(stderr)
  ].join("\n");
}
