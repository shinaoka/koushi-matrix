import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import {
  QA_ERROR_CLASSES,
  QaRunFailure,
  allowListedDiagnostics,
  failureCoordinate,
  formatErrorClassLine,
  formatStageTimingSummary,
  normalizeErrorClass,
  parseStageTimings,
  writeFailedQaCoordinate,
  writeTimedOutQaCoordinate,
  writeValidatedQaOutputFiles
} from "./qa-output-artifacts.mjs";
import {
  assertNoLocalPaths,
  assertNoMatrixIdentifiers,
  assertNoRawSdkErrors,
  requiredTokensForHeadlessScenario
} from "./qa-token-contract.mjs";

function artifactPaths(directory, label) {
  return {
    stdout: join(directory, `${label}-stdout.log`),
    stderr: join(directory, `${label}-stderr.log`)
  };
}

function rejectUnsafeOutput({ stdout, stderr }) {
  if (stdout.includes("unsafe") || stderr.includes("unsafe")) {
    throw new Error("unsafe output rejected");
  }
}

function validatePrivateData({ stdout, stderr }) {
  const output = `${stdout}\n${stderr}`;
  assertNoMatrixIdentifiers(output, "test QA");
  assertNoLocalPaths(output, "test QA");
  assertNoRawSdkErrors(output, "test QA");
  if (output.includes("s3cret-password")) {
    throw new Error("test QA: password leaked into QA output");
  }
}

const parseableFailure =
  "Headless core QA failed: history recovery crash replay: timed out waiting for replay\n";
const progressBeforeFailure =
  "history_window_deferred=ok\nhistory_recovery_crash_replay=ok\n";

test("a non-zero child with a parseable assertion yields the failure coordinate", () => {
  assert.equal(
    failureCoordinate({
      scenario: "history_key_recovery_window",
      stdout: progressBeforeFailure,
      stderr: parseableFailure,
      validate: validatePrivateData
    }),
    "Headless core QA failed: history recovery crash replay: " +
      "scenario=history_key_recovery_window " +
      "expected=history_recovery_policy_race_guard=ok " +
      "observed=history_recovery_crash_replay=ok"
  );
});

test("an aggregate run names the scenario whose progress token was observed", () => {
  assert.equal(
    failureCoordinate({
      scenario: "all",
      stdout: progressBeforeFailure,
      stderr: parseableFailure,
      validate: validatePrivateData
    }),
    "Headless core QA failed: history recovery crash replay: " +
      "scenario=history_key_recovery_window " +
      "expected=history_recovery_policy_race_guard=ok " +
      "observed=history_recovery_crash_replay=ok"
  );
});

// #2280: the anchored / `reply` stage the nightly aggregate keeps failing on.
const anchoredProgressBeforeFailure =
  "b_reply_sent=ok\nreply=ok\nreply_quote=ok\nanchored_backward_history=ok\nreply_quote_jump=ok\n";
const anchoredFailure =
  "Headless core QA failed: reply quote jump: timed out waiting for the reply quote jump\n";

