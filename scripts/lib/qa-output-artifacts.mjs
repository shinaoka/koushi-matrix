import { writeFileSync } from "node:fs";
import { join } from "node:path";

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