test("an aggregate anchored failure names the reply scenario and its next token", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "core-all";
  const paths = artifactPaths(directory, label);
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label,
      scenario: "all",
      stdout: anchoredProgressBeforeFailure,
      stderr: anchoredFailure,
      validate: validatePrivateData
    });
    assert.equal(
      coordinate,
      "Headless core QA failed: reply quote jump: " +
        "scenario=reply " +
        "expected=anchored_forward_live_end=ok " +
        "observed=reply_quote_jump=ok"
    );
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `error_class=unknown lane=aggregate stage=reply_quote_jump\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #2413: the `thread` (thread_summary) stage token contract, in the order
// QaStage::Thread prints it in orchestrator.rs.
const threadTokens = [
  "thread_reply_quote_lifecycle=ok",
  "thread_summary=ok",
  "thread_chip_dot=ok",
  "thread_room_badge=ok",
  "thread_room_badge_main_read_kept=ok",
  "thread_recv=ok",
  "thread_chip_dot_cleared=ok",
  "thread_room_badge_cleared=ok",
  "thread_search_select=ok"
];

test("the thread scenario requires its nine stage tokens in emission order", () => {
  assert.deepEqual([...requiredTokensForHeadlessScenario("thread")], threadTokens);
});

test("a thread scenario failure names the thread scenario and its next token", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "core-thread";
  const paths = artifactPaths(directory, label);
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label,
      scenario: "thread",
      stdout: "thread_reply_quote_lifecycle=ok\n",
      stderr:
        "Headless core QA failed: thread_summary premise failed: " +
        "the thread root is not the latest displayed room row\n",
      validate: validatePrivateData
    });
    assert.equal(
      coordinate,
      "Headless core QA failed: thread_summary premise failed: " +
        "scenario=thread " +
        "expected=thread_summary=ok " +
        "observed=thread_reply_quote_lifecycle=ok"
    );
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `error_class=unknown lane=thread stage=thread_summary_premise_failed\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #2413: thread_room_badge_cleared=ok is also listed by thread_room_read, a
// nightly scenario outside `all`; an aggregate run still names `thread`.
test("an aggregate thread failure after the badge clears names the thread scenario", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label: "core-all",
      scenario: "all",
      stdout: `${threadTokens.slice(0, 8).join("\n")}\n`,
      stderr: "Headless core QA failed: thread search select: timed out\n",
      validate: validatePrivateData
    });
    assert.equal(
      coordinate,
      "Headless core QA failed: thread search select: " +
        "scenario=thread " +
        "expected=thread_search_select=ok " +
        "observed=thread_room_badge_cleared=ok"
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("an unparseable or leaky failure line contributes no raw text", () => {
  const line = failureCoordinate({
    scenario: "all",
    stdout: "",
    stderr:
      "Headless core QA failed: @alice:example.org " +
      "/home/runner/work/koushi-matrix/core.log s3cret-password\n",
    validate: validatePrivateData
  });
  assert.equal(line, "Headless core QA failed: failed: progress=none");
  assert.doesNotMatch(line, /alice|home|runner|s3cret-password/);
});

test("a leaky stage is dropped without dropping the scenario and token fields", () => {
  for (const stderr of [
    "Headless core QA failed: @alice:example.org crashed\n",
    "Headless core QA failed: invited @alice but no join arrived\n"
  ]) {
    const line = failureCoordinate({
      scenario: "history_key_recovery_window",
      stdout: progressBeforeFailure,
      stderr,
      validate: validatePrivateData
    });
    assert.equal(
      line,
      "Headless core QA failed: history_key_recovery_window: " +
        "scenario=history_key_recovery_window " +
        "expected=history_recovery_policy_race_guard=ok " +
        "observed=history_recovery_crash_replay=ok"
    );
    assert.doesNotMatch(line, /alice|example\.org/);
  }
});

test("a non-zero child writes exactly the validated coordinate, not its raw output", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "core-core";
  const paths = artifactPaths(directory, label);
  const stdout = `build noise at /home/runner/work/koushi-matrix\n${progressBeforeFailure}`;
  const stderr = `private id @alice:example.org\n${parseableFailure}`;
  try {
    assert.throws(
      () =>
        writeValidatedQaOutputFiles({
          directory,
          label,
          stdout,
          stderr,
          status: 1,
          validate: validatePrivateData
        }),
      (error) => {
        assert.equal(error instanceof QaRunFailure, true);
        assert.equal(error.reason, "failed");
        assert.equal(error.status, 1);
        return true;
      }
    );
    assert.equal(existsSync(paths.stdout), false);
    assert.equal(existsSync(paths.stderr), false);

    const coordinate = writeFailedQaCoordinate({
      directory,
      label,
      scenario: "history_key_recovery_window",
      stdout,
      stderr,
      validate: validatePrivateData
    });
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `error_class=unknown lane=history_key_recovery_window stage=history_recovery_crash_replay\n${coordinate}\n`
    );
    assert.equal(
      coordinate,
      "Headless core QA failed: history recovery crash replay: " +
        "scenario=history_key_recovery_window " +
        "expected=history_recovery_policy_race_guard=ok " +
        "observed=history_recovery_crash_replay=ok"
    );
    assert.doesNotMatch(coordinate, /alice|home|runner/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

for (const [label, output] of [
  ["sdk", { stdout: "unsafe stdout", stderr: "safe stderr" }],
  ["core-sync-service", { stdout: "safe stdout", stderr: "unsafe stderr" }]
]) {
  test(`${label} validation failure leaves no uploadable output artifacts`, () => {
    const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
    const paths = artifactPaths(directory, label);
    try {
      assert.throws(
        () =>
          writeValidatedQaOutputFiles({
            directory,
            label,
            ...output,
            validate: rejectUnsafeOutput
          }),
        /unsafe output rejected/
      );
      assert.equal(existsSync(paths.stdout), false);
      assert.equal(existsSync(paths.stderr), false);
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });
}

test("a failed run with path-bearing output reports the run failure, not a path leak", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "sdk";
  const paths = artifactPaths(directory, label);
  try {
    assert.throws(
      () =>
        writeValidatedQaOutputFiles({
          directory,
          label,
          status: 101,
          stdout:
            "error: could not compile `koushi-sdk`\n  --> /home/runner/work/koushi-matrix/crates/koushi-sdk/src/lib.rs:1:1",
          stderr: "",
          validate: (output) =>
            assertNoLocalPaths(`${output.stdout}\n${output.stderr}`, "headless SDK QA")
        }),
      (error) => {
        assert.equal(error.reason, "failed");
        assert.equal(error.status, 101);
        assert.doesNotMatch(error.message, /path leaked/i);
        return true;
      }
    );
    assert.equal(existsSync(paths.stdout), false);
    assert.equal(existsSync(paths.stderr), false);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("a timed-out run with path-bearing output reports the timeout, not a path leak", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "core-login_sync";
  const paths = artifactPaths(directory, label);
  try {
    assert.throws(
      () =>
        writeValidatedQaOutputFiles({
          directory,
          label,
          status: null,
          timedOut: true,
          stdout: "timeout while reading /home/runner/work/koushi-matrix/fixture.json",
          stderr: "",
          validate: (output) =>
            assertNoLocalPaths(`${output.stdout}\n${output.stderr}`, "headless core QA")
        }),
      (error) => {
        assert.equal(error.reason, "timeout");
        assert.doesNotMatch(error.message, /path leaked/i);
        return true;
      }
    );
    assert.equal(existsSync(paths.stdout), false);
    assert.equal(existsSync(paths.stderr), false);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("a successful run with path-bearing output is still reported as a path leak", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "sdk";
  try {
    assert.throws(
      () =>
        writeValidatedQaOutputFiles({
          directory,
          label,
          status: 0,
          stdout: "scenario=ok path=/home/runner/work/koushi-matrix/secret.txt",
          stderr: "",
          validate: (output) =>
            assertNoLocalPaths(`${output.stdout}\n${output.stderr}`, "headless SDK QA")
        }),
      /local filesystem path leaked into QA output/
    );
    assert.notEqual(existsSync(artifactPaths(directory, label).stdout), true);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("validated output is written to separate stdout and stderr artifacts", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "sdk";
  const paths = artifactPaths(directory, label);
  try {
    writeValidatedQaOutputFiles({
      directory,
      label,
      stdout: "safe stdout",
      stderr: "safe stderr",
      validate: rejectUnsafeOutput
    });

    assert.equal(readFileSync(paths.stdout, "utf8"), "safe stdout");
    assert.equal(readFileSync(paths.stderr, "utf8"), "safe stderr");
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #1516: only the closed-shape stall line survives a failed run, before the
// coordinate, and never when it carries private data.
test("a failed run keeps the allow-listed stall line before the coordinate", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const stall =
    "history_key_request_stall previous_generation=0 expected_recipients=2 " +
    "status=requested(recipients=2) generation=1 ledger_generation=1 " +
    "dispatch_pins=0 attempts=0 sent_at=0 auto_at=0";
  const stderr = `raw noise at /home/user/x\n${stall}\n${stall} !room:example.org\nHeadless core QA failed: history window: Core request sent timed out\n`;
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label: "core-core",
      scenario: "history_key_recovery_window",
      stdout: "",
      stderr,
      validate: validatePrivateData
    });
    const written = readFileSync(join(directory, "core-core-stderr.log"), "utf8");
    assert.equal(
      written,
      `${stall}\nerror_class=unknown lane=history_key_recovery_window stage=history_window\n${coordinate}\n`
    );
    assert.equal(written.includes("/home/user"), false);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #1636: the anchored-history seed stall line is closed-shape and survives a
// failed run before the coordinate; a line carrying private data does not.
test("a failed run keeps the allow-listed anchored seed stall line", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const stall =
    "anchored_seed_send_stall batch=forward index=7 reason=timeout " +
    "send_records=3 last_stage=send_retry_scheduled last_outcome=recoverable last_elapsed_ms=1200";
  const stderr = `${stall}\n${stall} !room:example.org\nanchored_seed_send_stall batch=forward index=7 reason=timeout /home/user/x\nHeadless core QA failed: anchored forward message 7: timed out waiting for SendCompleted\n`;
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label: "core-core",
      scenario: "reply",
      stdout: "",
      stderr,
      validate: validatePrivateData
    });
    const written = readFileSync(join(directory, "core-core-stderr.log"), "utf8");
    assert.equal(
      written,
      `${stall}\nerror_class=unknown lane=reply stage=anchored_forward\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #1636: the scheduled_send fire failure diagnostic line is closed-shape and
// survives a failed run before the coordinate; any line with private data does not.
test("a failed run keeps the allow-listed scheduled_send fire failure line", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const diagnostic =
    "scheduled_send_fire_failure arm=timeout queue_removed=true " +
    "timeline_observed=false skipped=0 capability=local_fallback failure_kind=none";
  const stderr =
    `${diagnostic}\n` +
    `${diagnostic} !room:example.org\n` +
    `scheduled_send_fire_failure arm=timeout /home/user/x\n` +
    "Headless core QA failed: scheduled_send fire: timed out waiting for scheduled-send dispatch (queue_removed=true timeline_observed=false)\n";
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label: "core-core",
      scenario: "all",
      stdout: "scheduled_create=ok\nscheduled_reschedule=ok\nscheduled_cancel=ok\n",
      stderr,
      validate: validatePrivateData
    });
    assert.equal(
      coordinate,
      "Headless core QA failed: scheduled_send fire: " +
        "scenario=scheduled_send " +
        "expected=scheduled_fire=ok " +
        "observed=scheduled_cancel=ok"
    );
    const written = readFileSync(join(directory, "core-core-stderr.log"), "utf8");
    assert.equal(
      written,
      `${diagnostic}\nerror_class=unknown lane=aggregate stage=scheduled_send_fire\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// Keeping the latest line per diagnostic name ensures repeated lines of one
// diagnostic cannot evict a different diagnostic name from the failed artifact.
test("repeated lines of one diagnostic do not evict another diagnostic name", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const fire =
    "scheduled_send_fire_failure arm=timeout queue_removed=true " +
    "timeline_observed=false skipped=0 capability=local_fallback failure_kind=none";
  const stall1 =
    "anchored_seed_send_stall batch=backward index=1 reason=timeout send_records=1";
  const stall2 =
    "anchored_seed_send_stall batch=backward index=2 reason=timeout send_records=2";
  const stall3 =
    "anchored_seed_send_stall batch=backward index=3 reason=timeout send_records=3";
  const stderr =
    `${fire}\n${stall1}\n${stall2}\n${stall3}\n` +
    "Headless core QA failed: scheduled_send fire: timed out\n";
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label: "core-core",
      scenario: "all",
      stdout: "scheduled_cancel=ok\n",
      stderr,
      validate: validatePrivateData
    });
    const written = readFileSync(join(directory, "core-core-stderr.log"), "utf8");
    assert.equal(
      written,
      `${fire}\n${stall3}\nerror_class=unknown lane=aggregate stage=scheduled_send_fire\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #1634: the anchored gap-isolation restore-failure line is closed-shape and
// survives allowListedDiagnostics into core-core-stderr.log; unlisted or
// private-data-bearing lines are stripped.
test("a failed run keeps the allow-listed anchored gap-isolation restore failure line", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const diagnostic = "anchored_gap_isolation_restore_failed reason=timeout";
  const stderr =
    `${diagnostic}\n` +
    "unlisted_diagnostic reason=timeout\n" +
    `${diagnostic} !room:example.org\n` +
    "anchored_gap_isolation_restore_failed reason=timeout /tmp/private\n" +
    "Headless core QA failed: anchored backward premise: the anchored view opened with its message before any page\n";
  assert.deepEqual(allowListedDiagnostics(stderr, validatePrivateData), [
    diagnostic
  ]);
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label: "core-core",
      scenario: "all",
      stdout: "anchored_backward_premise=pending\n",
      stderr,
      validate: validatePrivateData
    });
    const written = readFileSync(join(directory, "core-core-stderr.log"), "utf8");
    assert.equal(
      written,
      `${diagnostic}\nerror_class=unknown lane=aggregate stage=anchored_backward_premise\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

// #2336: closed-set error-class line contract.
test("QA_ERROR_CLASSES defines the exact closed set and maps absent or foreign classes to unknown", () => {
  assert.deepEqual(
    [...QA_ERROR_CLASSES],
    ["timeout", "crash", "assertion", "transport", "unknown"]
  );
  for (const errorClass of QA_ERROR_CLASSES) {
    assert.equal(normalizeErrorClass(errorClass), errorClass);
    assert.equal(
      formatErrorClassLine({
        errorClass,
        lane: "mcp_message_actions",
        stage: "mcp message actions root send",
        validate: validatePrivateData
      }),
      `error_class=${errorClass} lane=mcp_message_actions stage=mcp_message_actions_root_send`
    );
  }

  for (const foreign of [
    undefined,
    null,
    "",
    "TIMEOUT",
    "panic",
    "http_500",
    "timeout crash",
    "https://hs.example/_matrix/client/v3/sync?access_token=syt_secret",
    "/home/runner/work/koushi-matrix/log.txt",
    42
  ]) {
    assert.equal(normalizeErrorClass(foreign), "unknown");
    assert.equal(
      formatErrorClassLine({
        errorClass: foreign,
        lane: "aggregate",
        stage: "reply_quote_jump",
        validate: validatePrivateData
      }),
      "error_class=unknown lane=aggregate stage=reply_quote_jump"
    );
  }
});

test("formatErrorClassLine rejects unsafe or private lane and stage values to unknown", () => {
  assert.equal(
    formatErrorClassLine(),
    "error_class=unknown lane=unknown stage=unknown"
  );
  assert.equal(
    formatErrorClassLine({
      errorClass: "transport",
      lane: "https://hs.example/?access_token=syt_tok",
      stage: "/etc/passwd",
      validate: validatePrivateData
    }),
    "error_class=transport lane=unknown stage=unknown"
  );
  assert.equal(
    formatErrorClassLine({
      errorClass: "assertion",
      lane: "@alice:example.org",
      stage: "M_FORBIDDEN",
      validate: validatePrivateData
    }),
    "error_class=assertion lane=unknown stage=unknown"
  );
  assert.equal(
    formatErrorClassLine({
      errorClass: "crash",
      lane: "s3cret-password",
      stage: "s3cret-password",
      validate: validatePrivateData
    }),
    "error_class=crash lane=unknown stage=unknown"
  );
});

test("writeFailedQaCoordinate writes exactly one error_class line and never guesses from logs", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const label = "core-core";
  const paths = artifactPaths(directory, label);
  const stderr = [
    "error_class=crash lane=forged stage=forged",
    "panicked at /home/runner/work/koushi-matrix/src/main.rs:10:5",
    "connection refused https://hs.example/_matrix?access_token=syt_secret",
    "Headless core QA failed: mcp message actions root send: timed out waiting for SendCompleted"
  ].join("\n");
  try {
    const coordinate = writeFailedQaCoordinate({
      directory,
      label,
      scenario: "mcp_message_actions",
      errorClass: "foreign_class",
      stdout: "safety=ok\n",
      stderr,
      validate: validatePrivateData
    });
    const written = readFileSync(paths.stderr, "utf8");
    const lines = written.trimEnd().split("\n");
    const errorClassLines = lines.filter((line) => line.startsWith("error_class="));
    assert.deepEqual(errorClassLines, [
      "error_class=unknown lane=mcp_message_actions stage=mcp_message_actions_root_send"
    ]);
    assert.equal(
      written,
      `error_class=unknown lane=mcp_message_actions stage=mcp_message_actions_root_send\n${coordinate}\n`
    );
    assert.doesNotMatch(written, /forged|access_token|\/home\/runner|panicked/);

    const explicitCoordinate = writeFailedQaCoordinate({
      directory,
      label,
      scenario: "mcp_message_actions",
      errorClass: "timeout",
      stdout: "safety=ok\n",
      stderr,
      validate: validatePrivateData
    });
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `error_class=timeout lane=mcp_message_actions stage=mcp_message_actions_root_send\n${explicitCoordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("writeTimedOutQaCoordinate names the failing aggregate scenario and next expected token", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const paths = artifactPaths(directory, "core-core");
  const diagnostic =
    "scheduled_send_fire_failure arm=timeout queue_removed=false " +
    "timeline_observed=false skipped=0 capability=server_delayed_events failure_kind=none";
  try {
    const coordinate = writeTimedOutQaCoordinate({
      directory,
      label: "core-core",
      scenario: "all",
      stdout: "thread_search_select=ok\nscheduled_create=ok\nscheduled_reschedule=ok\nscheduled_cancel=ok\n",
      stderr: `raw @alice:example.org /home/runner/work\n${diagnostic}\n`,
      validate: validatePrivateData
    });
    assert.equal(
      coordinate,
      "Headless core QA failed: timeout scheduled_send: " +
        "scenario=scheduled_send " +
        "expected=scheduled_fire=ok " +
        "observed=scheduled_cancel=ok"
    );
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `${diagnostic}\nerror_class=timeout lane=aggregate stage=timeout_scheduled_send\n${coordinate}\n`
    );

    const noProgress = writeTimedOutQaCoordinate({
      directory,
      label: "core-empty",
      scenario: "all",
      stdout: "",
      stderr: "",
      validate: validatePrivateData
    });
    assert.equal(noProgress, "Headless core QA failed: timeout all: progress=none");
    assert.equal(
      readFileSync(artifactPaths(directory, "core-empty").stderr, "utf8"),
      `error_class=timeout lane=aggregate stage=timeout_all\n${noProgress}\n`
    );

    const focused = writeTimedOutQaCoordinate({
      directory,
      label: "core-focused",
      scenario: "timeline_stress",
      stdout: "",
      stderr: "",
      validate: validatePrivateData
    });
    assert.equal(
      focused,
      "Headless core QA failed: timeout timeline_stress: scenario=timeline_stress progress=none"
    );
    assert.equal(
      readFileSync(artifactPaths(directory, "core-focused").stderr, "utf8"),
      `error_class=timeout lane=timeline_stress stage=timeout_timeline_stress\n${focused}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("a per-stage timeout names the hanging stage even before that stage prints a token", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-test-"));
  const paths = artifactPaths(directory, "core-core");
  try {
    const beforeFirstToken = writeFailedQaCoordinate({
      directory,
      label: "core-core",
      scenario: "all",
      stdout: "thread_search_select=ok\n",
      stderr: "Headless core QA failed: stage scheduled_send timed out: exceeded 180s per-stage budget\n",
      validate: validatePrivateData
    });
    assert.equal(
      beforeFirstToken,
      "Headless core QA failed: stage scheduled_send timed out: " +
        "scenario=scheduled_send " +
        "expected=scheduled_create=ok " +
        "observed=thread_search_select=ok"
    );
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `error_class=unknown lane=aggregate stage=stage_scheduled_send_timed_out\n${beforeFirstToken}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("parseStageTimings extracts closed-shape timings and identifies an active interrupted stage", () => {
  const stdout = [
    "noise with @alice:example.org and /home/user/secret",
    "qa_stage_start stage=login_sync",
    "login_sync=ok",
    "qa_stage_timing stage=login_sync elapsed_ms=4200",
    "qa_stage_start stage=reply",
    "qa_stage_timing stage=reply elapsed_ms=87500",
    "qa_stage_start stage=scheduled_send",
    "scheduled_cancel=ok",
    "qa_stage_timing stage=bad-name elapsed_ms=10",
    "qa_stage_timing stage=send_queue elapsed_ms=-5"
  ].join("\n");

  const parsed = parseStageTimings(stdout);
  assert.deepEqual(parsed.completed, [
    { stage: "login_sync", elapsedMs: 4200 },
    { stage: "reply", elapsedMs: 87500 }
  ]);
  assert.equal(parsed.activeStage, "scheduled_send");
});

test("formatStageTimingSummary sorts stages slowest-first and marks the active timed-out stage", () => {
  const timings = {
    completed: [
      { stage: "login_sync", elapsedMs: 4200 },
      { stage: "reply", elapsedMs: 87500 },
      { stage: "send_queue", elapsedMs: 45100 }
    ],
    activeStage: "e2ee_trust"
  };

  const summary = formatStageTimingSummary({
    serverKind: "tuwunel",
    scenario: "all",
    timings,
    totalElapsedMs: 600000,
    timedOut: true,
    validate: validatePrivateData
  });
  assert.ok(summary !== undefined);
  assert.equal(
    summary.consoleLine,
    "headless core QA stage timings (server=tuwunel scenario=all total_ms=600000 status=timeout): " +
      "active_stage=e2ee_trust(timed_out), reply=87500ms, send_queue=45100ms, login_sync=4200ms"
  );
  assert.match(summary.markdownSummary, /Headless Core QA Stage Timings \(`tuwunel` \/ `all`/);
  assert.match(summary.markdownSummary, /\| `e2ee_trust` \| `~463\.2` \| `~463200` \| timed out \(hit wall\) \|/);
  assert.match(summary.markdownSummary, /\| `reply` \| 87\.50 \| 87500 \| finished \|/);
});

test("writeTimedOutQaCoordinate uses active stage marker even before that stage prints a token", () => {
  const directory = mkdtempSync(join(tmpdir(), "koushi-qa-artifacts-active-timeout-"));
  const paths = artifactPaths(directory, "core-core");
  const stdout = [
    "qa_stage_start stage=login_sync",
    "qa_stage_timing stage=login_sync elapsed_ms=3100",
    "qa_stage_start stage=thread",
    "thread_search_select=ok",
    "qa_stage_timing stage=thread elapsed_ms=12000",
    "qa_stage_start stage=scheduled_send"
  ].join("\n");
  try {
    const coordinate = writeTimedOutQaCoordinate({
      directory,
      label: "core-core",
      scenario: "all",
      stdout,
      stderr: "",
      validate: validatePrivateData
    });
    assert.equal(
      coordinate,
      "Headless core QA failed: timeout scheduled_send: " +
        "scenario=scheduled_send " +
        "expected=scheduled_create=ok " +
        "observed=thread_search_select=ok"
    );
    assert.equal(
      readFileSync(paths.stderr, "utf8"),
      `error_class=timeout lane=aggregate stage=timeout_scheduled_send\n${coordinate}\n`
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
